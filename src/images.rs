//! Bounded, CPU-only image decoding. The desktop worker owns decoding; remote
//! hosts only return bytes through the normal sandbox-aware file channel.
//!
//! # Design decisions
//!
//! Decode on the desktop so an SSH host needs no image library and both local
//! and remote files use the same supported codecs. Native textures avoid a
//! browser/viewer runtime. Animated GIF previews stream frames on demand with
//! bounded retained pixels instead of caching an entire animation.
//!
//! RAII leases bound retained decoded pixels and separately account for document
//! snapshots. A reload can overlap the old preview, transfer bytes and new pixels.
//! Serializing transfer/decode reduces overlapping temporary buffers; source
//! file bytes have no fixed ceiling and still need sufficient RAM.
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use eframe::egui::ColorImage;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use std::{
    io::Cursor,
    path::Path,
    sync::{
        Arc, Mutex, Weak,
        atomic::{AtomicUsize, Ordering},
    },
};
pub mod animation;

/// Maximum decoded image allocation in bytes.
pub const MAX_DECODED: usize = 64 * 1024 * 1024;
/// Shared retained-preview allocation budget in bytes.
pub const MAX_RETAINED: usize = 128 * 1024 * 1024;
/// Maximum accepted source width or height in pixels.
pub const MAX_DIMENSION: u32 = 16_384;

/// Opportunistic preview storage that may release an old entry under pressure.
/// Active views retain their own leases; eviction never invalidates shown pixels.
pub(crate) trait PreviewCache: Send + Sync {
    fn release_one(&self) -> bool;
}

