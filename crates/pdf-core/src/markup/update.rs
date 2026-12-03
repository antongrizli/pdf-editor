//! Changing an annotation this editor made: move, resize, recolour and edit text. The appearance
//! is rebuilt from the annotation's own data. Shape edits keep any shared appearance intact.

use lopdf::{text_string, Dictionary, Document, Object, ObjectId};
use pdfium_render::prelude::*;

use super::appearance::markup_appearance;
use super::read::colour;
use super::write::{
    check_rect, mapped_from_quad, page_annots, pdf_date_now, refused, union, PAD_PT,
};
use super::{
    freetext, ink, list_annotations, note, shape, AnnotationPatch, MarkupKind, ShapeKind, ShapeSpec,
};
use crate::document::OpenDoc;
use crate::error::{CoreError, CoreResult};
use crate::geometry::PageFrame;
use crate::text::commit::{check_revision_page, commit_annotation_edit};
use crate::RectPt;

/// Longest annotation text, in characters.
pub const MAX_CONTENTS_CHARS: usize = 10_000;
const FONT_SIZE_RANGE: std::ops::RangeInclusive<f32> = 6.0..=72.0;
const WIDTH_RANGE: std::ops::RangeInclusive<f32> = 0.5..=20.0;

/// Applies `patch` to annotation `id` of `page` as one undoable edit. A revision other than the
/// document's is `Stale`; an unknown, foreign (not `editable`) or unsupported annotation, an empty
/// patch or any bad value is refused with nothing changed.
pub(crate) fn update_annotation(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
    id: u32,
    patch: &AnnotationPatch,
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
    validate(patch, frame)?;
    let listed = list_annotations(open, page, revision)?;
    let Some(target) = listed.iter().find(|annotation| annotation.id == id) else {
        return Err(refused("that annotation is not on this page"));
    };
    if !target.editable {
        return Err(refused(
            "that annotation was not made by this editor and cannot be changed",
        ));
    }
    let subtype = target.subtype.clone();
    let old_rect = target.rect;
    let target_contents = target.contents.clone();
    let doc = &open
        .source_cache
        .as_ref()
        .expect("list_annotations filled the cache")
        .doc;
    let page_id = doc
        .page_iter()
        .nth(page as usize)
        .ok_or_else(|| refused("The document snapshot has no matching page"))?;
    let annotation = page_annots(doc, page_id)?
        .iter()
        .filter_map(|entry| entry.as_reference().ok())
        .find(|entry| entry.0 == id)
        .ok_or_else(|| refused("that annotation is not on this page"))?;
    let dict = doc
        .get_dictionary(annotation)
        .map_err(|_| refused("that annotation is unreadable"))?;
    if patch.from_to.is_some() && subtype != "Line" {
        return Err(refused("endpoints apply only to lines and arrows"));
    }
    let is_closed = matches!(subtype.as_str(), "Square" | "Circle");
    if !is_closed && (patch.fill.is_some() || patch.no_fill.is_some()) {
        return Err(refused("fill applies only to rectangles and ellipses"));
    }
    let plan = match subtype.as_str() {
        "Highlight" | "Underline" | "StrikeOut" => plan_markup(doc, dict, &subtype, patch, frame)?,
        "Text" => plan_note(doc, dict, patch, frame, old_rect)?,
        "Line" | "Square" | "Circle" => plan_shape(doc, dict, target, patch, frame)?,
        "Ink" => plan_ink(doc, dict, patch, frame)?,
        "FreeText" => plan_free_text(doc, dict, patch, frame, old_rect, &target_contents)?,
        _ => return Err(refused("this kind of annotation cannot be changed yet")),
    };
    let new_rect = plan
        .new_rect
        .unwrap_or_else(|| patch.rect.unwrap_or(old_rect));
    let bounds = [union(&[old_rect], PAD_PT), union(&[new_rect], PAD_PT)];
    commit_annotation_edit(pdfium, open, page, revision, &bounds, |doc, _| {
        apply(doc, annotation, plan, patch)
    })
}

