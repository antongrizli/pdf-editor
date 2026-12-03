//! Listing the annotations of a page, read from the document snapshot with `lopdf`.

use lopdf::{Dictionary, Document, Object};
use pdfium_render::prelude::*;

use super::model::ShapeEndpoints;
use super::write::NAME_PREFIX;
use super::AnnotationInfo;
use crate::document::OpenDoc;
use crate::error::{CoreError, CoreResult};
use crate::geometry::PageFrame;
use crate::text::commit::check_revision_page;
use crate::RectPt;

/// Most annotations returned for one page.
pub const MAX_LISTED: usize = 2_000;
/// Rectangles with a coordinate beyond this (points) are not real annotations.
const MAX_COORDINATE: f32 = 1.0e7;

/// The annotations of `page` that can be shown and deleted (everything except links, form widgets
/// and popups), in `/Annots` order. Entries that are not indirect dictionaries, or whose
/// rectangle is unusable, are skipped; at most [`MAX_LISTED`] are returned.
pub(crate) fn list_annotations(
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
) -> CoreResult<Vec<AnnotationInfo>> {
    check_revision_page(open, page, revision)?;
    let frame = {
        let current = open
            .doc
            .pages()
            .get(page as PdfPageIndex)
            .map_err(|error| CoreError::Pdfium(format!("{error:?}")))?;
        PageFrame::of(&current)?
    };
    open.source()?;
    let doc = &open
        .source_cache
        .as_ref()
        .expect("source() filled the cache")
        .doc;
    let Some(page_id) = doc.page_iter().nth(page as usize) else {
        return Ok(Vec::new());
    };
    let Some(entries) = doc
        .get_dictionary(page_id)
        .ok()
        .and_then(|dict| dict.get_deref(b"Annots", doc).ok())
        .and_then(|object| object.as_array().ok())
    else {
        return Ok(Vec::new());
    };
    let mut seen = std::collections::HashSet::new();
    let mut list = Vec::new();
    for entry in entries.iter().take(MAX_LISTED * 4) {
        let Object::Reference(id) = entry else {
            continue;
        };
        let Ok(dict) = doc.get_dictionary(*id) else {
            continue;
        };
        if !seen.insert(id.0) {
            continue;
        }
        let Some(subtype) = dict
            .get(b"Subtype")
            .ok()
            .and_then(|object| object.as_name().ok())
            .map(|name| String::from_utf8_lossy(name).into_owned())
        else {
            continue;
        };
        if matches!(subtype.as_str(), "Link" | "Widget" | "Popup") {
            continue;
        }
        let Some(rect) = displayed_rect(doc, dict, frame) else {
            continue;
        };
        let editable = is_editable(doc, dict, &subtype);
        let (font_size, line_width) = sizes(doc, dict, &subtype);
        list.push(AnnotationInfo {
            id: id.0,
            fill: matches!(subtype.as_str(), "Square" | "Circle")
                .then(|| read_colour(doc, dict, b"IC"))
                .flatten(),
            from_to: (subtype == "Line")
                .then(|| displayed_endpoints(doc, dict, frame))
                .flatten(),
            subtype,
            rect,
            color: colour(doc, dict),
            contents: text(doc, dict, b"Contents"),
            editable,
            font_size,
            line_width,
        });
        if list.len() == MAX_LISTED {
            break;
        }
    }
    Ok(list)
}

/// Free text: its font size from `/DA`; ink: its line width from `/BS`.
fn sizes(doc: &Document, dict: &Dictionary, subtype: &str) -> (Option<f32>, Option<f32>) {
    match subtype {
        "FreeText" => {
            let da = dict
                .get_deref(b"DA", doc)
                .ok()
                .and_then(|d| d.as_str().ok());
            (
                da.and_then(|da| super::freetext::parse_default_appearance(da).0)
                    .filter(|size| *size > 0.0),
                None,
            )
        }
        "Ink" | "Line" | "Square" | "Circle" => (
            None,
            dict.get_deref(b"BS", doc)
                .ok()
                .and_then(|b| b.as_dict().ok())
                .and_then(|b| b.get(b"W").ok())
                .and_then(|w| w.as_float().ok())
                .filter(|w| *w > 0.0),
        ),
        _ => (None, None),
    }
}

/// Whether this editor made the annotation (see [`NAME_PREFIX`]) and can regenerate its type.
fn is_editable(doc: &Document, dict: &Dictionary, subtype: &str) -> bool {
    matches!(
        subtype,
        "Highlight"
            | "Underline"
            | "StrikeOut"
            | "Text"
            | "FreeText"
            | "Ink"
            | "Line"
            | "Square"
            | "Circle"
    ) && dict
        .get_deref(b"NM", doc)
        .ok()
        .and_then(|name| name.as_str().ok())
        .is_some_and(|name| name.starts_with(NAME_PREFIX.as_bytes()))
}

