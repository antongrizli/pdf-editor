//! Revision-scoped edits to individual scan lines.

use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use ::ocr::{OcrLine, OcrQuad};
use lopdf::content::Content;
use lopdf::Object;
use pdfium_render::prelude::*;
use serde::Serialize;
use serde_json::Value;

use super::background::strict_paper_colour;
use super::commit::{
    check_box_request, check_integrity, has_visible_text, prepare, preview_text_box,
    replacement_box, Target,
};
use super::content_stream::{apply_patches, decode_page_streams, page_streams, StreamPatch};
use super::replace::verify_drawing_appearance;
use super::source_index::{index_page, PageSource};
use super::{FontNotice, LayoutPreview};
use crate::document::OpenDoc;
use crate::edit::record_edit;
use crate::geometry::PageFrame;
use crate::ocr::{self, OcrRaster, OcrSourceVersion};
use crate::render::get_page;
use crate::{CoreError, CoreResult, DocId, PageObjectKind, RectPt};

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanLineInfo {
    pub id: u32,
    pub text: String,
    pub rect: RectPt,
    pub frame: RectPt,
    pub paper: Option<[u8; 3]>,
    pub size_pt: f32,
    pub reconstruct_background: bool,
    pub reason: Option<String>,
}

#[derive(Clone)]
pub struct ScanLineTarget {
    info: ScanLineInfo,
    page: u32,
    source: OcrSourceVersion,
    shows: Vec<(usize, Range<usize>)>,
    protected: Arc<[RectPt]>,
    excluded: usize,
    reconstructed: Arc<OnceLock<Vec<u8>>>,
}

impl ScanLineTarget {
    pub fn info(&self) -> &ScanLineInfo {
        &self.info
    }

    pub(crate) fn page(&self) -> u32 {
        self.page
    }

    fn protected(&self) -> impl Iterator<Item = RectPt> + '_ {
        self.protected
            .iter()
            .copied()
            .enumerate()
            .filter_map(|(index, rect)| (index != self.excluded).then_some(rect))
    }
}

fn invalid(message: &str) -> CoreError {
    CoreError::InvalidRequest(message.into())
}

fn pdfium(error: impl std::fmt::Debug) -> CoreError {
    CoreError::Pdfium(format!("{error:?}"))
}

fn overlaps(a: RectPt, b: RectPt) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

fn covers(a: RectPt, b: RectPt) -> bool {
    a.x <= b.x && a.y <= b.y && a.x + a.w >= b.x + b.w && a.y + a.h >= b.y + b.h
}

fn line_rect(quad: OcrQuad, frame: PageFrame) -> Option<(RectPt, bool)> {
    let corners = [
        quad.top_left,
        quad.top_right,
        quad.bottom_left,
        quad.bottom_right,
    ];
    if !corners.iter().flatten().all(|p| (0.0..=1.0).contains(p)) {
        return None;
    }
    let width = frame.displayed_width();
    let height = frame.displayed_height();
    let left = corners
        .iter()
        .map(|point| point[0] * width)
        .fold(f32::INFINITY, f32::min);
    let right = corners
        .iter()
        .map(|point| point[0] * width)
        .fold(0.0, f32::max);
    let top = corners
        .iter()
        .map(|point| point[1] * height)
        .fold(f32::INFINITY, f32::min);
    let bottom = corners
        .iter()
        .map(|point| point[1] * height)
        .fold(0.0, f32::max);
    if right - left < 1.0 || bottom - top < 1.0 {
        return None;
    }
    let horizontal = |a: [f32; 2], b: [f32; 2]| {
        let dx = (b[0] - a[0]) * width;
        let dy = (b[1] - a[1]) * height;
        dx > 0.0 && dy.abs() <= dx * 5_f32.to_radians().tan()
    };
    Some((
        RectPt {
            x: left,
            y: top,
            w: right - left,
            h: bottom - top,
        },
        horizontal(quad.top_left, quad.top_right)
            && horizontal(quad.bottom_left, quad.bottom_right),
    ))
}