fn validate(patch: &AnnotationPatch, frame: PageFrame) -> CoreResult<()> {
    if patch.fill.is_some() && patch.no_fill == Some(true) {
        return Err(refused("choose either a fill colour or no fill"));
    }
    if patch.from_to.is_some() && patch.rect.is_some() {
        return Err(refused("choose either endpoints or a rectangle"));
    }
    let empty = AnnotationPatch::default();
    if *patch == empty
        || *patch
            == (AnnotationPatch {
                no_fill: Some(false),
                ..empty
            })
    {
        return Err(refused("nothing to change"));
    }
    if let Some(rect) = patch.rect {
        check_rect(frame, rect)?;
    }
    if patch
        .contents
        .as_ref()
        .is_some_and(|text| text.chars().count() > MAX_CONTENTS_CHARS)
    {
        return Err(refused("the text is longer than 10,000 characters"));
    }
    if patch
        .font_size
        .is_some_and(|size| !FONT_SIZE_RANGE.contains(&size))
    {
        return Err(refused("the font size must be between 6 and 72 points"));
    }
    if patch
        .width
        .is_some_and(|width| !WIDTH_RANGE.contains(&width))
    {
        return Err(refused("the line width must be between 0.5 and 20 points"));
    }
    Ok(())
}

/// Builds the new appearance stream; may add objects (an embedded font) to the document.
type Appearance = Box<dyn FnOnce(&mut Document) -> CoreResult<lopdf::Stream>>;

