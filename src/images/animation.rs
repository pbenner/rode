//! Demand-driven GIF decoding. The image crate owns transparency/disposal
//! composition; this worker retains its canvas and one requested preview frame.
use super::*;
use image::AnimationDecoder as _;
use std::{sync::mpsc, thread, time::Duration};

/// Immutable compressed animation, shared by decoded-preview clones. No worker
/// runs until a visible viewer requests playback.
#[derive(Debug)]
pub struct Source {
    bytes: Arc<[u8]>,
    _lease: Arc<Lease>,
    budget: Arc<Budget>,
    original: [u32; 2],
    side: usize,
    plays: Option<u32>,
    pub(crate) first_delay: Duration,
}
#[cfg(test)]
mod tests;
impl Source {
    pub(super) fn prepare(
        bytes: &[u8],
        budget: &Arc<Budget>,
        side: usize,
        original: [u32; 2],
    ) -> Result<Option<Arc<Self>>> {
        // Inspect frame headers without allocating/decompressing more pixels.
        // gif distinguishes no repeat extension (Finite(0)) from infinite
        // playback, which image's general LoopCount abstraction does not.
        let mut metadata = gif::DecodeOptions::new().read_info(Cursor::new(bytes))?;
        let first = metadata.next_frame_info()?.context("GIF has no frames")?;
        let first_delay = delay(Duration::from_millis(u64::from(first.delay) * 10));
        if metadata.next_frame_info()?.is_none() {
            return Ok(None);
        }
        let plays = match metadata.repeat() {
            gif::Repeat::Infinite => None,
            gif::Repeat::Finite(repeats) => Some(u32::from(repeats) + 1),
        };
        let lease = Arc::new(budget.reserve_source(bytes.len())?);
        Ok(Some(Arc::new(Self {
            bytes: Arc::from(bytes),
            _lease: lease,
            budget: budget.clone(),
            original,
            side: side.clamp(1, 4096),
            plays,
            first_delay,
        })))
    }

    pub(crate) fn start(self: &Arc<Self>, wake: Arc<dyn Fn() + Send + Sync>) -> Result<Worker> {
        let (requests, input) = mpsc::sync_channel(1);
        let (output, replies) = mpsc::sync_channel(1);
        let source = self.clone();
        let thread = thread::Builder::new()
            .name("rode-gif".into())
            .spawn(move || {
                let mut reader = None;
                while let Ok(restart) = input.recv() {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        // Same transfer/decode serialization as ordinary images;
                        // never hold it while waiting for the viewer's next request.
                        let _io = source.budget.io.lock().unwrap_or_else(|e| e.into_inner());
                        if reader.is_none() {
                            reader = Some(Reader::new(source.clone())?);
                        }
                        reader.as_mut().unwrap().next(restart)
                    }))
                    .unwrap_or_else(|_| {
                        Err(anyhow::anyhow!(
                            "GIF decoder failed; the file may be corrupt"
                        ))
                    })
                    .map_err(|error: anyhow::Error| format!("{error:#}"));
                    let finished = !matches!(&result, Ok(Some(_)));
                    if finished {
                        // Release the compositing workspace before waking a
                        // viewer that may immediately retry or restart playback.
                        drop(reader.take());
                    }
                    if output.send(result).is_err() {
                        break;
                    }
                    wake();
                    if finished {
                        break;
                    }
                }
            })?;
        Ok(Worker {
            requests,
            replies,
            _thread: thread,
        })
    }
}

/// One full composited, GPU-sized frame and its independent pixel reservation.
pub(crate) struct Frame {
    pub pixels: Arc<ColorImage>,
    pub lease: Arc<Lease>,
    pub delay: Duration,
    pub index: u64,
}
pub(crate) struct Worker {
    requests: mpsc::SyncSender<bool>,
    pub replies: mpsc::Receiver<Result<Option<Frame>, String>>,
    _thread: thread::JoinHandle<()>,
}
impl Worker {
    pub fn request(&self, restart: bool) -> Result<()> {
        self.requests
            .try_send(restart)
            .context("GIF decoder is unavailable")
    }
}

fn delay(value: Duration) -> Duration {
    // GIF zero-delay frames need a useful fallback instead of a repaint loop.
    if value.is_zero() {
        Duration::from_millis(100)
    } else {
        value
    }
}
fn frames(source: &Source) -> Result<image::Frames<'static>> {
    let mut decoder = image::codecs::gif::GifDecoder::new(Cursor::new(source.bytes.clone()))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_DECODED as u64);
    decoder.set_limits(limits)?;
    Ok(decoder.into_frames())
}
struct Reader {
    source: Arc<Source>,
    frames: image::Frames<'static>,
    _workspace: Lease,
    started: bool,
    completed: u32,
    index: u64,
}
impl Reader {
    fn new(source: Arc<Source>) -> Result<Self> {
        // GIF composition can hold the previous canvas, a partial frame and a
        // full composited canvas. Account for all three before decoding them.
        let bytes = u64::from(source.original[0]) * u64::from(source.original[1]) * 4;
        let workspace = source.budget.reserve(usize::try_from(bytes * 3)?)?;
        Ok(Self {
            frames: frames(&source)?,
            source,
            _workspace: workspace,
            started: false,
            completed: 0,
            index: 0,
        })
    }
    fn next(&mut self, restart: bool) -> Result<Option<Frame>> {
        if restart {
            self.frames = frames(&self.source)?;
            self.completed = 0;
            self.index = 0;
            self.started = true;
        } else if !self.started {
            // The ordinary decoder already supplied the visible poster. Read
            // it only to initialize GIF's compositing state for the next frame.
            self.frames.next().context("GIF has no frames")??;
            self.started = true;
            self.index = 1;
        } else {
            self.index += 1;
        }
        let frame = match self.frames.next().transpose()? {
            Some(frame) => frame,
            None => {
                self.completed = self.completed.saturating_add(1);
                if self
                    .source
                    .plays
                    .is_some_and(|plays| self.completed >= plays)
                {
                    return Ok(None);
                }
                self.frames = frames(&self.source)?;
                self.index = 0;
                self.frames.next().context("GIF has no frames")??
            }
        };
        let (numerator, denominator) = frame.delay().numer_denom_ms();
        let duration = delay(Duration::from_secs_f64(
            f64::from(numerator) / f64::from(denominator) / 1000.,
        ));
        let mut pixels = DynamicImage::ImageRgba8(frame.into_buffer());
        if pixels.width() > self.source.side as u32 || pixels.height() > self.source.side as u32 {
            pixels = pixels.thumbnail(self.source.side as u32, self.source.side as u32);
        }
        let pixels = pixels.into_rgba8();
        let size = [pixels.width() as usize, pixels.height() as usize];
        let lease = Arc::new(self.source.budget.reserve(size[0] * size[1] * 4)?);
        Ok(Some(Frame {
            pixels: Arc::new(ColorImage::from_rgba_unmultiplied(size, pixels.as_raw())),
            lease,
            delay: duration,
            index: self.index,
        }))
    }
}