/// Resolve slight OCR box overlap only when the scan shows a light separator across
/// both lines. A real collision, or an ambiguous boundary, keeps both boxes protected.
fn separate_scan_lines(
    open: &OpenDoc,
    page: u32,
    frame: PageFrame,
    lines: &mut [(String, RectPt, bool)],
    cancelled: &AtomicBool,
) -> CoreResult<()> {
    let mut raster = None;
    for index in 1..lines.len() {
        if cancelled.load(Ordering::SeqCst) {
            return Err(CoreError::Cancelled);
        }
        let (earlier, later) = lines.split_at_mut(index);
        let (_, current, flat) = &mut later[0];
        if !*flat {
            continue;
        }
        for (_, other, other_flat) in earlier {
            if !*other_flat || !overlaps(*current, *other) {
                continue;
            }
            let (upper, lower) = if current.y < other.y {
                (&mut *current, &mut *other)
            } else {
                (&mut *other, &mut *current)
            };
            let upper_end = upper.y + upper.h;
            let lower_end = lower.y + lower.h;
            let overlap = upper_end - lower.y;
            if overlap > 2.0 || overlap > 0.2 * upper.h.min(lower.h) {
                continue;
            }
            if raster.is_none() {
                raster = Some(ocr::raster_bitmap(open, page)?.pixels);
            }
            let pixels = raster.as_ref().expect("scan raster loaded");
            let sx = pixels.width() as f32 / frame.displayed_width();
            let sy = pixels.height() as f32 / frame.displayed_height();
            let left = (upper.x.min(lower.x) * sx).floor() as u32;
            let right = ((upper.x + upper.w).max(lower.x + lower.w) * sx).ceil() as u32;
            let first = (lower.y * sy).ceil() as u32;
            let end = (upper_end * sy).floor() as u32;
            if let Some(row) = (first..end.min(pixels.height())).find(|&row| {
                (left..right.min(pixels.width())).all(|column| {
                    let [r, g, b] = pixels.get_pixel(column, row).0.map(u32::from);
                    3 * r + 6 * g + b >= 1300
                })
            }) {
                // Leave the entire separator pixel outside both cover patches.
                upper.h = row as f32 / sy - upper.y;
                lower.y = (row + 1) as f32 / sy;
                lower.h = lower_end - lower.y;
            }
        }
    }
    Ok(())
}

fn content_operations(open: &mut OpenDoc, page: u32) -> CoreResult<Content> {
    open.source()?;
    let doc = &open
        .source_cache
        .as_ref()
        .expect("source() filled cache")
        .doc;
    let page_id = doc
        .page_iter()
        .nth(page as usize)
        .ok_or_else(|| invalid("Cannot locate the scan page."))?;
    let (streams, _) = page_streams(doc, page_id)?;
    let (bytes, _) = decode_page_streams(doc, &streams)?;
    Content::decode_strict(&bytes).map_err(|_| invalid("Cannot read the scan content safely."))
}

fn has_mark(content: &Content, name: &[u8]) -> bool {
    content.operations.iter().any(|op| {
        op.operator == "BMC" && matches!(op.operands.as_slice(), [Object::Name(tag)] if tag == name)
    })
}

pub(crate) fn eligible(open: &mut OpenDoc, page: u32) -> CoreResult<bool> {
    if ocr::eligible(open, page)? {
        return Ok(true);
    }
    if !ocr::scan_coverage(open, page)? {
        return Ok(false);
    }
    Ok(content_operations(open, page)
        .is_ok_and(|ops| has_mark(&ops, b"PdfEditorOcr") || has_mark(&ops, b"PdfEditorScanPatch")))
}

/// Checks that `page` has an editable scan at `revision`, without rendering it.
pub(crate) fn editable_source(
    open: &mut OpenDoc,
    doc: DocId,
    revision: u64,
    page: u32,
) -> CoreResult<OcrSourceVersion> {
    let source = OcrSourceVersion::at_revision(doc, open, revision)?;
    if !eligible(open, page)? {
        return Err(invalid("This page does not have an editable scan."));
    }
    Ok(source)
}

