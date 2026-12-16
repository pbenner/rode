//! Disposable project-host image previews. Transcript text stays authoritative;
//! workers carry request identities and the shared image budget owns decoded RAM.
use super::*;

const RETAINED: usize = 16;
const IN_FLIGHT: usize = 2;

enum Content {
    Empty,
    Pending(u64),
    Ready {
        texture: egui::TextureHandle,
        _lease: Arc<crate::images::Lease>,
    },
    Error(String),
}
struct Entry {
    content: Content,
    size: Option<egui::Vec2>,
    seen: u64,
    visible: u64,
}

/// Image geometry survives pixel eviction, avoiding jumps when scrolling back.
pub(super) struct Snapshot {
    pub size: egui::Vec2,
    pub texture: Option<egui::TextureHandle>,
    pub error: Option<String>,
    pub pending: bool,
}

#[derive(Default)]
pub(in crate::app) struct State {
    root: String,
    message: String,
    entries: HashMap<(String, String), Entry>,
    frame: u64,
    serial: u64,
    pub open: Option<String>,
}
impl State {
    /// Drop pixels and invalidate pending reads without reusing request tokens.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.message.clear();
        self.open = None;
    }
    pub fn begin(&mut self, root: &str) {
        if self.root != root {
            self.clear();
            self.root = root.into();
        }
        self.frame += 1;
    }
    /// Later replies may overwrite the same plot filename. Keep their snapshots
    /// independent instead of showing an earlier reply's cached pixels.
    pub fn message(&mut self, message: &str) {
        if self.message != message {
            self.message = message.into();
        }
    }
    /// Use the same URL/path rules as Markdown documents. Reads still pass through
    /// the captured project policy; URL parsing grants no filesystem authority.
    pub fn target(&self, destination: &str) -> Result<String, String> {
        let base = PathBuf::from(&self.root).join(".rode-chat.md");
        let path = markdown::file_target(&base.to_string_lossy(), destination)?;
        if crate::images::format_for(&path).is_none() {
            return Err("Unsupported image format".into());
        }
        Ok(path)
    }
    pub(super) fn snapshot(&mut self, path: &str) -> Snapshot {
        let entry = self
            .entries
            .entry((self.message.clone(), path.into()))
            .or_insert(Entry {
                content: Content::Empty,
                size: None,
                seen: self.frame,
                visible: 0,
            });
        entry.seen = self.frame;
        Snapshot {
            size: entry.size.unwrap_or(egui::vec2(240., 160.)),
            texture: match &entry.content {
                Content::Ready { texture, .. } => Some(texture.clone()),
                _ => None,
            },
            error: match &entry.content {
                Content::Error(error) => Some(error.clone()),
                _ => None,
            },
            pending: matches!(entry.content, Content::Pending(_)),
        }
    }
    pub fn visible(&mut self, path: &str) {
        if let Some(entry) = self.entries.get_mut(&(self.message.clone(), path.into())) {
            entry.visible = self.frame;
        }
    }
    pub fn reload(&mut self, path: &str) {
        if let Some(entry) = self.entries.get_mut(&(self.message.clone(), path.into()))
            && !matches!(entry.content, Content::Pending(_))
        {
            entry.content = Content::Empty;
        }
    }
    /// Read only visible images, with bounded concurrency. Keep a small warm
    /// pixel cache; old transcript geometry is cheap and remains available.
    pub fn requests(&mut self) -> Vec<(u64, String)> {
        self.entries.retain(|_, entry| entry.seen == self.frame);
        let mut ready: Vec<_> = self
            .entries
            .iter()
            .filter(|(_, entry)| matches!(entry.content, Content::Ready { .. }))
            .map(|(path, entry)| (entry.visible, path.clone()))
            .collect();
        ready.sort();
        let evict = ready.len().saturating_sub(RETAINED);
        for (_, path) in ready
            .into_iter()
            .filter(|(visible, _)| *visible != self.frame)
            .take(evict)
        {
            self.entries.get_mut(&path).unwrap().content = Content::Empty;
        }
        let pending = self
            .entries
            .values()
            .filter(|entry| matches!(entry.content, Content::Pending(_)))
            .count();
        let mut requests = vec![];
        for (path, entry) in &mut self.entries {
            if requests.len() + pending >= IN_FLIGHT {
                break;
            }
            if entry.visible == self.frame && matches!(entry.content, Content::Empty) {
                self.serial += 1;
                entry.content = Content::Pending(self.serial);
                requests.push((self.serial, path.1.clone()));
            }
        }
        requests
    }
    pub fn complete(
        &mut self,
        token: u64,
        path: &str,
        result: Result<crate::images::Decoded, String>,
        ctx: &egui::Context,
    ) {
        let Some(entry) = self
            .entries
            .iter_mut()
            .find(|((_, target), entry)| {
                target == path
                    && matches!(entry.content, Content::Pending(current) if current == token)
            })
            .map(|(_, entry)| entry)
        else {
            return;
        };
        entry.content = match result {
            Ok(decoded) => {
                entry.size = Some(egui::vec2(
                    decoded.original[0] as f32,
                    decoded.original[1] as f32,
                ));
                Content::Ready {
                    texture: ctx.load_texture(
                        format!("agent-image-{token}"),
                        egui::ImageData::Color(decoded.pixels),
                        egui::TextureOptions::LINEAR,
                    ),
                    _lease: decoded.lease,
                }
            }
            Err(error) => Content::Error(error),
        };
        ctx.request_repaint();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decoded(budget: &Arc<crate::images::Budget>) -> crate::images::Decoded {
        let pixels = image::RgbaImage::from_pixel(120, 80, image::Rgba([255, 0, 0, 255]));
        let mut bytes = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(pixels)
            .write_to(&mut bytes, image::ImageFormat::Png)
            .unwrap();
        crate::images::decode_bytes(bytes.get_ref(), "plot.png", budget, 1024).unwrap()
    }

    #[test]
    fn image_paths_stay_on_the_project_host_and_external_sources_do_not_load() {
        let mut images = State::default();
        images.begin("/remote/project");
        assert_eq!(
            images.target("plots/result%20%CE%BB.png#plot").unwrap(),
            "/remote/project/plots/result λ.png"
        );
        assert_eq!(
            images.target("file:///remote/plot.png").unwrap(),
            "/remote/plot.png"
        );
        for target in [
            "https://example.com/image.png",
            "//host/share.png",
            "data:image/png;base64,AA==",
            "file://other/image.png",
            "plot%00.png",
            "plot%xx.png",
            "document.txt",
        ] {
            assert!(images.target(target).is_err(), "{target}");
        }
        assert!(images.requests().is_empty());
    }

    #[test]
    fn later_replies_using_the_same_filename_get_independent_image_snapshots() {
        let ctx = egui::Context::default();
        let budget = Arc::new(crate::images::Budget::default());
        let mut images = State::default();
        images.begin("/project");
        images.message("first-reply");
        images.snapshot("plot.png");
        images.visible("plot.png");
        let (first, _) = images.requests().pop().unwrap();
        images.complete(first, "plot.png", Ok(decoded(&budget)), &ctx);
        let first_texture = images.snapshot("plot.png").texture.unwrap().id();
        images.message("second-reply");
        assert!(images.snapshot("plot.png").texture.is_none());
        images.visible("plot.png");
        let (second, _) = images.requests().pop().unwrap();
        assert_ne!(first, second);
        images.complete(second, "plot.png", Ok(decoded(&budget)), &ctx);
        assert_ne!(
            images.snapshot("plot.png").texture.unwrap().id(),
            first_texture
        );
        images.message("first-reply");
        assert_eq!(
            images.snapshot("plot.png").texture.unwrap().id(),
            first_texture
        );
        images.clear();
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn reads_are_visible_bounded_and_stale_results_cannot_cross_chat_replacement_or_retry() {
        let ctx = egui::Context::default();
        let budget = Arc::new(crate::images::Budget::default());
        let mut images = State::default();
        images.begin("/project");
        for path in ["one.png", "two.png", "three.png", "offscreen.png"] {
            images.snapshot(path);
            if path != "offscreen.png" {
                images.visible(path);
            }
        }
        let first = images.requests();
        assert_eq!(first.len(), IN_FLIGHT);
        assert!(first.iter().all(|(_, path)| path != "offscreen.png"));
        assert!(images.requests().is_empty());
        let (old, path) = &first[0];
        images.reload(path);
        assert!(
            images.snapshot(path).pending,
            "Reload must not queue a duplicate read while one is running"
        );
        assert!(images.requests().is_empty());
        images.complete(*old, path, Err("Sandbox denied image read".into()), &ctx);
        assert_eq!(
            images.snapshot(path).error.as_deref(),
            Some("Sandbox denied image read")
        );
        assert_eq!(images.requests().len(), 1);
        images.clear();
        images.begin("/project");
        images.snapshot(path);
        images.visible(path);
        let (current, _) = images.requests().pop().unwrap();
        assert_ne!(*old, current);
        images.complete(*old, path, Ok(decoded(&budget)), &ctx);
        assert_eq!(budget.used(), 0);
        assert!(images.snapshot(path).texture.is_none());
        images.complete(current, path, Ok(decoded(&budget)), &ctx);
        assert!(images.snapshot(path).texture.is_some());
        assert_eq!(images.snapshot(path).size, egui::vec2(120., 80.));
        assert_eq!(budget.used(), 120 * 80 * 4);
        images.reload(path);
        assert_eq!(budget.used(), 0);
        let (retry, _) = images.requests().pop().unwrap();
        images.complete(current, path, Err("Obsolete result".into()), &ctx);
        assert!(images.snapshot(path).error.is_none());
        images.complete(retry, path, Ok(decoded(&budget)), &ctx);
        images.begin("/other-project");
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn retained_previews_evict_old_pixels_but_keep_geometry_and_release_with_the_transcript() {
        let ctx = egui::Context::default();
        let budget = Arc::new(crate::images::Budget::default());
        let mut images = State::default();
        for index in 0..RETAINED + 2 {
            images.begin("/project");
            for earlier in 0..=index {
                images.snapshot(&earlier.to_string());
            }
            images.visible(&index.to_string());
            let (token, path) = images.requests().pop().unwrap();
            images.complete(token, &path, Ok(decoded(&budget)), &ctx);
        }
        images.requests();
        assert!(images.snapshot("0").texture.is_none());
        assert_eq!(images.snapshot("0").size, egui::vec2(120., 80.));
        assert_eq!(budget.used(), RETAINED * 120 * 80 * 4);
        images.begin("/project");
        images.requests();
        assert_eq!(budget.used(), 0);
    }
}
