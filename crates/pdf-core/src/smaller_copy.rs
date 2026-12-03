//! Runs the bounded page search on the caller. Only individual renders use PDFium.

use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use ::compress::Progress;
use image::{codecs::jpeg::JpegEncoder, ExtendedColorType};

use crate::compress::check_cancel;
use crate::error::{CoreError, CoreResult};
use crate::render::RasterPage;
use crate::smaller_pdf::{RasterImage, RasterPlan};

const LADDER: [(u32, u8); 3] = [(150, 70), (120, 60), (100, 52)];
const MAX_PAGES: usize = 16;
const MAX_TOTAL_PIXELS: u64 = 120_000_000;
const MAX_JPEG_BYTES: usize = 24 * 1024 * 1024;
pub(crate) const TIME_LIMIT: Duration = Duration::from_secs(45);

pub(crate) struct SearchGoal {
    pub target: u64,
    pub baseline_bytes: usize,
    pub deadline: Instant,
}

pub(crate) struct Candidate {
    pub bytes: Vec<u8>,
    pub pages: Vec<u32>,
    pub dpi: u32,
    pub quality: u8,
}

fn encode(page: RasterPage, quality: u8) -> CoreResult<RasterImage> {
    let (width, height) = page.pixels.dimensions();
    let mut jpeg = Vec::new();
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg, quality);
    let rgb = page.pixels.as_raw();
    let grayscale = rgb
        .as_chunks::<3>()
        .0
        .iter()
        .all(|p| p[0] == p[1] && p[1] == p[2]);
    let result = if grayscale {
        let gray: Vec<_> = rgb
            .as_chunks::<3>()
            .0
            .iter()
            .map(|pixel| pixel[0])
            .collect();
        encoder.encode(&gray, width, height, ExtendedColorType::L8)
    } else {
        encoder.encode(rgb, width, height, ExtendedColorType::Rgb8)
    };
    result.map_err(|error| CoreError::Io(error.to_string()))?;
    Ok(RasterImage {
        jpeg,
        grayscale,
        width,
        height,
        matrix: page.matrix,
    })
}

pub(crate) fn search(
    plan: &RasterPlan,
    goal: SearchGoal,
    cancel: &AtomicBool,
    progress: &(dyn Fn(Progress) + Sync),
    mut render: impl FnMut(u32, u32) -> CoreResult<RasterPage>,
    mut verify: impl FnMut(Vec<u8>) -> CoreResult<Option<Vec<u8>>>,
) -> CoreResult<Option<Candidate>> {
    let SearchGoal {
        target,
        baseline_bytes,
        deadline,
    } = goal;
    let mut best: Option<Candidate> = None;
    let mut work_pixels = 0u64;
    'ladder: for (dpi, quality) in LADDER {
        // Once a rung meets the target, lower quality is useful only if it
        // meets the target with fewer rasterized pages.
        let limit = best
            .as_ref()
            .filter(|best| best.bytes.len() as u64 <= target)
            .map_or(MAX_PAGES, |best| best.pages.len() - 1);
        let mut images = Vec::new();
        let mut jpeg_bytes = 0usize;
        for &page in plan.pages().iter().take(MAX_PAGES) {
            check_cancel(cancel)?;
            if images.len() >= limit {
                break;
            }
            if work_pixels >= MAX_TOTAL_PIXELS || Instant::now() >= deadline {
                break 'ladder;
            }
            progress(Progress::Rasterize { page });
            let raster = match render(page, dpi) {
                Ok(raster) => raster,
                Err(CoreError::InvalidRequest(_)) => continue, // exceeds the per-page pixel cap
                Err(error) => return Err(error),
            };
            work_pixels += u64::from(raster.pixels.width()) * u64::from(raster.pixels.height());
            check_cancel(cancel)?;
            if Instant::now() >= deadline {
                break 'ladder;
            }
            let image = encode(raster, quality)?;
            check_cancel(cancel)?;
            if Instant::now() >= deadline {
                break 'ladder;
            }
            jpeg_bytes += image.jpeg.len();
            if jpeg_bytes > MAX_JPEG_BYTES {
                break;
            }
            images.push((page, image));
            let replacements: Vec<_> = images.iter().map(|(page, image)| (*page, image)).collect();
            let bytes = plan.build(&replacements)?;
            check_cancel(cancel)?;
            if Instant::now() >= deadline {
                break 'ladder;
            }
            let met = bytes.len() as u64 <= target;
            let improved = met
                || bytes.len()
                    < best
                        .as_ref()
                        .map_or(baseline_bytes, |best| best.bytes.len());
            if improved {
                if let Some(bytes) = verify(bytes)? {
                    best = Some(Candidate {
                        bytes,
                        pages: images.iter().map(|(page, _)| *page).collect(),
                        dpi,
                        quality,
                    });
                    if met {
                        break;
                    }
                }
            }
        }

        // Try dropping pages from the prefix without rendering them again. The bounded
        // pass can find a smaller subset even if one early entry made the prefix too big.
        if images.len() > 1 {
            let mut selected: Vec<_> = images.iter().map(|(page, image)| (*page, image)).collect();
            let mut i = selected.len();
            while i > 0 && selected.len() > 1 && Instant::now() < deadline {
                check_cancel(cancel)?;
                i -= 1;
                let removed = selected.remove(i);
                let bytes = plan.build(&selected)?;
                check_cancel(cancel)?;
                if Instant::now() >= deadline {
                    break 'ladder;
                }
                let met = bytes.len() as u64 <= target;
                let improved = match best.as_ref() {
                    Some(best) if best.bytes.len() as u64 <= target => {
                        met && selected.len() < best.pages.len()
                    }
                    _ => {
                        met || bytes.len()
                            < best
                                .as_ref()
                                .map_or(baseline_bytes, |best| best.bytes.len())
                    }
                };
                if improved {
                    if let Some(bytes) = verify(bytes)? {
                        best = Some(Candidate {
                            bytes,
                            pages: selected.iter().map(|(page, _)| *page).collect(),
                            dpi,
                            quality,
                        });
                        continue;
                    }
                }
                selected.insert(i, removed);
            }
        }
    }
    check_cancel(cancel)?;
    Ok(best)
}