pub(crate) fn raster(
    open: &mut OpenDoc,
    doc: DocId,
    revision: u64,
    page: u32,
) -> CoreResult<(OcrSourceVersion, OcrRaster)> {
    let source = editable_source(open, doc, revision, page)?;
    Ok((source, ocr::raster_for_recognition(open, page)?))
}

/// Accept only the text grammar emitted by Make searchable. Every Tj has an explicit Tm,
/// so removing one show cannot move subsequent words, including legacy unmarked lines.
fn editor_shows(content: &Content) -> CoreResult<Vec<(usize, Option<i64>)>> {
    let mut shows = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut state = 0;
    let mut marker = None;
    let bad = || invalid("The existing OCR text cannot be matched safely.");
    for (index, op) in content.operations.iter().enumerate() {
        let args = op.operands.as_slice();
        if state == 0 {
            if op.operator == "BMC"
                && matches!(args, [Object::Name(name)] if name == b"PdfEditorOcr")
            {
                state = 1;
            }
            continue;
        }
        state = match (state, op.operator.as_str(), args) {
            (1, "BT", []) => 2,
            (2, "Tf", [Object::Name(_), size]) if size.as_float().ok() == Some(1.0) => 3,
            (3, "Tr", [Object::Integer(3)]) => 4,
            (4, "BDC", [Object::Name(name), Object::Dictionary(dict)])
                if name == b"PdfEditorOcrLine" && marker.is_none() =>
            {
                let id = dict
                    .get(b"ID")
                    .and_then(Object::as_i64)
                    .map_err(|_| bad())?;
                if !seen.insert(id) {
                    return Err(bad());
                }
                marker = Some(id);
                4
            }
            (4, "EMC", []) if marker.is_some() => {
                marker = None;
                4
            }
            (4, "Tm", nums)
                if nums.len() == 6
                    && nums
                        .iter()
                        .all(|num| num.as_float().is_ok_and(f32::is_finite)) =>
            {
                5
            }
            (5, "Tj", [Object::String(bytes, _)]) => {
                if !bytes.is_empty() {
                    shows.push((index, marker));
                }
                4
            }
            (4, "ET", []) if marker.is_none() => 6,
            (6, "EMC", []) => 0,
            _ => return Err(bad()),
        };
    }
    if state != 0 {
        return Err(bad());
    }
    Ok(shows)
}

fn compact(text: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    text.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .nfc()
        .collect()
}

fn find_shows(
    source: &PageSource,
    allowed: &[(usize, Option<i64>)],
    frame: PageFrame,
    rect: RectPt,
    recognized: &str,
) -> Option<Vec<(usize, Range<usize>)>> {
    let mut selected = Vec::new();
    let mut text = String::new();
    let mut marker = None;
    for show in &source.shows {
        let Ok(index) = allowed.binary_search_by_key(&show.op, |entry| entry.0) else {
            continue;
        };
        let position = show.position?;
        let (x, y) = frame.to_displayed_point(position.x, position.y);
        if x >= rect.x - 1.5 && x <= rect.x + rect.w + 0.5 && y >= rect.y && y <= rect.y + rect.h {
            let id = allowed[index].1;
            if marker.is_some_and(|prev| prev != id) {
                return None;
            }
            marker = Some(id);
            selected.push((show.stream, show.span.clone()?));
            text.push_str(&show.text);
        }
    }
    if let Some(Some(id)) = marker {
        if selected.len() != allowed.iter().filter(|entry| entry.1 == Some(id)).count() {
            return None;
        }
    }
    (!selected.is_empty() && compact(&text) == compact(recognized)).then_some(selected)
}

