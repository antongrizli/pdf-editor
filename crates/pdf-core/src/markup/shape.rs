//! Standard shape annotations and their explicit normal appearances.

use lopdf::{dictionary, Document, Object, Stream};
use pdfium_render::prelude::*;
use std::fmt::Write;

use super::ink::{check_width, displayed_from_user, grow};
use super::note::{reals, user_rect};
use super::write::{append_annotation, check_rect, new_name, pdf_date_now, refused, union};
use super::{ShapeKind, ShapeSpec};
use crate::document::OpenDoc;
use crate::error::{CoreError, CoreResult};
use crate::geometry::PageFrame;
use crate::text::commit::{check_revision_page, commit_annotation_edit};

pub(super) struct Drawing {
    pub bounds: [f32; 4],
    pub entries: Vec<(&'static str, Object)>,
    pub appearance: Stream,
}

impl ShapeKind {
    fn subtype(self) -> &'static str {
        match self {
            Self::Line | Self::Arrow => "Line",
            Self::Rectangle => "Square",
            Self::Ellipse => "Circle",
        }
    }
}

fn rgb(values: [u8; 3]) -> [f32; 3] {
    values.map(|value| f32::from(value) / 255.0)
}

pub(super) fn draw(spec: &ShapeSpec, frame: PageFrame) -> CoreResult<Drawing> {
    check_width(spec.width)?;
    let width = spec.width;
    let [r, g, b] = rgb(spec.stroke);
    let mut content = format!("{r:.6} {g:.6} {b:.6} RG {width:.6} w 1 J 1 j\n");
    let mut entries = vec![
        ("C", reals(&[r, g, b])),
        (
            "BS",
            dictionary! { "W" => Object::Real(width), "S" => "S" }.into(),
        ),
    ];
    let bounds = if matches!(spec.kind, ShapeKind::Line | ShapeKind::Arrow) {
        let Some((start, end)) = spec.from_to else {
            return Err(refused("a line needs two endpoints"));
        };
        if spec.fill.is_some() {
            return Err(refused("lines and arrows have no fill"));
        }
        for (x, y) in [start, end] {
            if !(0.0..=frame.displayed_width() + 0.01).contains(&x)
                || !(0.0..=frame.displayed_height() + 0.01).contains(&y)
            {
                return Err(refused("a line endpoint is outside the page"));
            }
        }
        let (ax, ay) = frame.to_user_point(start.0, start.1);
        let (bx, by) = frame.to_user_point(end.0, end.1);
        let length = (bx - ax).hypot(by - ay);
        if !length.is_finite() || length < 0.01 {
            return Err(refused("a line needs distinct endpoints"));
        }
        entries.push(("L", reals(&[ax, ay, bx, by])));
        let arrow = spec.kind == ShapeKind::Arrow;
        entries.push((
            "LE",
            Object::Array(vec![
                "None".into(),
                if arrow { "OpenArrow" } else { "None" }.into(),
            ]),
        ));
        let mut points = vec![(ax, ay), (bx, by)];
        if arrow {
            let ux = (bx - ax) / length;
            let uy = (by - ay) / length;
            let head = (width * 3.0).max(7.0).min(length * 0.75);
            let base = (bx - ux * head, by - uy * head);
            let half = head * 0.45;
            points.extend([
                (base.0 - uy * half, base.1 + ux * half),
                (base.0 + uy * half, base.1 - ux * half),
            ]);
        }
        let bounds = grow(
            super::ink::bounds_of(std::slice::from_ref(&points)),
            width / 2.0 + 0.5,
        );
        let local = |(x, y): (f32, f32)| (x - bounds[0], y - bounds[1]);
        let ((ax, ay), (bx, by)) = (local(points[0]), local(points[1]));
        writeln!(content, "{ax:.6} {ay:.6} m {bx:.6} {by:.6} l S").unwrap();
        if arrow {
            let ((cx, cy), (dx, dy)) = (local(points[2]), local(points[3]));
            writeln!(
                content,
                "{cx:.6} {cy:.6} m {bx:.6} {by:.6} l {dx:.6} {dy:.6} l S"
            )
            .unwrap();
        }
        bounds
    } else {
        if spec.from_to.is_some() {
            return Err(refused("a closed shape uses a rectangle"));
        }
        check_rect(frame, spec.rect)?;
        let bounds = user_rect(frame, spec.rect);
        let (w, h) = (bounds[2] - bounds[0], bounds[3] - bounds[1]);
        // Keep the path nondegenerate. The appearance BBox clips very wide strokes.
        let inset = (width / 2.0).min(w.min(h) / 4.0);
        entries.push(("RD", reals(&[inset; 4])));
        let paint = if let Some(fill) = spec.fill {
            let [r, g, b] = rgb(fill);
            entries.push(("IC", reals(&[r, g, b])));
            writeln!(content, "{r:.6} {g:.6} {b:.6} rg").unwrap();
            "B"
        } else {
            "S"
        };
        let (inner_w, inner_h) = (w - 2.0 * inset, h - 2.0 * inset);
        if spec.kind == ShapeKind::Rectangle {
            writeln!(
                content,
                "{inset:.6} {inset:.6} {inner_w:.6} {inner_h:.6} re {paint}"
            )
            .unwrap();
        } else {
            ellipse(&mut content, w, h, inset, paint);
        }
        bounds
    };
    entries.push(("Rect", reals(&bounds)));
    let appearance = Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form", "Resources" => dictionary! {},
            "BBox" => reals(&[0.0, 0.0, bounds[2] - bounds[0], bounds[3] - bounds[1]]),
        },
        content.into_bytes(),
    );
    Ok(Drawing {
        bounds,
        entries,
        appearance,
    })
}