/// `/Rect` (any corner order) in displayed points; `None` when it is not four sane numbers.
pub(crate) fn displayed_rect(
    doc: &Document,
    dict: &Dictionary,
    frame: PageFrame,
) -> Option<RectPt> {
    let numbers: Vec<f32> = dict
        .get_deref(b"Rect", doc)
        .ok()?
        .as_array()
        .ok()?
        .iter()
        .map(|n| doc.dereference(n).ok()?.1.as_float().ok())
        .collect::<Option<_>>()?;
    let [x1, y1, x2, y2]: [f32; 4] = numbers.try_into().ok()?;
    if ![x1, y1, x2, y2]
        .iter()
        .all(|v| v.is_finite() && v.abs() <= MAX_COORDINATE)
    {
        return None;
    }
    let (ax, ay) = frame.to_displayed_point(x1, y1);
    let (bx, by) = frame.to_displayed_point(x2, y2);
    Some(RectPt {
        x: ax.min(bx),
        y: ay.min(by),
        w: (ax - bx).abs(),
        h: (ay - by).abs(),
    })
}

fn displayed_endpoints(
    doc: &Document,
    dict: &Dictionary,
    frame: PageFrame,
) -> Option<ShapeEndpoints> {
    let [ax, ay, bx, by] = dict.get_deref(b"L", doc).ok()?.as_array().ok()?.as_slice() else {
        return None;
    };
    let point = |x: &Object, y: &Object| {
        let x = doc.dereference(x).ok()?.1.as_float().ok()?;
        let y = doc.dereference(y).ok()?.1.as_float().ok()?;
        (x.abs() <= MAX_COORDINATE && y.abs() <= MAX_COORDINATE)
            .then(|| frame.to_displayed_point(x, y))
    };
    Some((point(ax, ay)?, point(bx, by)?))
}

/// `/C` as RGB: gray, RGB and CMYK are converted; anything else is `None`.
pub(super) fn colour(doc: &Document, dict: &Dictionary) -> Option<[u8; 3]> {
    // A free-text box keeps its text colour in `/DA`; `/C` would be its box colour.
    if dict.get(b"Subtype").ok().and_then(|s| s.as_name().ok()) == Some(b"FreeText") {
        let da = dict.get_deref(b"DA", doc).ok()?.as_str().ok()?;
        return super::freetext::parse_default_appearance(da).1;
    }
    read_colour(doc, dict, b"C")
}

pub(super) fn read_colour(doc: &Document, dict: &Dictionary, key: &[u8]) -> Option<[u8; 3]> {
    let values: Vec<f32> = dict
        .get_deref(key, doc)
        .ok()?
        .as_array()
        .ok()?
        .iter()
        .map(|n| doc.dereference(n).ok()?.1.as_float().ok())
        .collect::<Option<_>>()?;
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    match values.as_slice() {
        [g] => Some([byte(*g); 3]),
        [r, g, b] => Some([byte(*r), byte(*g), byte(*b)]),
        [c, m, y, k] => Some([
            byte((1.0 - c) * (1.0 - k)),
            byte((1.0 - m) * (1.0 - k)),
            byte((1.0 - y) * (1.0 - k)),
        ]),
        _ => None,
    }
}

/// A PDF text string (bytes): UTF-16BE with a byte-order mark, or PDFDocEncoding read as Latin-1.
pub(crate) fn decode_text(bytes: &[u8]) -> String {
    match bytes {
        [0xFE, 0xFF, rest @ ..] => char::decode_utf16(
            rest.as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_be_bytes(*pair)),
        )
        .map(|unit| unit.unwrap_or('\u{FFFD}'))
        .collect(),
        _ => bytes.iter().map(|&b| char::from(b)).collect(),
    }
}

/// A PDF text string: UTF-16BE with a byte-order mark, or PDFDocEncoding (Latin-1 for our needs).
pub(super) fn text(doc: &Document, dict: &Dictionary, key: &[u8]) -> String {
    let Some(bytes) = dict
        .get_deref(key, doc)
        .ok()
        .and_then(|object| object.as_str().ok())
    else {
        return String::new();
    };
    match bytes {
        [0xFE, 0xFF, rest @ ..] => char::decode_utf16(
            rest.as_chunks::<2>()
                .0
                .iter()
                .map(|pair| u16::from_be_bytes(*pair)),
        )
        .map(|unit| unit.unwrap_or('\u{FFFD}'))
        .collect(),
        _ => bytes.iter().map(|&b| char::from(b)).collect(),
    }
}
