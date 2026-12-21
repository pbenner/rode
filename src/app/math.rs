//! Shared, bounded formula textures for chat, Markdown and notebook previews.
//! Raster work never starts a TeX process or loads files or network resources.
use eframe::egui;
use latex_rust::{Dim, MathFont, MathStyle, PngOptions};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex, mpsc},
};

mod commands;

const MAX_SOURCE: usize = 4096;
const MAX_PIXELS: usize = 256 * 1024;
const MAX_CACHE_BYTES: usize = 8 * 1024 * 1024;
const MAX_ENTRIES: usize = 256;
const MAX_PENDING: usize = 4;

#[derive(Clone, Hash, PartialEq, Eq)]
struct Key {
    source: String,
    display: bool,
    size: u16,
    scale: u16,
}

struct Work {
    key: Key,
    reply: mpsc::SyncSender<Result<Raster, String>>,
    ctx: egui::Context,
}

enum State {
    Pending(mpsc::Receiver<Result<Raster, String>>),
    Ready(Formula),
    Failed,
}

struct Raster {
    image: egui::ColorImage,
    baseline: f32,
}

/// A formula's baseline is measured from the top of its tightly cropped raster.
/// Keep it alongside the texture: different subscripts and fractions have different depths.
#[derive(Clone)]
pub(super) struct Formula {
    pub texture: egui::TextureHandle,
    pub size: egui::Vec2,
    pub baseline: f32,
}

#[derive(Clone, Copy)]
pub(super) struct TextMetrics {
    pub height: f32,
    pub baseline: f32,
}
impl TextMetrics {
    pub fn new(ctx: &egui::Context, font: egui::FontId) -> Self {
        let galley =
            ctx.fonts_mut(|fonts| fonts.layout_no_wrap("Mg".into(), font, egui::Color32::WHITE));
        Self {
            height: galley.size().y,
            baseline: galley.rows[0].glyphs[0].pos.y,
        }
    }
    pub fn descent(self) -> f32 {
        self.height - self.baseline
    }
}

struct Entry {
    state: State,
    frame: u64,
}

impl Entry {
    /// Publish an available worker reply, returning the additional texture bytes.
    /// Failed replies also change layout: callers retain a readable source fallback.
    fn poll(&mut self, ctx: &egui::Context) -> Option<usize> {
        let State::Pending(rx) = &self.state else {
            return None;
        };
        match rx.try_recv() {
            Ok(Ok(raster)) => {
                let bytes = raster.image.pixels.len() * 4;
                let texture =
                    ctx.load_texture("math-formula", raster.image, egui::TextureOptions::LINEAR);
                self.state = State::Ready(Formula {
                    size: texture.size_vec2(),
                    texture,
                    baseline: raster.baseline,
                });
                Some(bytes)
            }
            Ok(Err(_)) | Err(mpsc::TryRecvError::Disconnected) => {
                self.state = State::Failed;
                Some(0)
            }
            Err(mpsc::TryRecvError::Empty) => None,
        }
    }
}

#[derive(Default)]
struct Cache {
    entries: HashMap<Key, Entry>,
    worker: Option<mpsc::SyncSender<Work>>,
    bytes: usize,
    revision: u64,
    polled_pass: Option<u64>,
}