fn ellipse(content: &mut String, w: f32, h: f32, inset: f32, paint: &str) {
    let (x, y) = (w / 2.0, h / 2.0);
    let (right, top) = (w - inset, h - inset);
    let (dx, dy) = ((x - inset) * 0.552_284_8, (y - inset) * 0.552_284_8);
    writeln!(content, "{right:.6} {y:.6} m").unwrap();
    for [(a, b), (c, d), (e, f)] in [
        [(right, y + dy), (x + dx, top), (x, top)],
        [(x - dx, top), (inset, y + dy), (inset, y)],
        [(inset, y - dy), (x - dx, inset), (x, inset)],
        [(x + dx, inset), (right, y - dy), (right, y)],
    ] {
        writeln!(content, "{a:.6} {b:.6} {c:.6} {d:.6} {e:.6} {f:.6} c").unwrap();
    }
    writeln!(content, "h {paint}").unwrap();
}

pub(crate) fn add_shape(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
    spec: &ShapeSpec,
) -> CoreResult<()> {
    check_revision_page(open, page, revision)?;
    let frame = {
        let current = open
            .doc
            .pages()
            .get(page as PdfPageIndex)
            .map_err(|error| CoreError::Pdfium(format!("{error:?}")))?;
        PageFrame::of(&current)?
    };
    let drawing = draw(spec, frame)?;
    let bounds = displayed_from_user(frame, drawing.bounds);
    commit_annotation_edit(
        pdfium,
        open,
        page,
        revision,
        &[union(&[bounds], 1.0)],
        |doc: &mut Document, page_id| {
            if doc.max_id > u32::MAX - 4 {
                return Err(refused("Cannot allocate PDF annotation objects"));
            }
            let appearance = doc.add_object(drawing.appearance);
            let mut dict = dictionary! {
                "Type" => "Annot", "Subtype" => spec.kind.subtype(), "F" => 4,
                "M" => Object::string_literal(pdf_date_now()),
                "NM" => Object::string_literal(new_name()), "AP" => dictionary! { "N" => appearance },
            };
            for (key, value) in drawing.entries {
                dict.set(key, value);
            }
            let id = doc.add_object(dict);
            append_annotation(doc, page_id, id)
        },
    )
}
