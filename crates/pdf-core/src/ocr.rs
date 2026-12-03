//! Versioned OCR requests on the PDFium worker.

use image::RgbImage;
use pdfium_render::prelude::*;
use serde::Serialize;

use crate::compress::SourceVersion;
use crate::document::OpenDoc;
use crate::{CoreError, CoreResult, DocId, PageObjectKind};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OcrSourceVersion {
    doc: DocId,
    version: SourceVersion,
}

pub struct OcrPageList {
    pub source: OcrSourceVersion,
    pub pages: Vec<OcrPageInfo>,
}

#[derive(Clone, Copy, Serialize)]
pub struct OcrPageInfo {
    pub page: u32,
    pub eligible: bool,
}

pub struct OcrRaster {
    pub pixels: RgbImage,
    pub matrix: [f32; 6],
}

pub struct OcrPageResult {
    pub page: u32,
    pub lines: Vec<::ocr::OcrLine>,
}

impl OcrSourceVersion {
    pub(crate) fn at_revision(doc: DocId, open: &OpenDoc, revision: u64) -> CoreResult<Self> {
        if revision != open.revision {
            return Err(CoreError::Stale);
        }
        Ok(Self {
            doc,
            version: SourceVersion::of(open),
        })
    }

    pub(crate) fn validate(self, id: DocId, open: &OpenDoc) -> CoreResult<()> {
        if self.doc == id && self.version == SourceVersion::of(open) {
            Ok(())
        } else {
            Err(CoreError::Stale)
        }
    }
}

pub(crate) fn eligible(open: &mut OpenDoc, index: u32) -> CoreResult<bool> {
    let page = crate::render::get_page(open, index)?;
    if !page
        .text()
        .map_err(|error| CoreError::Pdfium(format!("{error:?}")))?
        .all()
        .trim()
        .is_empty()
    {
        return Ok(false);
    }
    drop(page);
    scan_coverage(open, index)
}

pub(crate) fn scan_coverage(open: &mut OpenDoc, index: u32) -> CoreResult<bool> {
    let (width, height) = {
        let page = crate::render::get_page(open, index)?;
        let frame = crate::geometry::PageFrame::of(&page)?;
        (frame.displayed_width(), frame.displayed_height())
    };
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Ok(false);
    }
    let revision = open.revision;
    let objects = crate::images::list_page_objects(open, index, revision)?;
    Ok(objects
        .iter()
        .filter(|item| item.kind == PageObjectKind::Image)
        .any(|item| {
            let rect = item.rect;
            let x = (rect.x + rect.w).min(width) - rect.x.max(0.0);
            let y = (rect.y + rect.h).min(height) - rect.y.max(0.0);
            x.max(0.0) * y.max(0.0) >= 0.75 * width * height
        }))
}

pub(crate) fn pages(open: &mut OpenDoc, doc: DocId, revision: u64) -> CoreResult<OcrPageList> {
    pages_with(open, doc, revision, eligible)
}

pub(crate) fn pages_with(
    open: &mut OpenDoc,
    doc: DocId,
    revision: u64,
    eligible: impl Fn(&mut OpenDoc, u32) -> CoreResult<bool>,
) -> CoreResult<OcrPageList> {
    let source = OcrSourceVersion::at_revision(doc, open, revision)?;
    let pages = (0..open.doc.pages().len() as u32)
        .map(|page| {
            Ok(OcrPageInfo {
                page,
                eligible: eligible(open, page)?,
            })
        })
        .collect::<CoreResult<_>>()?;
    Ok(OcrPageList { source, pages })
}

pub(crate) fn raster(
    open: &mut OpenDoc,
    doc: DocId,
    source: OcrSourceVersion,
    page: u32,
    max_dpi: Option<u32>,
) -> CoreResult<OcrRaster> {
    source.validate(doc, open)?;
    if !eligible(open, page)? {
        return Err(CoreError::InvalidRequest(
            "This page is not an image-only scan.".into(),
        ));
    }
    raster_capped(open, page, max_dpi)
}

/// The raster handed to OCR: 300 DPI, or less when the scan itself holds fewer pixels, since
/// enlarging it adds no detail and costs recognition time.
pub(crate) fn raster_for_recognition(open: &OpenDoc, page: u32) -> CoreResult<OcrRaster> {
    raster_capped(open, page, None)
}

/// [`raster_for_recognition`], optionally no finer than `max_dpi` (kept within 72..=300). A
/// lower cap is the caller's choice to trade accuracy for speed.
fn raster_capped(open: &OpenDoc, page: u32, max_dpi: Option<u32>) -> CoreResult<OcrRaster> {
    let page = crate::render::get_page(open, page)?;
    let frame = crate::geometry::PageFrame::of(&page)?;
    let mut size = crate::render::ocr_size(frame, 300)?;
    let native = native_scale(&page).map(|scale| scale.max(MIN_SCALE));
    let cap = max_dpi.map(|dpi| f64::from(dpi.clamp(72, 300)) / 72.0);
    if let Some(scale) = [native, cap].into_iter().flatten().reduce(f64::min) {
        let side = |points: f32, limit: u32| {
            ((f64::from(points) * scale).round().max(1.0) as u32).min(limit)
        };
        size = (
            side(frame.displayed_width(), size.0),
            side(frame.displayed_height(), size.1),
        );
    }
    Ok(OcrRaster {
        pixels: crate::render::raster_region(&page, size, (0, 0), size)?,
        matrix: frame.raster_matrix(),
    })
}

/// 100 DPI. Below it Apple Vision read fewer words than from an enlarged render.
const MIN_SCALE: f64 = 100.0 / 72.0;

/// Pixels per point of the finest image on the page. `None` when that cannot be known: the page
/// has no image of its own, or has content (a form) whose images are not measured here.
fn native_scale(page: &PdfPage) -> Option<f64> {
    let mut finest: Option<f64> = None;
    for object in page.objects().iter() {
        if object.as_x_object_form_object().is_some() {
            return None;
        }
        let Some(image) = object.as_image_object() else {
            continue;
        };
        let matrix = image.matrix().ok()?;
        let across = f64::from(matrix.a()).hypot(f64::from(matrix.b()));
        let down = f64::from(matrix.c()).hypot(f64::from(matrix.d()));
        if !(across > 0.0 && down > 0.0) {
            return None;
        }
        let scale =
            (f64::from(image.width().ok()?) / across).max(f64::from(image.height().ok()?) / down);
        finest = Some(finest.map_or(scale, |best| best.max(scale)));
    }
    finest.filter(|scale| scale.is_finite() && *scale > 0.0)
}

pub(crate) fn raster_bitmap(open: &OpenDoc, page: u32) -> CoreResult<OcrRaster> {
    let page = crate::render::get_page(open, page)?;
    let frame = crate::geometry::PageFrame::of(&page)?;
    let size = crate::render::ocr_size(frame, 300)?;
    Ok(OcrRaster {
        pixels: crate::render::raster_region(&page, size, (0, 0), size)?,
        matrix: frame.raster_matrix(),
    })
}