fn protect_pdfium_objects(
    object: &PdfPageObject,
    frame: PageFrame,
    transform: PdfMatrix,
    depth: usize,
    protect_invisible: bool,
    paint: &mut Vec<RectPt>,
) -> CoreResult<()> {
    if let Some(form) = object.as_x_object_form_object() {
        if depth < 8 {
            let next = form.matrix().map_err(pdfium)?.multiply(transform);
            for child in form.iter() {
                protect_pdfium_objects(&child, frame, next, depth + 1, protect_invisible, paint)?;
            }
            return Ok(());
        }
    } else if object.as_text_object().is_none_or(|text| {
        !protect_invisible && text.render_mode() == PdfPageTextRenderMode::Invisible
    }) && object.as_shading_object().is_none()
        && object.as_path_object().is_none()
    {
        return Ok(());
    }
    let bounds = object.bounds().map_err(pdfium)?;
    paint.push(super::extract::displayed_bounds(
        frame,
        &bounds.to_rect(),
        transform,
    ));
    Ok(())
}

pub(crate) fn prepare_lines(
    open: &mut OpenDoc,
    doc: DocId,
    version: OcrSourceVersion,
    page: u32,
    lines: Vec<OcrLine>,
    cancelled: &AtomicBool,
) -> CoreResult<Vec<ScanLineTarget>> {
    if cancelled.load(Ordering::SeqCst) {
        return Err(CoreError::Cancelled);
    }
    if lines.len() > 512 {
        return Err(invalid(
            "This page contains too many recognized lines for scan editing.",
        ));
    }
    version.validate(doc, open)?;
    if !eligible(open, page)? {
        return Err(invalid("This page does not have an editable scan."));
    }
    let ops = content_operations(open, page)?;
    let has_ocr = has_mark(&ops, b"PdfEditorOcr");
    let allowed = editor_shows(&ops);
    let objects = crate::images::list_page_objects_strict(open, page, open.revision)?;
    let cache = open.source_cache.as_ref().expect("source() filled cache");
    let source = index_page(&cache.doc, page)?;
    let original = get_page(open, page)?;
    let frame = PageFrame::of(&original)?;
    let page_area = frame.displayed_width() * frame.displayed_height();
    let full_page = RectPt {
        x: 0.0,
        y: 0.0,
        w: frame.displayed_width(),
        h: frame.displayed_height(),
    };
    let base_image = objects
        .iter()
        .filter(|object| object.kind == PageObjectKind::Image)
        .filter(|object| intersection_area(object.rect, full_page) >= page_area * 0.75)
        .max_by(|a, b| {
            intersection_area(a.rect, full_page).total_cmp(&intersection_area(b.rect, full_page))
        });
    let mut paint: Vec<_> = objects
        .iter()
        .filter(|object| base_image.is_none_or(|base| base.id != object.id))
        .map(|object| object.rect)
        .collect();
    for object in original.objects().iter() {
        protect_pdfium_objects(&object, frame, PdfMatrix::IDENTITY, 0, !has_ocr, &mut paint)?;
    }
    for annotation in original.annotations().iter() {
        paint.push(frame.to_displayed_rect(&annotation.bounds().map_err(pdfium)?));
    }
    let mut recognized: Vec<_> = lines
        .into_iter()
        .filter(|line| !line.text.trim().is_empty())
        .filter_map(|line| line_rect(line.quad, frame).map(|(rect, flat)| (line.text, rect, flat)))
        .collect();
    separate_scan_lines(open, page, frame, &mut recognized, cancelled)?;
    let first_line = paint.len();
    paint.extend(recognized.iter().map(|(_, rect, _)| *rect));
    let protection: Arc<[RectPt]> = paint.into();
    let mut result = Vec::new();
    for (index, (text, bounds, flat)) in recognized.iter().enumerate() {
        if cancelled.load(Ordering::SeqCst) {
            return Err(CoreError::Cancelled);
        }
        let excluded = first_line + index;
        let protected: Vec<_> = protection
            .iter()
            .copied()
            .enumerate()
            .filter_map(|(index, item)| (index != excluded).then_some(item))
            .collect();
        // The paper patch gets a small margin where space permits. Neighboring OCR
        // lines contribute their detected bounds, without sharing that paint margin.
        let x = (bounds.x - 0.75).max(0.0);
        let y = (bounds.y - 0.75).max(0.0);
        let padded = RectPt {
            x,
            y,
            w: (bounds.x + bounds.w + 0.75).min(full_page.w) - x,
            h: (bounds.y + bounds.h + 0.75).min(full_page.h) - y,
        };
        let can_cover = |rect| {
            base_image.is_some_and(|image| covers(image.rect, rect))
                && !protected.iter().any(|item| overlaps(rect, *item))
        };
        let rect = if can_cover(padded) { padded } else { *bounds };
        let mut reason = if !flat {
            Some("This scan line is angled.")
        } else if base_image.is_none_or(|image| !covers(image.rect, rect)) {
            Some("This line is outside the main scan image.")
        } else if protected.iter().any(|item| overlaps(rect, *item)) {
            Some("This line overlaps other page content.")
        } else {
            None
        };
        let shows = if has_ocr && reason.is_none() {
            allowed
                .as_ref()
                .ok()
                .and_then(|allowed| find_shows(&source, allowed, frame, rect, text))
                .unwrap_or_else(|| {
                    reason = Some("The existing OCR text cannot be matched to this line.");
                    Vec::new()
                })
        } else {
            Vec::new()
        };
        let paper = if reason.is_none() {
            strict_paper_colour(&original, rect, &protected)?
        } else {
            None
        };
        let size_pt = (rect.h * 0.78).clamp(4.0, 72.0);
        let frame = replacement_box(rect, 1, &protected, frame.displayed_width());
        result.push(ScanLineTarget {
            info: ScanLineInfo {
                id: index as u32,
                text: text.clone(),
                rect,
                frame,
                paper,
                size_pt,
                reconstruct_background: paper.is_none() && reason.is_none(),
                reason: reason.map(str::to_owned),
            },
            page,
            source: version,
            shows,
            protected: protection.clone(),
            excluded,
            reconstructed: Arc::new(OnceLock::new()),
        });
    }
    Ok(result)
}