impl Cache {
    fn texture(&mut self, ctx: &egui::Context, key: Key) -> Option<Formula> {
        let frame = ctx.cumulative_frame_nr();
        if let Some(entry) = self.entries.get_mut(&key) {
            entry.frame = frame;
            if let Some(bytes) = entry.poll(ctx) {
                self.bytes += bytes;
                self.revision = self.revision.wrapping_add(1);
            }
            return match &entry.state {
                State::Ready(texture) => Some(texture.clone()),
                _ => None,
            };
        }
        // Reserve the maximum result size before submitting work. A fast worker
        // can drain its input queue while completed images still await the UI;
        // count those replies as pending too, rather than relying on queue capacity.
        let pending = self
            .entries
            .values()
            .filter(|entry| matches!(entry.state, State::Pending(_)))
            .count();
        if pending >= MAX_PENDING {
            return None;
        }
        let reserved = (pending + 1) * MAX_PIXELS * 4;
        // Do not churn textures when a transcript itself exceeds the cache budget.
        // Entries used in this or the previous frame stay resident.
        while self.entries.len() >= MAX_ENTRIES || self.bytes + reserved > MAX_CACHE_BYTES {
            let oldest = self
                .entries
                .iter()
                .filter(|(_, entry)| {
                    entry.frame.saturating_add(1) < frame
                        && !matches!(entry.state, State::Pending(_))
                })
                .min_by_key(|(_, entry)| entry.frame)
                .map(|(key, _)| key.clone())?;
            if let Some(Entry {
                state: State::Ready(texture),
                ..
            }) = self.entries.remove(&oldest)
            {
                self.bytes -= texture.texture.size()[0] * texture.texture.size()[1] * 4;
                self.revision = self.revision.wrapping_add(1);
            }
        }
        if self.worker.is_none() {
            let (tx, rx) = mpsc::sync_channel::<Work>(MAX_PENDING);
            std::thread::Builder::new()
                .name("math-renderer".into())
                .spawn(move || {
                    let font = MathFont::stix_two_math();
                    while let Ok(work) = rx.recv() {
                        let result = font
                            .as_ref()
                            .map_err(ToString::to_string)
                            .and_then(|font| raster(&work.key, font));
                        let _ = work.reply.send(result);
                        work.ctx.request_repaint();
                    }
                })
                .ok()?;
            self.worker = Some(tx);
        }
        let (tx, rx) = mpsc::sync_channel(1);
        let work = Work {
            key: key.clone(),
            reply: tx,
            ctx: ctx.clone(),
        };
        if self.worker.as_ref()?.try_send(work).is_ok() {
            self.entries.insert(
                key,
                Entry {
                    state: State::Pending(rx),
                    frame,
                },
            );
        }
        None
    }
}

fn cache(ctx: &egui::Context) -> Arc<Mutex<Cache>> {
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<Arc<Mutex<Cache>>>(egui::Id::new("math-cache"))
            .clone()
    })
}

/// Drain completed work once per UI pass, including formulas outside a scrolled
/// viewport. Preview layout caches must be invalidated when this revision changes.
pub(super) fn revision(ctx: &egui::Context) -> u64 {
    let cache = cache(ctx);
    let Ok(mut cache) = cache.lock() else {
        return 0;
    };
    let pass = ctx.cumulative_pass_nr();
    if cache.polled_pass != Some(pass) {
        let mut added_bytes = 0;
        let mut completed = 0;
        for entry in cache.entries.values_mut() {
            if let Some(bytes) = entry.poll(ctx) {
                added_bytes += bytes;
                completed += 1;
            }
        }
        cache.bytes += added_bytes;
        cache.revision = cache.revision.wrapping_add(completed);
        cache.polled_pass = Some(pass);
    }
    cache.revision
}

/// Obtain a cached formula, scheduling bounded native raster work on demand.
pub(super) fn texture(
    ctx: &egui::Context,
    source: &str,
    display: bool,
    size: f32,
) -> Option<Formula> {
    lookup(ctx, source, display, size, true)
}

/// Inspect published geometry without scheduling offscreen work or changing its LRU age.
pub(super) fn cached(
    ctx: &egui::Context,
    source: &str,
    display: bool,
    size: f32,
) -> Option<Formula> {
    lookup(ctx, source, display, size, false)
}

fn lookup(
    ctx: &egui::Context,
    source: &str,
    display: bool,
    size: f32,
    request: bool,
) -> Option<Formula> {
    if source.len() > MAX_SOURCE {
        return None;
    }
    let key = Key {
        source: source.into(),
        display,
        size: (size.clamp(8., 48.) * 64.).round() as u16,
        scale: (ctx.pixels_per_point().clamp(1., 3.) * 64.).ceil() as u16,
    };
    let scale = key.scale as f32 / 64.;
    let cache = cache(ctx);
    let mut cache = cache.lock().ok()?;
    let mut formula = if request {
        cache.texture(ctx, key)?
    } else {
        match &cache.entries.get(&key)?.state {
            State::Ready(formula) => formula.clone(),
            _ => return None,
        }
    };
    formula.size /= scale;
    formula.baseline /= scale;
    Some(formula)
}

