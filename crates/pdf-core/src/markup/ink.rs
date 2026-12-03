//! Freehand ink: strokes (polylines) in one `Ink` annotation, drawn with round caps and joins.

use lopdf::{dictionary, Document, Object, Stream};
use pdfium_render::prelude::*;

use super::note::reals;
use super::write::{append_annotation, new_name, pdf_date_now, refused, union};
use super::InkSpec;
use crate::document::OpenDoc;
use crate::error::{CoreError, CoreResult};
use crate::geometry::PageFrame;
use crate::text::commit::{check_revision_page, commit_annotation_edit};
use crate::RectPt;

pub const MAX_STROKES: usize = 64;
pub const MAX_POINTS_PER_STROKE: usize = 5_000;
pub const MAX_POINTS_TOTAL: usize = 50_000;
pub const MIN_WIDTH: f32 = 0.5;
pub const MAX_WIDTH: f32 = 20.0;
/// Points closer than this to the previous kept point are dropped.
const MIN_STEP_PT: f32 = 0.3;

pub(super) fn check_width(width: f32) -> CoreResult<()> {
    if width.is_finite() && (MIN_WIDTH..=MAX_WIDTH).contains(&width) {
        Ok(())
    } else {
        Err(refused("the line width must be between 0.5 and 20 points"))
    }
}

pub(super) fn check_counts(strokes: &[Vec<(f32, f32)>]) -> CoreResult<()> {
    if strokes.len() > MAX_STROKES
        || strokes.iter().any(|s| s.len() > MAX_POINTS_PER_STROKE)
        || strokes.iter().map(Vec::len).sum::<usize>() > MAX_POINTS_TOTAL
    {
        return Err(refused("the drawing has too many strokes or points"));
    }
    Ok(())
}

/// Validates the strokes (counts, finite points on the page), drops points closer than 0.3 pt to the
/// previous one and strokes left empty, and returns them in displayed points.
fn clean(strokes: &[Vec<(f32, f32)>], frame: PageFrame) -> CoreResult<Vec<Vec<(f32, f32)>>> {
    check_counts(strokes)?;
    let (w, h) = (
        frame.displayed_width() + 0.5,
        frame.displayed_height() + 0.5,
    );
    let mut out = Vec::new();
    for stroke in strokes {
        let mut kept: Vec<(f32, f32)> = Vec::new();
        for &(x, y) in stroke {
            if !(x.is_finite()
                && y.is_finite()
                && (-0.5..=w).contains(&x)
                && (-0.5..=h).contains(&y))
            {
                return Err(refused("a point of the drawing is outside the page"));
            }
            if kept
                .last()
                .is_none_or(|&(px, py)| (x - px).hypot(y - py) >= MIN_STEP_PT)
            {
                kept.push((x, y));
            }
        }
        if !kept.is_empty() {
            out.push(kept);
        }
    }
    if out.is_empty() {
        return Err(refused("draw something first"));
    }
    Ok(out)
}

pub(super) fn bounds_of(strokes: &[Vec<(f32, f32)>]) -> [f32; 4] {
    let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
    for &(x, y) in strokes.iter().flatten() {
        b = [b[0].min(x), b[1].min(y), b[2].max(x), b[3].max(y)];
    }
    b
}

pub(super) fn grow(b: [f32; 4], by: f32) -> [f32; 4] {
    [b[0] - by, b[1] - by, b[2] + by, b[3] + by]
}

/// A normalised user-space box as displayed points.
pub(super) fn displayed_from_user(frame: PageFrame, b: [f32; 4]) -> RectPt {
    let (ax, ay) = frame.to_displayed_point(b[0], b[1]);
    let (bx, by) = frame.to_displayed_point(b[2], b[3]);
    RectPt {
        x: ax.min(bx),
        y: ay.min(by),
        w: (ax - bx).abs(),
        h: (ay - by).abs(),
    }
}

pub(super) fn ink_list(strokes: &[Vec<(f32, f32)>]) -> Object {
    Object::Array(
        strokes
            .iter()
            .map(|s| reals(&s.iter().flat_map(|(x, y)| [*x, *y]).collect::<Vec<_>>()))
            .collect(),
    )
}

pub(super) fn ink_appearance(
    strokes: &[Vec<(f32, f32)>],
    color: [u8; 3],
    width: f32,
    bbox: [f32; 4],
) -> Stream {
    let [r, g, b] = color.map(|c| f32::from(c) / 255.0);
    let mut content = format!("{r:.4} {g:.4} {b:.4} RG {width:.3} w 1 J 1 j\n");
    for stroke in strokes {
        let mut points = stroke.iter();
        if let Some((x, y)) = points.next() {
            content.push_str(&format!("{x:.3} {y:.3} m "));
            // A one-point stroke becomes a zero-length segment: a dot with the round cap.
            if stroke.len() == 1 {
                content.push_str(&format!("{x:.3} {y:.3} l "));
            }
            for (x, y) in points {
                content.push_str(&format!("{x:.3} {y:.3} l "));
            }
            content.push_str("S\n");
        }
    }
    Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form", "Resources" => dictionary! {},
            "BBox" => bbox.iter().map(|v| Object::Real(*v)).collect::<Vec<_>>(),
        },
        content.into_bytes(),
    )
}

/// Adds the drawing as one undoable edit. More than 64 strokes, 5 000 points in a stroke or 50 000 in
/// total, a point off the page or not finite, a width outside 0.5-20 pt, or nothing left to draw
/// is refused with nothing changed.
pub(crate) fn add_ink(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
    spec: &InkSpec,
) -> CoreResult<()> {
    check_revision_page(open, page, revision)?;
    check_width(spec.width)?;
    let frame = {
        let current = open
            .doc
            .pages()
            .get(page as PdfPageIndex)
            .map_err(|error| CoreError::Pdfium(format!("{error:?}")))?;
        PageFrame::of(&current)?
    };
    let displayed = clean(&spec.strokes, frame)?;
    let user: Vec<Vec<(f32, f32)>> = displayed
        .iter()
        .map(|s| s.iter().map(|&(x, y)| frame.to_user_point(x, y)).collect())
        .collect();
    let pad = spec.width / 2.0 + 1.0;
    let rect = grow(bounds_of(&user), pad);
    let visible = displayed_from_user(frame, rect);
    commit_annotation_edit(
        pdfium,
        open,
        page,
        revision,
        &[union(&[visible], 1.0)],
        |doc: &mut Document, page_id| {
            if doc.max_id > u32::MAX - 4 {
                return Err(refused("Cannot allocate PDF annotation objects"));
            }
            let appearance = doc.add_object(ink_appearance(&user, spec.color, spec.width, rect));
            let [r, g, b] = spec.color.map(|c| f32::from(c) / 255.0);
            let annotation = doc.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "Ink", "F" => 4, "CA" => 1,
                "Rect" => reals(&rect), "InkList" => ink_list(&user),
                "BS" => dictionary! { "W" => Object::Real(spec.width) },
                "C" => reals(&[r, g, b]),
                "M" => Object::string_literal(pdf_date_now()),
                "NM" => Object::string_literal(new_name()),
                "AP" => dictionary! { "N" => appearance },
            });
            append_annotation(doc, page_id, annotation)
        },
    )
}