fn intersection_area(a: RectPt, b: RectPt) -> f32 {
    ((a.x + a.w).min(b.x + b.w) - a.x.max(b.x)).max(0.0)
        * ((a.y + a.h).min(b.y + b.h) - a.y.max(b.y)).max(0.0)
}

fn check(target: &ScanLineTarget, open: &OpenDoc, doc: DocId) -> CoreResult<()> {
    target.source.validate(doc, open)?;
    if let Some(reason) = &target.info.reason {
        return Err(invalid(reason));
    }
    if target.info.paper.is_none() && target.reconstructed.get().is_none() {
        return Err(invalid(
            "Reconstruct the scan background before applying the edit.",
        ));
    }
    Ok(())
}

pub(crate) fn recognition_crop(
    open: &OpenDoc,
    doc: DocId,
    target: &ScanLineTarget,
) -> CoreResult<image::RgbImage> {
    target.source.validate(doc, open)?;
    let page = get_page(open, target.page)?;
    let frame = PageFrame::of(&page)?;
    let size = crate::render::ocr_size(frame, 300)?;
    let rect = target.info.rect;
    let sx = size.0 as f32 / frame.displayed_width();
    let sy = size.1 as f32 / frame.displayed_height();
    let x = (rect.x * sx).floor() as u32;
    let y = (rect.y * sy).floor() as u32;
    let right = ((rect.x + rect.w) * sx).ceil() as u32;
    let bottom = ((rect.y + rect.h) * sy).ceil() as u32;
    let width = right.min(size.0).saturating_sub(x);
    let height = bottom.min(size.1).saturating_sub(y);
    if width == 0 || height == 0 {
        return Err(invalid("This scan line has no usable image area."));
    }
    crate::render::raster_region(&page, size, (x, y), (width, height))
}

pub(crate) enum ReconstructPrep {
    Cached(Vec<u8>),
    Crop(super::inpaint::InpaintJob),
}