fn raster(key: &Key, font: &MathFont) -> Result<Raster, String> {
    if key.source.len() > MAX_SOURCE {
        return Err("Formula exceeds 4096 bytes".into());
    }
    let ast = commands::parse(&key.source, key.display)?;
    let size = Dim::ratio(i64::from(key.size), 64);
    let tree = latex_rust::layout_with_em_size_pt(
        &ast,
        font,
        if key.display {
            MathStyle::Display
        } else {
            MathStyle::Text
        },
        &size,
    )
    .map_err(|error| error.to_string())?;
    let em = &size * &Dim::ratio(i64::from(key.scale), 64);
    let (numerator, denominator) = (&tree.height * &em)
        .as_ratio()
        .ok_or("Invalid math baseline")?;
    let baseline = (numerator as f64 / denominator as f64) as f32;
    let width = (&tree.width * &em)
        .ceil_to_u32()
        .map_err(|error| error.to_string())?
        .max(1);
    let height = ((&tree.height + &tree.depth) * &em)
        .ceil_to_u32()
        .map_err(|error| error.to_string())?
        .max(1);
    if width > 2048 || height > 512 || u64::from(width) * u64::from(height) > MAX_PIXELS as u64 {
        return Err("Formula exceeds the rendering dimensions".into());
    }
    let options = PngOptions {
        font_size_pt: size,
        dpi: Dim::ratio(72 * i64::from(key.scale), 64),
        color: latex_rust::Color::rgb(255, 255, 255),
        display: key.display,
        ..PngOptions::default()
    };
    let png = latex_rust::render_png(&tree, font, &options).map_err(|error| error.to_string())?;
    let pixels = image::load_from_memory_with_format(&png, image::ImageFormat::Png)
        .map_err(|error| error.to_string())?
        .into_rgba8();
    // Apply the current theme at paint time without rerendering cached equations.
    let mut image = egui::ColorImage::from_rgba_unmultiplied(
        [width as usize, height as usize],
        pixels.as_raw(),
    );
    for pixel in &mut image.pixels {
        *pixel = egui::Color32::from_white_alpha(pixel.a());
    }
    Ok(Raster { image, baseline })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(image: egui::ColorImage) -> Raster {
        Raster {
            baseline: image.size[1] as f32 * 0.75,
            image,
        }
    }

    fn key(source: &str) -> Key {
        Key {
            source: source.into(),
            display: false,
            size: 16 * 64,
            scale: 64,
        }
    }

    #[test]
    fn layout_revision_publishes_offscreen_results_without_double_accounting() {
        let ctx = egui::Context::default();
        let shared = cache(&ctx);
        let (worker, requests) = mpsc::sync_channel(MAX_PENDING);
        shared.lock().unwrap().worker = Some(worker);
        assert!(cached(&ctx, "x", false, 16.).is_none());
        assert!(
            shared.lock().unwrap().entries.is_empty(),
            "Measuring paragraph spacing scheduled offscreen work"
        );
        assert!(shared.lock().unwrap().texture(&ctx, key("x")).is_none());
        requests
            .try_recv()
            .unwrap()
            .reply
            .send(Ok(fixture(egui::ColorImage::filled(
                [12, 8],
                egui::Color32::WHITE,
            ))))
            .unwrap();
        assert_eq!(revision(&ctx), 1);
        assert_eq!(revision(&ctx), 1);
        assert_eq!(shared.lock().unwrap().bytes, 12 * 8 * 4);
        assert_eq!(cached(&ctx, "x", false, 16.).unwrap().baseline, 6.);
        assert!(shared.lock().unwrap().texture(&ctx, key("x")).is_some());
        assert_eq!(revision(&ctx), 1);

        assert!(shared.lock().unwrap().texture(&ctx, key("bad")).is_none());
        requests
            .try_recv()
            .unwrap()
            .reply
            .send(Err("Unsupported".into()))
            .unwrap();
        let _ = ctx.run(Default::default(), |_| {});
        assert_eq!(revision(&ctx), 2);
        assert!(matches!(
            shared.lock().unwrap().entries[&key("bad")].state,
            State::Failed
        ));
        assert_eq!(shared.lock().unwrap().bytes, 12 * 8 * 4);
    }

    #[test]
    fn nearly_full_cache_evicts_old_textures_before_reserving_a_new_result() {
        let ctx = egui::Context::default();
        let (worker, requests) = mpsc::sync_channel(MAX_PENDING);
        let mut cache = Cache {
            worker: Some(worker),
            ..Cache::default()
        };
        let image = egui::ColorImage::filled([512, 496], egui::Color32::WHITE);
        for index in 0..8 {
            cache.bytes += image.pixels.len() * 4;
            cache.entries.insert(
                key(&format!("old-{index}")),
                Entry {
                    state: State::Ready(Formula {
                        texture: ctx.load_texture(
                            "old-math",
                            image.clone(),
                            egui::TextureOptions::LINEAR,
                        ),
                        size: egui::vec2(image.size[0] as f32, image.size[1] as f32),
                        baseline: 400.,
                    }),
                    frame: 0,
                },
            );
        }
        assert!(cache.bytes < MAX_CACHE_BYTES);
        assert!(cache.bytes + MAX_PIXELS * 4 > MAX_CACHE_BYTES);
        for _ in 0..3 {
            let _ = ctx.run(Default::default(), |_| {});
        }
        let next = key("x");
        assert!(cache.texture(&ctx, next.clone()).is_none());
        let request = requests
            .try_recv()
            .expect("stale textures must not block new formulas");
        request.reply.send(Ok(fixture(image))).unwrap();
        assert!(cache.texture(&ctx, next).is_some());
        assert_eq!(cache.entries.len(), 8);
        assert!(cache.bytes <= MAX_CACHE_BYTES);
    }

    #[test]
    fn completed_results_still_count_towards_the_pending_work_limit() {
        let ctx = egui::Context::default();
        let (worker, requests) = mpsc::sync_channel(MAX_PENDING);
        let mut cache = Cache {
            worker: Some(worker),
            ..Cache::default()
        };
        for index in 0..MAX_PENDING {
            assert!(cache.texture(&ctx, key(&format!("x_{index}"))).is_none());
            requests
                .try_recv()
                .unwrap()
                .reply
                .send(Ok(fixture(egui::ColorImage::filled(
                    [1, 1],
                    egui::Color32::WHITE,
                ))))
                .unwrap();
        }
        assert!(cache.texture(&ctx, key("next")).is_none());
        assert!(requests.try_recv().is_err());
        assert_eq!(cache.entries.len(), MAX_PENDING);
        assert!(cache.texture(&ctx, key("x_0")).is_some());
        assert!(cache.texture(&ctx, key("next")).is_none());
        assert!(requests.try_recv().is_ok());
    }

    #[test]
    fn typesets_equivariance_fractions_scripts_and_matrices() {
        let font = MathFont::stix_two_math().unwrap();
        for source in [
            r"v\mapsto Rv",
            r"3\times3",
            r"W Rv=R Wv \qquad\text{for every }R,v.",
            r"\frac{\alpha_i^2}{\sqrt{x}}",
            r"\begin{pmatrix}a&b\\c&d\end{pmatrix}",
            include_str!("../../tests/fixtures/flow-matching-equation.md"),
            include_str!("../../tests/fixtures/modulo-equation.md"),
        ] {
            let image = raster(
                &Key {
                    source: source.into(),
                    display: true,
                    size: 16 * 64,
                    scale: 128,
                },
                &font,
            )
            .unwrap();
            assert!(
                image.image.pixels.iter().any(|pixel| pixel.a() > 0),
                "{source}"
            );
        }
    }

    #[test]
    fn invalid_deep_and_oversized_formulas_fail_without_allocating_large_images() {
        let font = MathFont::stix_two_math().unwrap();
        for source in [
            r"\notARealCommand{x}".into(),
            "x".repeat(MAX_SOURCE + 1),
            format!("{}x{}", "{".repeat(100), "}".repeat(100)),
            r"\rule{1000000em}{1000000em}".into(),
        ] {
            assert!(
                raster(
                    &Key {
                        source,
                        display: true,
                        size: 16 * 64,
                        scale: 128
                    },
                    &font
                )
                .is_err()
            );
        }
    }
}