/// Thread-safe shared preview accounting and transfer/decode serialization.
#[derive(Default)]
pub struct Budget {
    used: AtomicUsize,
    sources: AtomicUsize,
    caches: Mutex<Vec<Weak<dyn PreviewCache>>>,
    /// Serialize byte transfer/decode, including temporary transport buffers.
    pub io: Mutex<()>,
}
impl std::fmt::Debug for Budget {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Budget")
            .field("used", &self.used())
            .finish_non_exhaustive()
    }
}
impl Budget {
    /// Register weak cache ownership, without extending a document's lifetime.
    pub(crate) fn register_cache(&self, cache: &Arc<dyn PreviewCache>) {
        let mut caches = self.caches.lock().unwrap_or_else(|e| e.into_inner());
        caches.retain(|cache| cache.strong_count() != 0);
        caches.push(Arc::downgrade(cache));
    }
    fn release_cached(&self) -> bool {
        let caches: Vec<_> = self
            .caches
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter_map(Weak::upgrade)
            .collect();
        caches.iter().any(|cache| cache.release_one())
    }
    /// Atomically reserve decoded bytes within the shared retained-preview budget;
    /// return a lease whose final drop releases the exact reservation, or fail before allocation.
    pub(crate) fn reserve(self: &Arc<Self>, bytes: usize) -> Result<Lease> {
        let mut used = self.used.load(Ordering::Acquire);
        loop {
            if used.saturating_add(bytes) > MAX_RETAINED && self.release_cached() {
                used = self.used.load(Ordering::Acquire);
                continue;
            }
            let next=used.checked_add(bytes).filter(|total|*total<=MAX_RETAINED)
                .context("Preview memory limit reached (128 MiB). Close another image or PDF tab and try again.")?;
            match self
                .used
                .compare_exchange_weak(used, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => break,
                Err(current) => used = current,
            }
        }
        Ok(Lease {
            budget: self.clone(),
            bytes,
            source: false,
        })
    }
    /// Track in-memory document snapshots independently of the pixel budget.
    /// Whole-file editing has no byte ceiling; available address space/RAM is
    /// the practical bound, while raster decoding retains its allocation limits.
    pub(crate) fn reserve_source(self: &Arc<Self>, bytes: usize) -> Result<Lease> {
        self.sources
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |used| {
                used.checked_add(bytes)
            })
            .map_err(|_| anyhow::anyhow!("Document memory accounting overflow"))?;
        Ok(Lease {
            budget: self.clone(),
            bytes,
            source: true,
        })
    }
    /// Return currently reserved bytes, including shared reservations retained by workers/tabs.
    pub fn used(&self) -> usize {
        self.used
            .load(Ordering::Acquire)
            .saturating_add(self.sources.load(Ordering::Acquire))
    }
}
/// RAII preview reservation; dropping the final owning lease returns its bytes to the budget.
#[derive(Debug)]
pub struct Lease {
    budget: Arc<Budget>,
    bytes: usize,
    source: bool,
}
impl Drop for Lease {
    fn drop(&mut self) {
        let counter = if self.source {
            &self.budget.sources
        } else {
            &self.budget.used
        };
        counter.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

/// CPU-decoded poster with optional playback source, ready for desktop texture upload.
#[derive(Clone, Debug)]
pub struct Decoded {
    /// Shared RGBA pixels, possibly reduced to the texture-side limit.
    pub pixels: Arc<ColorImage>,
    /// Oriented source width and height before GPU-size reduction.
    pub original: [u32; 2],
    /// Decoded codec label for display.
    pub format: String,
    /// Original encoded input length in bytes.
    pub encoded_bytes: usize,
    /// Shared reservation retained as long as the preview pixels are owned.
    pub lease: Arc<Lease>,
    /// Optional GIF source for lazy playback; ordinary raster consumers keep the poster only.
    pub animation: Option<Arc<animation::Source>>,
}

/// Return a supported raster codec hint from the extension; byte signatures still determine
/// actual decoding.
pub fn format_for(path: &str) -> Option<ImageFormat> {
    match Path::new(path)
        .extension()?
        .to_str()?
        .to_ascii_lowercase()
        .as_str()
    {
        "png" => Some(ImageFormat::Png),
        "jpg" | "jpeg" | "jfif" => Some(ImageFormat::Jpeg),
        "webp" => Some(ImageFormat::WebP),
        "gif" => Some(ImageFormat::Gif),
        "bmp" | "dib" => Some(ImageFormat::Bmp),
        "ico" => Some(ImageFormat::Ico),
        "tif" | "tiff" => Some(ImageFormat::Tiff),
        "pnm" | "pbm" | "pgm" | "ppm" | "pam" => Some(ImageFormat::Pnm),
        "tga" => Some(ImageFormat::Tga),
        _ => None,
    }
}

/// Decode base64 image data on a worker under the shared decoded-pixel budget.
pub fn decode(
    encoded: &str,
    path: &str,
    budget: &Arc<Budget>,
    texture_limit: usize,
) -> Result<Decoded> {
    let bytes = STANDARD
        .decode(encoded)
        .context("Invalid image data from the file helper")?;
    decode_bytes(&bytes, path, budget, texture_limit)
}

/// Decode bounded raster bytes, apply orientation and reduce to `texture_limit` where
/// necessary. No texture is uploaded and no remote loader is invoked.
pub fn decode_bytes(
    bytes: &[u8],
    path: &str,
    budget: &Arc<Budget>,
    texture_limit: usize,
) -> Result<Decoded> {
    let raster = decode_raster(bytes, path, budget, Some(texture_limit))?;
    let size = [raster.rgba.width() as usize, raster.rgba.height() as usize];
    let animation = if raster.format == "GIF" {
        animation::Source::prepare(bytes, budget, texture_limit, raster.original)?
    } else {
        None
    };
    Ok(Decoded {
        pixels: Arc::new(ColorImage::from_rgba_unmultiplied(
            size,
            raster.rgba.as_raw(),
        )),
        original: raster.original,
        format: raster.format,
        encoded_bytes: raster.encoded_bytes,
        lease: raster.lease,
        animation,
    })
}

/// Decode original pixels for clipboard transfer under the same source and
/// allocation limits as previews, without applying a GPU texture-size reduction.
pub(crate) fn decode_original(
    encoded: &str,
    path: &str,
    budget: &Arc<Budget>,
) -> Result<DecodedRaster> {
    let bytes = STANDARD.decode(encoded).context("Invalid image data")?;
    decode_raster(&bytes, path, budget, None)
}

/// Straight RGBA for native clipboard transfer. Keep the allocation lease alive
/// with the pixels; GPU previews convert to premultiplied `ColorImage` separately.
pub(crate) struct DecodedRaster {
    pub rgba: image::RgbaImage,
    original: [u32; 2],
    format: String,
    encoded_bytes: usize,
    lease: Arc<Lease>,
}

fn decode_raster(
    bytes: &[u8],
    path: &str,
    budget: &Arc<Budget>,
    texture_limit: Option<usize>,
) -> Result<DecodedRaster> {
    let mut reader = ImageReader::new(Cursor::new(bytes));
    if let Some(format) = format_for(path) {
        reader.set_format(format);
    }
    reader = reader
        .with_guessed_format()
        .context("Cannot identify image format")?;
    let format = reader.format().context("Unsupported image format")?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_DIMENSION);
    limits.max_image_height = Some(MAX_DIMENSION);
    limits.max_alloc = Some(MAX_DECODED as u64);
    reader.limits(limits);
    let mut decoder = reader
        .into_decoder()
        .context("Cannot read image; it may be corrupt or exceed image limits")?;
    let (width, height) = decoder.dimensions();
    let rgba_bytes = u64::from(width) * u64::from(height) * 4;
    ensure!(
        width > 0
            && height > 0
            && rgba_bytes <= MAX_DECODED as u64
            && decoder.total_bytes() <= MAX_DECODED as u64,
        "Image is too large: {width} × {height}. Previews allow 64 MiB of decoded pixels (16 megapixels at RGBA8)."
    );
    let mut lease = budget.reserve(rgba_bytes.max(decoder.total_bytes()) as usize)?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image =
        DynamicImage::from_decoder(decoder).context("Cannot decode image; it may be corrupt")?;
    image.apply_orientation(orientation);
    let original = [image.width(), image.height()];
    if let Some(limit) = texture_limit {
        let limit = limit.clamp(1, 4096) as u32;
        if image.width() > limit || image.height() > limit {
            image = image.thumbnail(limit, limit);
        }
    }
    let rgba = image.into_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let retained = size[0] * size[1] * 4;
    lease
        .budget
        .used
        .fetch_sub(lease.bytes - retained, Ordering::AcqRel);
    lease.bytes = retained;
    Ok(DecodedRaster {
        rgba,
        original,
        format: format!("{format:?}").to_uppercase(),
        encoded_bytes: bytes.len(),
        lease: Arc::new(lease),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clipboard_rasters_keep_original_resolution_and_straight_alpha() {
        let pixels = image::RgbaImage::from_pixel(4097, 2, image::Rgba([40, 120, 200, 128]));
        let mut bytes = Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(pixels.clone())
            .write_to(&mut bytes, ImageFormat::Png)
            .unwrap();
        let data = STANDARD.encode(bytes.into_inner());
        let budget = Arc::new(Budget::default());
        let preview = decode(&data, "plot.png", &budget, 64).unwrap();
        assert_eq!(preview.pixels.size[0], 64);
        let original = decode_original(&data, "plot.png", &budget).unwrap();
        assert_eq!(original.rgba, pixels);
        assert_eq!(budget.used(), 4097 * 2 * 4 + 64 * 4);
        drop((original, preview));
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn document_sources_do_not_consume_the_raster_pixel_budget() {
        let budget = Arc::new(Budget::default());
        let source = budget.reserve_source(MAX_RETAINED * 4).unwrap();
        let pixels = budget.reserve(MAX_RETAINED).unwrap();
        assert_eq!(budget.used(), MAX_RETAINED * 5);
        assert!(budget.reserve(1).is_err());
        drop(pixels);
        assert!(budget.reserve(1).is_ok());
        drop(source);
        assert_eq!(budget.used(), 0);
    }

    #[test]
    fn concurrent_reservations_are_bounded_and_released() {
        let budget = Arc::new(Budget::default());
        let barrier = std::sync::Barrier::new(9);
        std::thread::scope(|scope| {
            let jobs: Vec<_> = (0..8)
                .map(|_| {
                    let budget = &budget;
                    let barrier = &barrier;
                    scope.spawn(move || {
                        let lease = budget.reserve(MAX_RETAINED / 4).ok();
                        barrier.wait();
                        barrier.wait();
                        drop(lease);
                    })
                })
                .collect();
            barrier.wait();
            assert_eq!(budget.used(), MAX_RETAINED);
            barrier.wait();
            for job in jobs {
                job.join().unwrap();
            }
        });
        assert_eq!(budget.used(), 0);
    }
}