pub(crate) fn prepare_reconstruct(
    open: &OpenDoc,
    doc: DocId,
    target: &ScanLineTarget,
    cancelled: &AtomicBool,
) -> CoreResult<ReconstructPrep> {
    target.source.validate(doc, open)?;
    if !target.info.reconstruct_background {
        return Err(invalid(
            "This line does not support background reconstruction.",
        ));
    }
    if cancelled.load(Ordering::SeqCst) {
        return Err(CoreError::Cancelled);
    }
    if let Some(png) = target.reconstructed.get() {
        return Ok(ReconstructPrep::Cached(png.clone()));
    }
    let page = get_page(open, target.page)?;
    let job = super::inpaint::prepare_inpaint(&page, target.info.rect)?;
    Ok(ReconstructPrep::Crop(job))
}

pub(crate) fn finish_reconstruct(
    target: &ScanLineTarget,
    job: super::inpaint::InpaintJob,
    helper: &std::path::Path,
    model: &std::path::Path,
    cancelled: &AtomicBool,
) -> CoreResult<Vec<u8>> {
    if cancelled.load(Ordering::SeqCst) {
        return Err(CoreError::Cancelled);
    }
    if let Some(png) = target.reconstructed.get() {
        return Ok(png.clone());
    }
    let png = super::inpaint::run_inpaint(job, helper, model, cancelled)?;
    if cancelled.load(Ordering::SeqCst) {
        return Err(CoreError::Cancelled);
    }
    Ok(target.reconstructed.get_or_init(|| png).clone())
}

pub(crate) fn preview(
    open: &mut OpenDoc,
    system: &dyn fonts::SystemFontSource,
    doc: DocId,
    target: &ScanLineTarget,
    content: &Value,
    rect: Option<RectPt>,
) -> CoreResult<LayoutPreview> {
    check(target, open, doc)?;
    let mut preview = preview_text_box(
        open,
        system,
        target.page,
        rect.unwrap_or(target.info.frame),
        open.revision,
        content,
    )?;
    preview.overlaps = target
        .protected()
        .filter(|rect| overlaps(*rect, preview.rect))
        .collect();
    Ok(preview)
}

fn positions(page: &PdfPage, needle: &str, target: RectPt) -> CoreResult<usize> {
    let frame = PageFrame::of(page)?;
    let text = page.text().map_err(pdfium)?;
    let options = PdfSearchOptions::new();
    let search = text.search(&compact(needle), &options).map_err(pdfium)?;
    Ok(search
        .iter(PdfSearchDirection::SearchForward)
        .filter(|result| {
            result
                .iter()
                .any(|segment| overlaps(frame.to_displayed_rect(&segment.bounds()), target))
        })
        .count())
}

