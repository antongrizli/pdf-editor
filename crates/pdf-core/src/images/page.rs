//! Images placed on a page as page content inside a persistent marked-content section:
//!
//! ```text
//! /PdfEditorImage <</ID (0123456789abcdef)>> BDC
//! q a b c d e f cm /Img1 Do Q
//! EMC
//! ```
//!
//! The marker survives a PDFium save, so the image stays editable after the file is reopened. Only a
//! section in exactly this shape is listed or changed.

use std::collections::HashSet;
use std::ops::Range;

use lopdf::{Document, Object, ObjectId};
use pdfium_render::prelude::*;
use serde::Serialize;

use super::prepare_image;
use crate::document::OpenDoc;
use crate::edit::record_edit;
use crate::error::{CoreError, CoreResult};
use crate::geometry::PageFrame;
use crate::markup::new_name;
use crate::text::commit::{check_integrity, check_revision_page, commit_drawing};
use crate::text::content_stream::{apply_patches, page_streams, StreamPatch};
use crate::text::replace::verify_drawing_appearance;
use crate::text::source_index::{index_page, PageSource};
use crate::text::ResourceSlot;
use crate::RectPt;

const MARKER_PREFIX: &str = "/PdfEditorImage <</ID (";
const MARKER_SUFFIX: &str = ")>> BDC";
const NAME_PREFIX: &str = "Img";
const MAX_STREAM_BYTES: usize = 16 * 1024 * 1024;

fn refused(message: &str) -> CoreError {
    CoreError::InvalidRequest(message.into())
}

/// An image this editor placed on a page.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageImage {
    /// 16 lowercase hex characters, stable across save and reopen.
    pub id: String,
    pub page: u32,
    /// In displayed page points (top-left origin).
    pub rect: RectPt,
    /// The image's rotation on the displayed page: 0, 90, -90 or 180.
    pub rotation: i32,
}

/// One exact marked section found in a page's content streams.
pub(super) struct Section {
    pub id: String,
    pub stream: usize,
    pub span: Range<usize>,
    pub rect: RectPt,
    pub name: String,
    pub rotation: i32,
}