/// What `apply` writes: the new dictionary entries and the appearance stream.
struct Plan {
    entries: Vec<(&'static str, Object)>,
    appearance: Appearance,
    /// The rectangle the annotation will occupy when it is not just `patch.rect` (a note keeps its size).
    new_rect: Option<RectPt>,
    /// Entries to set on other objects (a note's popup).
    others: Vec<(ObjectId, Vec<(&'static str, Object)>)>,
    /// The new `/Rect` in user space when `entries` does not already carry it.
    bounds_user: Option<[f32; 4]>,
}

fn numbers(doc: &Document, dict: &Dictionary, key: &[u8]) -> Option<Vec<f32>> {
    dict.get_deref(key, doc)
        .ok()?
        .as_array()
        .ok()?
        .iter()
        .map(|n| doc.dereference(n).ok()?.1.as_float().ok())
        .collect()
}

fn real(values: &[f32]) -> Object {
    Object::Array(values.iter().map(|v| Object::Real(*v)).collect())
}

fn plan_shape(
    doc: &Document,
    dict: &Dictionary,
    target: &super::AnnotationInfo,
    patch: &AnnotationPatch,
    frame: PageFrame,
) -> CoreResult<Plan> {
    if patch.font_size.is_some() || patch.contents.is_some() {
        return Err(refused("text settings do not apply to shapes"));
    }
    let arrow = dict
        .get_deref(b"LE", doc)
        .ok()
        .and_then(|value| value.as_array().ok())
        .and_then(|ends| ends.get(1))
        .and_then(|end| end.as_name().ok())
        == Some(b"OpenArrow");
    let kind = match target.subtype.as_str() {
        "Square" => ShapeKind::Rectangle,
        "Circle" => ShapeKind::Ellipse,
        _ if arrow => ShapeKind::Arrow,
        _ => ShapeKind::Line,
    };
    let rect = patch.rect.unwrap_or(target.rect);
    let from_to = match (patch.from_to, target.from_to, patch.rect) {
        (Some(endpoints), _, _) => Some(endpoints),
        (None, Some((start, end)), Some(new)) => {
            let old = target.rect;
            if old.w <= 0.0 || old.h <= 0.0 {
                return Err(refused("the line bounds are unreadable"));
            }
            let map = |(x, y)| {
                (
                    new.x + (x - old.x) * new.w / old.w,
                    new.y + (y - old.y) * new.h / old.h,
                )
            };
            Some((map(start), map(end)))
        }
        (None, endpoints, _) => endpoints,
    };
    let fill = if patch.no_fill == Some(true) {
        None
    } else {
        patch.fill.or(target.fill)
    };
    let spec = ShapeSpec {
        kind,
        rect,
        from_to,
        fill,
        stroke: patch.color.or(target.color).unwrap_or([0; 3]),
        width: patch.width.or(target.line_width).unwrap_or(1.0),
    };
    let drawing = shape::draw(&spec, frame)?;
    Ok(Plan {
        entries: drawing.entries,
        appearance: Box::new(move |_| Ok(drawing.appearance)),
        new_rect: Some(ink::displayed_from_user(frame, drawing.bounds)),
        others: Vec::new(),
        bounds_user: None,
    })
}

fn plan_markup(
    doc: &Document,
    dict: &Dictionary,
    subtype: &str,
    patch: &AnnotationPatch,
    frame: PageFrame,
) -> CoreResult<Plan> {
    if patch.font_size.is_some() || patch.width.is_some() {
        return Err(refused("that setting does not apply to a text mark"));
    }
    let kind = match subtype {
        "Highlight" => MarkupKind::Highlight,
        "Underline" => MarkupKind::Underline,
        _ => MarkupKind::Strikeout,
    };
    let bad = || refused("that annotation's geometry is unreadable");
    let quads = numbers(doc, dict, b"QuadPoints").ok_or_else(bad)?;
    if quads.is_empty() || quads.len() % 8 != 0 || quads.len() > 8 * super::write::MAX_RECTS {
        return Err(bad());
    }
    let old: [f32; 4] = numbers(doc, dict, b"Rect")
        .ok_or_else(bad)?
        .try_into()
        .map_err(|_| bad())?;
    let old = normalised(old);
    let new = patch.rect.map_or(old, |rect| user_bounds(frame, rect));
    let (old_w, old_h) = (old[2] - old[0], old[3] - old[1]);
    if !(old_w > 0.0 && old_h > 0.0) {
        return Err(bad());
    }
    let map = |(x, y): (f32, f32)| {
        (
            new[0] + (x - old[0]) / old_w * (new[2] - new[0]),
            new[1] + (y - old[1]) / old_h * (new[3] - new[1]),
        )
    };
    let moved: Vec<(f32, f32)> = quads
        .as_chunks::<2>()
        .0
        .iter()
        .map(|p| map((p[0], p[1])))
        .collect();
    let items: Vec<_> = moved
        .as_chunks::<4>()
        .0
        .iter()
        .map(|q| mapped_from_quad(*q, kind))
        .collect();
    let color = patch
        .color
        .or_else(|| colour(doc, dict))
        .unwrap_or(super::MARKUP_DEFAULT_COLOR);
    let flat: Vec<f32> = moved.iter().flat_map(|(x, y)| [*x, *y]).collect();
    let mut entries = vec![
        ("Rect", real(&new)),
        ("QuadPoints", real(&flat)),
        ("C", real(&color.map(|c| f32::from(c) / 255.0))),
    ];
    if let Some(contents) = &patch.contents {
        entries.push(("Contents", text_string(contents)));
    }
    Ok(Plan {
        entries,
        appearance: {
            let stream = markup_appearance(kind, color, &items, new);
            Box::new(move |_| Ok(stream))
        },
        new_rect: None,
        others: Vec::new(),
        bounds_user: None,
    })
}

fn plan_note(
    doc: &Document,
    dict: &Dictionary,
    patch: &AnnotationPatch,
    frame: PageFrame,
    old_rect: RectPt,
) -> CoreResult<Plan> {
    if patch.font_size.is_some() || patch.width.is_some() {
        return Err(refused("that setting does not apply to a note"));
    }
    // A note keeps its icon size: only its position changes.
    let icon = patch
        .rect
        .map_or(old_rect, |rect| note::icon_rect(frame, (rect.x, rect.y)));
    let icon = RectPt {
        w: note::NOTE_SIZE,
        h: note::NOTE_SIZE,
        ..icon
    };
    let color = patch
        .color
        .or_else(|| colour(doc, dict))
        .unwrap_or(super::MARKUP_DEFAULT_COLOR);
    let (bounds, matrix) = note::upright_box(frame, icon, note::NOTE_SIZE, note::NOTE_SIZE);
    let mut entries = vec![
        ("Rect", note::reals(&bounds)),
        ("C", note::reals(&color.map(|c| f32::from(c) / 255.0))),
    ];
    if let Some(contents) = &patch.contents {
        entries.push(("Contents", text_string(contents)));
    }
    let mut others = Vec::new();
    if let Some(popup) = dict.get(b"Popup").ok().and_then(|p| p.as_reference().ok()) {
        let rect = note::popup_rect(frame, icon);
        others.push((
            popup,
            vec![("Rect", note::reals(&note::user_rect(frame, rect)))],
        ));
    }
    Ok(Plan {
        entries,
        appearance: {
            let stream = super::appearance::note_appearance(color, note::NOTE_SIZE, matrix);
            Box::new(move |_| Ok(stream))
        },
        new_rect: Some(icon),
        others,
        bounds_user: None,
    })
}

fn plan_ink(
    doc: &Document,
    dict: &Dictionary,
    patch: &AnnotationPatch,
    frame: PageFrame,
) -> CoreResult<Plan> {
    if patch.font_size.is_some() {
        return Err(refused("that setting does not apply to a drawing"));
    }
    let bad = || refused("that annotation's geometry is unreadable");
    let lists = dict
        .get_deref(b"InkList", doc)
        .ok()
        .and_then(|l| l.as_array().ok())
        .ok_or_else(bad)?;
    let mut strokes: Vec<Vec<(f32, f32)>> = Vec::new();
    for list in lists.iter().take(ink::MAX_STROKES + 1) {
        let values = list
            .as_array()
            .ok()
            .and_then(|a| {
                a.iter()
                    .map(|n| n.as_float().ok())
                    .collect::<Option<Vec<f32>>>()
            })
            .filter(|v| v.len() % 2 == 0 && v.iter().all(|n| n.is_finite()))
            .ok_or_else(bad)?;
        strokes.push(
            values
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| (p[0], p[1]))
                .collect(),
        );
    }
    ink::check_counts(&strokes)?;
    let old: [f32; 4] = numbers(doc, dict, b"Rect")
        .ok_or_else(bad)?
        .try_into()
        .map_err(|_| bad())?;
    let old = normalised(old);
    let (old_w, old_h) = (old[2] - old[0], old[3] - old[1]);
    if !(old_w > 0.0 && old_h > 0.0) {
        return Err(bad());
    }
    let old_width = dict
        .get_deref(b"BS", doc)
        .ok()
        .and_then(|b| b.as_dict().ok())
        .and_then(|b| b.get(b"W").ok())
        .and_then(|w| w.as_float().ok())
        .filter(|w| *w > 0.0)
        .unwrap_or(1.0);
    let width = patch
        .width
        .unwrap_or(old_width)
        .clamp(ink::MIN_WIDTH, ink::MAX_WIDTH);
    let color = patch
        .color
        .or_else(|| colour(doc, dict))
        .unwrap_or([220, 0, 0]);
    let target = patch.rect.map_or(old, |rect| user_bounds(frame, rect));
    let map = |(x, y): (f32, f32)| {
        (
            target[0] + (x - old[0]) / old_w * (target[2] - target[0]),
            target[1] + (y - old[1]) / old_h * (target[3] - target[1]),
        )
    };
    let moved: Vec<Vec<(f32, f32)>> = strokes
        .iter()
        .map(|s| s.iter().copied().map(map).collect())
        .collect();
    // A thicker or thinner line alone re-fits the box around the strokes.
    let rect = if patch.width.is_some() && patch.rect.is_none() {
        ink::grow(ink::bounds_of(&moved), width / 2.0 + 1.0)
    } else {
        target
    };
    let mut entries = vec![
        ("Rect", note::reals(&rect)),
        ("InkList", ink::ink_list(&moved)),
        (
            "BS",
            lopdf::dictionary! { "W" => Object::Real(width) }.into(),
        ),
        ("C", note::reals(&color.map(|c| f32::from(c) / 255.0))),
    ];
    if let Some(contents) = &patch.contents {
        entries.push(("Contents", text_string(contents)));
    }
    Ok(Plan {
        entries,
        appearance: {
            let stream = ink::ink_appearance(&moved, color, width, rect);
            Box::new(move |_| Ok(stream))
        },
        new_rect: Some(ink::displayed_from_user(frame, rect)),
        others: Vec::new(),
        bounds_user: None,
    })
}

fn plan_free_text(
    doc: &Document,
    dict: &Dictionary,
    patch: &AnnotationPatch,
    frame: PageFrame,
    old_rect: RectPt,
    old_contents: &str,
) -> CoreResult<Plan> {
    if patch.width.is_some() {
        return Err(refused("that setting does not apply to free text"));
    }
    let da = dict
        .get_deref(b"DA", doc)
        .ok()
        .and_then(|d| d.as_str().ok())
        .unwrap_or(b"");
    let (old_size, old_color) = freetext::parse_default_appearance(da);
    let size = patch
        .font_size
        .or(old_size)
        .filter(|s| *s > 0.0)
        .unwrap_or(12.0);
    freetext::check_size(size)?;
    let color = patch.color.or(old_color).unwrap_or([0, 0, 0]);
    let contents = patch
        .contents
        .clone()
        .unwrap_or_else(|| old_contents.to_owned());
    freetext::check_text(&contents)?;
    let rect = patch.rect.unwrap_or(old_rect);
    // The listed rectangle is the annotation's own (free text is not padded).
    let entries = vec![
        ("Contents", text_string(&contents)),
        (
            "DA",
            Object::string_literal(freetext::default_appearance(color, size)),
        ),
    ];
    let text = contents.clone();
    Ok(Plan {
        entries,
        appearance: Box::new(move |doc| {
            freetext::build_appearance(doc, frame, rect, &text, size, color).map(|(s, _)| s)
        }),
        new_rect: Some(rect),
        others: Vec::new(),
        bounds_user: Some(note::user_rect(frame, rect)),
    })
}

fn normalised([x0, y0, x1, y1]: [f32; 4]) -> [f32; 4] {
    [x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)]
}

/// A displayed rectangle as a normalised `[left, bottom, right, top]` box in user space.
fn user_bounds(frame: PageFrame, rect: RectPt) -> [f32; 4] {
    let a = frame.to_user_point(rect.x, rect.y);
    let b = frame.to_user_point(rect.x + rect.w, rect.y + rect.h);
    normalised([a.0, a.1, b.0, b.1])
}

fn apply(
    doc: &mut Document,
    annotation: ObjectId,
    plan: Plan,
    patch: &AnnotationPatch,
) -> CoreResult<()> {
    let stream = (plan.appearance)(doc)?;
    let target = doc
        .get_dictionary(annotation)
        .map_err(|_| refused("that annotation is unreadable"))?;
    let shape = target
        .get(b"Subtype")
        .ok()
        .and_then(|value| value.as_name().ok())
        .is_some_and(|subtype| matches!(subtype, b"Line" | b"Square" | b"Circle"));
    let prior = target
        .get_deref(b"AP", doc)
        .ok()
        .and_then(|ap| ap.as_dict().ok());
    let existing = prior
        .and_then(|ap| ap.get(b"N").ok())
        .and_then(|n| n.as_reference().ok())
        .filter(|n| doc.get_object(*n).is_ok_and(|o| o.as_stream().is_ok()));
    let mut appearance = if shape {
        prior.cloned().unwrap_or_default()
    } else {
        Dictionary::new()
    };
    let normal = match existing {
        Some(id) if !shape => {
            doc.set_object(id, Object::Stream(stream));
            id
        }
        // Shape annotations can share an imported appearance stream. Leave the shared object intact.
        _ if doc.max_id < u32::MAX => doc.add_object(stream),
        _ => return Err(refused("Cannot allocate PDF annotation objects")),
    };
    appearance.set("N", normal);
    let dict = doc
        .get_dictionary_mut(annotation)
        .map_err(|_| refused("that annotation is unreadable"))?;
    if patch.no_fill == Some(true) {
        dict.remove(b"IC");
    }
    for (key, value) in plan.entries {
        dict.set(key, value);
    }
    let others = plan.others;
    if let Some(bounds) = plan.bounds_user {
        dict.set("Rect", note::reals(&bounds));
    }
    dict.set("M", Object::string_literal(pdf_date_now()));
    dict.set("AP", appearance);
    for (id, entries) in others {
        if let Ok(other) = doc.get_dictionary_mut(id) {
            for (key, value) in entries {
                other.set(key, value);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalising_orders_the_corners() {
        assert_eq!(normalised([5.0, 9.0, 1.0, 2.0]), [1.0, 2.0, 5.0, 9.0]);
    }

    #[test]
    fn the_patch_rejects_unknown_fields() {
        assert!(serde_json::from_str::<AnnotationPatch>(r#"{"color":[1,2,3],"bogus":1}"#).is_err());
        assert!(serde_json::from_str::<AnnotationPatch>(r#"{"fontSize":12}"#).is_ok());
    }
}
