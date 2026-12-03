//! Reconstruct only the selected scan rectangle using a local Core ML model.

use std::io::{Cursor, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};

use image::{imageops, ImageFormat, RgbImage};
use pdfium_render::prelude::*;

use crate::{CoreError, CoreResult, RectPt};

const SIDE: u32 = 800;

fn error() -> CoreError {
    CoreError::InvalidRequest("The local model could not reconstruct this scan background.".into())
}

#[derive(Clone, Copy)]
struct PixelBox {
    x: u32,
    y: u32,
    w: u32,
    h: u32,
}

fn patch_bounds(rect: RectPt, page: (u32, u32), width: f32, height: f32) -> PixelBox {
    let sx = page.0 as f32 / width;
    let sy = page.1 as f32 / height;
    let x = (rect.x * sx).floor() as u32;
    let y = (rect.y * sy).floor() as u32;
    PixelBox {
        x,
        y,
        w: (((rect.x + rect.w) * sx).ceil() as u32)
            .min(page.0)
            .saturating_sub(x),
        h: (((rect.y + rect.h) * sy).ceil() as u32)
            .min(page.1)
            .saturating_sub(y),
    }
}

fn context(patch: PixelBox, page: (u32, u32)) -> PixelBox {
    let side = patch.w.max(patch.h).saturating_add(160).max(320);
    let w = side.min(page.0);
    let h = side.min(page.1);
    PixelBox {
        x: (patch.x + patch.w / 2)
            .saturating_sub(w / 2)
            .min(page.0 - w),
        y: (patch.y + patch.h / 2)
            .saturating_sub(h / 2)
            .min(page.1 - h),
        w,
        h,
    }
}

fn model_patch(patch: PixelBox, context: PixelBox) -> PixelBox {
    let sx = SIDE as f64 / f64::from(context.w);
    let sy = SIDE as f64 / f64::from(context.h);
    let x = patch.x - context.x;
    let y = patch.y - context.y;
    let left = (f64::from(x) * sx).floor() as u32;
    let top = (f64::from(y) * sy).floor() as u32;
    PixelBox {
        x: left,
        y: top,
        w: ((f64::from(x + patch.w) * sx).ceil() as u32).min(SIDE) - left,
        h: ((f64::from(y + patch.h) * sy).ceil() as u32).min(SIDE) - top,
    }
}

pub(crate) struct InpaintJob {
    crop: RgbImage,
    mask: PixelBox,
}

/// PDFium-only preparation for background reconstruction: extracts bounds and rasterizes
/// the context crop on the worker thread.
pub(crate) fn prepare_inpaint(page: &PdfPage, rect: RectPt) -> CoreResult<InpaintJob> {
    let frame = crate::geometry::PageFrame::of(page)?;
    let size = crate::render::ocr_size(frame, 144)?;
    let patch = patch_bounds(
        rect,
        size,
        frame.displayed_width(),
        frame.displayed_height(),
    );
    if patch.w == 0 || patch.h == 0 {
        return Err(error());
    }
    let context = context(patch, size);
    let mask = model_patch(patch, context);
    let crop =
        crate::render::raster_region(page, size, (context.x, context.y), (context.w, context.h))?;
    Ok(InpaintJob { crop, mask })
}

/// Off-worker CPU + Core ML subprocess execution for background reconstruction.
pub(crate) fn run_inpaint(
    job: InpaintJob,
    helper: &Path,
    model: &Path,
    cancelled: &AtomicBool,
) -> CoreResult<Vec<u8>> {
    if cancelled.load(Ordering::SeqCst) {
        return Err(CoreError::Cancelled);
    }
    let resized = imageops::resize(&job.crop, SIDE, SIDE, imageops::FilterType::Triangle);

    let pixel_count = (SIDE * SIDE) as usize;
    let mut input = resized.into_raw();
    input.resize(pixel_count * 4, 0);
    for y in job.mask.y..job.mask.y + job.mask.h {
        let start = pixel_count * 3 + (y * SIDE + job.mask.x) as usize;
        input[start..start + job.mask.w as usize].fill(255);
    }

    let mut child = Command::new(helper)
        .arg(model)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| error())?;
    let sent = child.stdin.take().ok_or_else(error)?.write_all(&input);
    let output = child.wait_with_output().map_err(|_| error())?;
    if cancelled.load(Ordering::SeqCst) {
        return Err(CoreError::Cancelled);
    }
    if sent.is_err() || !output.status.success() || output.stdout.len() != pixel_count * 3 {
        return Err(error());
    }
    let image = RgbImage::from_raw(SIDE, SIDE, output.stdout).ok_or_else(error)?;
    let cropped =
        imageops::crop_imm(&image, job.mask.x, job.mask.y, job.mask.w, job.mask.h).to_image();
    let mut png = Cursor::new(Vec::new());
    cropped
        .write_to(&mut png, ImageFormat::Png)
        .map_err(|_| error())?;
    Ok(png.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mask_stays_within_input_for_a_line_near_the_page_edge() {
        let size = (1200, 1600);
        let patch = patch_bounds(
            RectPt {
                x: 550.0,
                y: 783.5,
                w: 50.0,
                h: 16.5,
            },
            size,
            600.0,
            800.0,
        );
        let window = context(patch, size);
        let mask = model_patch(patch, window);
        assert_eq!(mask.x + mask.w, SIDE);
        assert_eq!(mask.y + mask.h, SIDE);
        assert!(mask.x > 0 && mask.y > 0);
    }
}