fn valid_id(id: &str) -> bool {
    id.len() == 16
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

pub(super) fn section_content(id: &str, matrix: [f32; 6], name: &str) -> Vec<u8> {
    let matrix = matrix
        .map(|value| crate::text::decimal(f64::from(value)))
        .join(" ");
    format!("{MARKER_PREFIX}{id}{MARKER_SUFFIX}\nq {matrix} cm /{name} Do Q\nEMC\n").into_bytes()
}

fn parse_drawing(line: &[u8]) -> Option<([f32; 6], String)> {
    let (matrix, name) = std::str::from_utf8(line)
        .ok()?
        .strip_prefix("q ")?
        .strip_suffix(" Do Q")?
        .split_once(" cm /")?;
    if !name.starts_with(NAME_PREFIX) || !name.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let numbers: Vec<f32> = matrix
        .split_ascii_whitespace()
        .map(str::parse)
        .collect::<Result<_, _>>()
        .ok()?;
    let matrix: [f32; 6] = numbers.try_into().ok()?;
    matrix
        .iter()
        .all(|v| v.is_finite())
        .then_some((matrix, name.to_owned()))
}

/// The displayed rectangle and rotation of an image drawn with `matrix` (unit square to user space).
fn displayed(frame: PageFrame, matrix: [f32; 6]) -> (RectPt, i32) {
    let [a, b, c, d, e, f] = matrix;
    let (x1, y1) = frame.to_displayed_point(e, f);
    let (x2, y2) = frame.to_displayed_point(e + a + c, f + b + d);
    let rect = RectPt {
        x: x1.min(x2),
        y: y1.min(y2),
        w: (x1 - x2).abs(),
        h: (y1 - y2).abs(),
    };
    let (right_x, right_y) = frame.to_displayed_point(e + a, f + b);
    let (dx, dy) = (right_x - x1, right_y - y1);
    let rotation = if dx.abs() > dy.abs() {
        if dx < 0.0 {
            180
        } else {
            0
        }
    } else if dy < 0.0 {
        -90
    } else {
        90
    };
    (rect, rotation)
}

/// Every exact section of the page, in content order; an id that repeats is kept once (the first).
pub(super) fn sections(doc: &Document, streams: &[ObjectId], frame: PageFrame) -> Vec<Section> {
    let mut found = Vec::new();
    let mut seen = HashSet::new();
    for (stream, id) in streams.iter().enumerate() {
        let Ok(bytes) = doc
            .get_object(*id)
            .and_then(Object::as_stream)
            .and_then(|s| s.get_plain_content_with_limit(MAX_STREAM_BYTES))
        else {
            continue;
        };
        let mut start = 0;
        let mut lines = bytes.split(|&byte| byte == b'\n');
        while let Some(line) = lines.next() {
            let line_start = start;
            start += line.len() + 1;
            let Some(section_id) = std::str::from_utf8(line)
                .ok()
                .and_then(|l| l.strip_prefix(MARKER_PREFIX))
                .and_then(|l| l.strip_suffix(MARKER_SUFFIX))
                .filter(|id| valid_id(id))
            else {
                continue;
            };
            let mut next = lines.clone();
            let (Some(draw), Some(end)) = (next.next(), next.next()) else {
                continue;
            };
            if end != b"EMC" {
                continue;
            }
            let Some((matrix, name)) = parse_drawing(draw) else {
                continue;
            };
            if !seen.insert(section_id.to_owned()) {
                continue;
            }
            let (rect, rotation) = displayed(frame, matrix);
            found.push(Section {
                id: section_id.to_owned(),
                stream,
                span: line_start..start + draw.len() + end.len() + 2,
                rect,
                name,
                rotation,
            });
        }
    }
    found
}

/// On the page (half a point of tolerance) and at least a point each way.
pub(super) fn check_rect(frame: PageFrame, rect: RectPt) -> CoreResult<()> {
    let RectPt { x, y, w, h } = rect;
    if ![x, y, w, h].into_iter().all(f32::is_finite)
        || w < 1.0
        || h < 1.0
        || x < -0.5
        || y < -0.5
        || x + w > frame.displayed_width() + 0.5
        || y + h > frame.displayed_height() + 0.5
    {
        return Err(refused("the image is outside the page"));
    }
    Ok(())
}

pub(super) fn page_frame(open: &OpenDoc, page: u32) -> CoreResult<PageFrame> {
    let current = open
        .doc
        .pages()
        .get(page as PdfPageIndex)
        .map_err(|error| CoreError::Pdfium(format!("{error:?}")))?;
    PageFrame::of(&current)
}

/// Draws `bytes` (PNG or JPEG) on `page` filling `rect` (displayed points) as one undoable edit.
/// A stale revision is `Stale`; an unreadable, empty, oversized or unsupported image, or a
/// rectangle off the page, is refused with nothing changed.
pub(crate) fn place_image(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
    rect: RectPt,
    bytes: &[u8],
) -> CoreResult<()> {
    check_revision_page(open, page, revision)?;
    let prepared = prepare_image(bytes)?;
    let frame = page_frame(open, page)?;
    check_rect(frame, rect)?;
    let id = new_name().trim_start_matches("pdfeditor:").to_owned();
    commit_drawing(pdfium, open, page, revision, rect, |doc, page_id| {
        let slot = ResourceSlot::plan(doc, page_id, "XObject", NAME_PREFIX)?;
        if doc.max_id > u32::MAX - 3 {
            return Err(refused("Cannot allocate PDF image objects"));
        }
        let mut image = prepared.image;
        if let Some(mask) = prepared.mask {
            let mask = doc.add_object(mask);
            image.dict.set("SMask", mask);
        }
        let image = doc.add_object(image);
        let name = slot.register(doc, image);
        Ok(section_content(
            &id,
            frame.rect_matrix(rect),
            &String::from_utf8_lossy(&name),
        ))
    })
}

/// The images this editor placed on `page`, in content order.
pub(crate) fn list_images(
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
) -> CoreResult<Vec<PageImage>> {
    check_revision_page(open, page, revision)?;
    let frame = page_frame(open, page)?;
    open.source()?;
    let doc = &open
        .source_cache
        .as_ref()
        .expect("source() filled the cache")
        .doc;
    let Some(page_id) = doc.page_iter().nth(page as usize) else {
        return Ok(Vec::new());
    };
    let Ok((streams, _)) = page_streams(doc, page_id) else {
        return Ok(Vec::new());
    };
    Ok(sections(doc, &streams, frame)
        .into_iter()
        .map(|s| PageImage {
            id: s.id,
            page,
            rect: s.rect,
            rotation: s.rotation,
        })
        .collect())
}

/// Rewrites one marked section of `page` as a single undoable edit. `build` gets the document copy
/// being changed, the page object, the section and the page frame, and returns the replacement bytes
/// (empty to remove the section) and the rectangle the image will occupy afterwards.
fn rewrite_section(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
    id: &str,
    build: impl FnOnce(
        &mut Document,
        ObjectId,
        &Section,
        PageFrame,
    ) -> CoreResult<(Vec<u8>, Option<RectPt>)>,
) -> CoreResult<()> {
    check_revision_page(open, page, revision)?;
    open.source()?;
    let frame = page_frame(open, page)?;
    let cache = open
        .source_cache
        .as_ref()
        .expect("source() filled the cache");
    let source = index_page(&cache.doc, page)?;
    let missing = || refused("That image is no longer editable on this page.");
    let section = sections(&cache.doc, &source.streams, frame)
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(missing)?;
    let old = section.rect;
    let mut doc = cache.doc.clone();
    let (bytes, new_rect) = build(&mut doc, source.page_id, &section, frame)?;
    let patch = StreamPatch {
        stream: section.stream,
        span: section.span.clone(),
        bytes,
    };
    apply_patches(&mut doc, &source, &[patch], None)?;
    verify_rewrite(pdfium, open, page, doc, old, new_rect)
}

/// Verifies a patched drawing snapshot and adopts it as one undoable edit.
pub(super) fn verify_rewrite(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    mut doc: Document,
    old: RectPt,
    new_rect: Option<RectPt>,
) -> CoreResult<()> {
    let cache = open
        .source_cache
        .as_ref()
        .expect("source() filled the cache");
    check_integrity(&cache.doc, &doc, page)?;
    let mut saved = Vec::new();
    doc.save_to(&mut saved)
        .map_err(|error| CoreError::Io(error.to_string()))?;
    let candidate = open.reload(pdfium, saved)?;
    if candidate.pages().len() != open.doc.pages().len() {
        return Err(refused("The edited PDF did not retain its pages"));
    }
    {
        let original = open
            .doc
            .pages()
            .get(page as PdfPageIndex)
            .map_err(|error| CoreError::Pdfium(format!("{error:?}")))?;
        let updated = candidate
            .pages()
            .get(page as PdfPageIndex)
            .map_err(|error| CoreError::Pdfium(format!("{error:?}")))?;
        if updated.objects().len() + usize::from(new_rect.is_none()) != original.objects().len() {
            return Err(refused(
                "The edited page did not retain the expected drawing objects",
            ));
        }
        verify_drawing_appearance(&original, &updated, &[old], new_rect.as_slice())?;
    }
    let before = open.source_cache.take().expect("still cached").bytes;
    open.doc = candidate;
    record_edit(open, before);
    Ok(())
}

/// Source metadata for a drawing splice that does not need text or font indexing.
pub(super) fn drawing_source(page_id: ObjectId, streams: Vec<ObjectId>) -> PageSource {
    PageSource {
        page_id,
        streams,
        fonts: Vec::new(),
        shows: Vec::new(),
        balanced: true,
    }
}

/// Moves or resizes the image to `rect` (displayed points), or deletes it when `rect` is `None`.
pub(crate) fn revise_image(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
    id: &str,
    rect: Option<RectPt>,
) -> CoreResult<()> {
    if let Some(rect) = rect {
        check_revision_page(open, page, revision)?;
        check_rect(page_frame(open, page)?, rect)?;
    }
    rewrite_section(pdfium, open, page, revision, id, |_, _, section, frame| {
        Ok(match rect {
            Some(rect) => (
                section_content(&section.id, frame.rect_matrix(rect), &section.name),
                Some(rect),
            ),
            None => (Vec::new(), None),
        })
    })
}

/// The box a replacement picture occupies: the old centre and width, the new picture's aspect,
/// shrunk to fit the page and moved back inside it.
fn replacement_rect(frame: PageFrame, old: RectPt, width: u32, height: u32) -> RectPt {
    let (page_w, page_h) = (frame.displayed_width(), frame.displayed_height());
    let aspect = height as f32 / width as f32;
    let (mut w, mut h) = (old.w, old.w * aspect);
    if h > page_h {
        (w, h) = (page_h / aspect, page_h);
    }
    if w > page_w {
        (w, h) = (page_w, page_w * aspect);
    }
    let (cx, cy) = (old.x + old.w / 2.0, old.y + old.h / 2.0);
    RectPt {
        x: (cx - w / 2.0).clamp(0.0, (page_w - w).max(0.0)),
        y: (cy - h / 2.0).clamp(0.0, (page_h - h).max(0.0)),
        w,
        h,
    }
}

/// Swaps the picture for `bytes` (PNG or JPEG), keeping the old centre and width and taking the new
/// picture's aspect ratio.
pub(crate) fn replace_image(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
    id: &str,
    bytes: &[u8],
) -> CoreResult<()> {
    check_revision_page(open, page, revision)?;
    let prepared = prepare_image(bytes)?;
    rewrite_section(
        pdfium,
        open,
        page,
        revision,
        id,
        |doc, page_id, section, frame| {
            let slot = ResourceSlot::plan(doc, page_id, "XObject", NAME_PREFIX)?;
            if doc.max_id > u32::MAX - 3 {
                return Err(refused("Cannot allocate PDF image objects"));
            }
            let rect = replacement_rect(frame, section.rect, prepared.width, prepared.height);
            let mut image = prepared.image;
            if let Some(mask) = prepared.mask {
                let mask = doc.add_object(mask);
                image.dict.set("SMask", mask);
            }
            let image = doc.add_object(image);
            let name = slot.register(doc, image);
            Ok((
                section_content(
                    &section.id,
                    frame.rect_matrix(rect),
                    &String::from_utf8_lossy(&name),
                ),
                Some(rect),
            ))
        },
    )
}