fn region_text(page: &PdfPage, rect: RectPt) -> CoreResult<String> {
    let frame = PageFrame::of(page)?;
    let (x0, y0) = frame.to_user_point(rect.x, rect.y);
    let (x1, y1) = frame.to_user_point(rect.x + rect.w, rect.y + rect.h);
    let bounds = PdfRect::new_from_values(y0.min(y1), x0.min(x1), y0.max(y1), x0.max(x1));
    Ok(page.text().map_err(pdfium)?.inside_rect(bounds))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn commit(
    engine: &'static Pdfium,
    open: &mut OpenDoc,
    system: &dyn fonts::SystemFontSource,
    doc: DocId,
    target: &ScanLineTarget,
    content: &Value,
    rect: Option<RectPt>,
    cancelled: &AtomicBool,
) -> CoreResult<Vec<FontNotice>> {
    check(target, open, doc)?;
    if cancelled.load(Ordering::SeqCst) {
        return Err(CoreError::Cancelled);
    }
    let page = target.page;
    let revision = open.revision;
    let rect = rect.unwrap_or(target.info.frame);
    let visible = has_visible_text(content);
    let written_bounds = if visible {
        check_box_request(open, page, revision, rect)?;
        let layout = preview(open, system, doc, target, content, Some(rect))?;
        if layout.exceeds_page || layout.overflows_frame || !layout.overlaps.is_empty() {
            return Err(invalid("The replacement would overlap other page content."));
        }
        vec![layout.rect]
    } else {
        Vec::new()
    };
    let patch = target.info.rect;
    open.source()?;
    let original_cache = open.source_cache.as_ref().expect("source() filled cache");
    let source = index_page(&original_cache.doc, page)?;
    let mut candidate = original_cache.doc.clone();
    let matrix = PageFrame::of(&get_page(open, page)?)?.rect_matrix(patch);
    let [a, b, c, d, e, f] = matrix;
    let paint = if let Some(paper) = target.info.paper {
        let [red, green, blue] = paper.map(|channel| f64::from(channel) / 255.0);
        format!("{red:.6} {green:.6} {blue:.6} rg 0 0 1 1 re f")
    } else {
        let png = target.reconstructed.get().ok_or(CoreError::Stale)?;
        let prepared = crate::images::prepare_image(png)?;
        let slot = super::embed::ResourceSlot::plan(&candidate, source.page_id, "XObject", "Scan")?;
        if candidate.max_id == u32::MAX {
            return Err(invalid("Cannot allocate a scan patch image."));
        }
        let image = candidate.add_object(prepared.image);
        let resource = slot.register(&mut candidate, image);
        let name = std::str::from_utf8(&resource).map_err(|_| CoreError::TextReadBack)?;
        format!("/{name} Do")
    };
    let append = format!(
        "/PdfEditorScanPatch BMC q {a:.6} {b:.6} {c:.6} {d:.6} {e:.6} {f:.6} cm {paint} Q EMC"
    );
    let patches: Vec<_> = target
        .shows
        .iter()
        .map(|(stream, range)| StreamPatch {
            stream: *stream,
            span: range.clone(),
            // Preserve the OCR stream grammar for subsequent line edits.
            bytes: b" <> Tj ".to_vec(),
        })
        .collect();
    apply_patches(&mut candidate, &source, &patches, Some(append.as_bytes()))?;
    check_integrity(&original_cache.doc, &candidate, page)?;
    let mut data = Vec::new();
    candidate
        .save_to(&mut data)
        .map_err(|error| CoreError::Io(error.to_string()))?;
    let covered = open.reload(engine, data)?;
    {
        let original = get_page(open, page)?;
        let clean = covered.pages().get(page as PdfPageIndex).map_err(pdfium)?;
        verify_drawing_appearance(&original, &clean, &[], &[patch])?;
        if !patches.is_empty()
            && (positions(&original, &target.info.text, patch)? != 1
                || positions(&clean, &target.info.text, patch)? != 0)
        {
            return Err(CoreError::TextReadBack);
        }
        if !region_text(&clean, patch)?.trim().is_empty() {
            return Err(CoreError::TextReadBack);
        }
    }
    let original_cache = open.source_cache.take().expect("source remains cached");
    let (candidate, notices) = if visible {
        let original = std::mem::replace(&mut open.doc, covered);
        let result = (|| {
            open.source()?;
            let source = open.source_cache.as_ref().expect("source filled");
            prepare(
                engine,
                open,
                source,
                system,
                page,
                &Target::NewBox(rect),
                content,
            )?
            .ok_or(CoreError::TextReadBack)
        })();
        open.doc = original;
        open.source_cache = Some(original_cache);
        result?
    } else {
        open.source_cache = Some(original_cache);
        (covered, Vec::new())
    };
    {
        let original = get_page(open, page)?;
        let edited = candidate
            .pages()
            .get(page as PdfPageIndex)
            .map_err(pdfium)?;
        verify_drawing_appearance(&original, &edited, &[patch], &written_bounds)?;
        if visible && region_text(&edited, written_bounds[0])?.trim().is_empty() {
            return Err(CoreError::TextReadBack);
        }
    }
    target.source.validate(doc, open)?;
    if cancelled.load(Ordering::SeqCst) {
        return Err(CoreError::Cancelled);
    }
    let snapshot = open
        .source_cache
        .take()
        .expect("original cache restored")
        .bytes;
    open.doc = candidate;
    record_edit(open, snapshot);
    Ok(notices)
}
