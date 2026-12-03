//! Writing markup annotations as `lopdf` dictionaries with their own appearance streams, as one
//! undoable edit.

use lopdf::{dictionary, Document, Object, ObjectId, StringFormat};
use pdfium_render::prelude::*;

use super::appearance::{markup_appearance, Mapped};
use super::{list_annotations, MarkupKind, MarkupSpec};
use crate::document::OpenDoc;
use crate::error::{CoreError, CoreResult};
use crate::geometry::PageFrame;
use crate::text::commit::{check_revision_page, commit_annotation_edit};
use crate::RectPt;

/// Annotations made by this editor are named `pdfeditor:<token>`; only those are regenerated.
pub(crate) const NAME_PREFIX: &str = "pdfeditor:";

/// A fresh annotation name: the prefix plus 16 hex characters from the clock and a counter.
pub(crate) fn new_name() -> String {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64);
    let count = COUNTER.fetch_add(1, Ordering::Relaxed);
    format!(
        "{NAME_PREFIX}{:016x}",
        nanos.rotate_left(17) ^ count.wrapping_mul(0x9e37_79b9_7f4a_7c15)
    )
}

/// Most rectangles one annotation may carry (one per selected line).
pub const MAX_RECTS: usize = 500;
/// Most entries an existing `/Annots` array may have before we refuse to extend it.
const MAX_EXISTING_ANNOTS: usize = 10_000;
/// Padding around the annotation's `/Rect` so strokes are not clipped by the appearance box.
pub(super) const PAD_PT: f32 = 1.0;

pub(crate) fn refused(message: &str) -> CoreError {
    CoreError::InvalidRequest(message.into())
}

/// Adds the annotation to `page` as one undoable edit. A revision other than the document's is
/// `Stale`; an empty or oversized list, or a rectangle that is not finite, smaller than half a
/// point or off the page, is refused with nothing changed.
pub(crate) fn add_markup(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
    spec: &MarkupSpec,
) -> CoreResult<()> {
    check_revision_page(open, page, revision)?;
    let frame = {
        let original = open
            .doc
            .pages()
            .get(page as PdfPageIndex)
            .map_err(|error| CoreError::Pdfium(format!("{error:?}")))?;
        PageFrame::of(&original)?
    };
    if spec.rects.is_empty() || spec.rects.len() > MAX_RECTS {
        return Err(refused("select between 1 and 500 lines of text to mark"));
    }
    for rect in &spec.rects {
        check_rect(frame, *rect)?;
    }
    let items: Vec<Mapped> = spec
        .rects
        .iter()
        .map(|r| map_rect(frame, *r, spec.kind))
        .collect();
    let area = union(&spec.rects, PAD_PT);
    let (a, b) = (
        frame.to_user_point(area.x, area.y),
        frame.to_user_point(area.x + area.w, area.y + area.h),
    );
    let bbox = [a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1)];
    let [r, g, bl] = spec.color.map(|c| f32::from(c) / 255.0);
    let quad_points: Vec<Object> = items
        .iter()
        .flat_map(|item| item.quad.iter().flat_map(|(x, y)| [*x, *y]))
        .map(Object::Real)
        .collect();

    // Only the marked lines (plus padding) may change on screen, not the box around them all.
    let bounds: Vec<RectPt> = spec
        .rects
        .iter()
        .map(|rect| union(&[*rect], PAD_PT))
        .collect();
    commit_annotation_edit(pdfium, open, page, revision, &bounds, |doc, page_id| {
        if doc.max_id > u32::MAX - 3 {
            return Err(refused("Cannot allocate PDF annotation objects"));
        }
        let appearance = doc.add_object(markup_appearance(spec.kind, spec.color, &items, bbox));
        let subtype = match spec.kind {
            MarkupKind::Highlight => "Highlight",
            MarkupKind::Underline => "Underline",
            MarkupKind::Strikeout => "StrikeOut",
        };
        let annotation = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => subtype, "F" => 4,
            "Rect" => bbox.iter().map(|v| Object::Real(*v)).collect::<Vec<_>>(),
            "QuadPoints" => quad_points,
            "C" => vec![Object::Real(r), Object::Real(g), Object::Real(bl)],
            "CA" => 1, "Contents" => Object::String(Vec::new(), StringFormat::Literal),
            "M" => Object::string_literal(pdf_date_now()),
            "NM" => Object::string_literal(new_name()),
            "AP" => dictionary! { "N" => appearance },
        });
        append_annotation(doc, page_id, annotation)
    })
}

/// Deletes annotation `id` (its PDF object number) from `page`, together with its popup and every
/// annotation that replies to it (`/IRT`), as one undoable edit. An id that is not a deletable
/// annotation of this page (another page's, a link, widget or popup, or no object at all) is
/// refused with nothing changed.
pub(crate) fn delete_annotation(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
    id: u32,
) -> CoreResult<()> {
    let listed = list_annotations(open, page, revision)?;
    let Some(target) = listed.iter().find(|annotation| annotation.id == id) else {
        return Err(refused(
            "that annotation is not on this page or cannot be deleted",
        ));
    };
    let victims = {
        let doc = &open
            .source_cache
            .as_ref()
            .expect("list_annotations filled the cache")
            .doc;
        let page_id = doc
            .page_iter()
            .nth(page as usize)
            .ok_or_else(|| refused("The document snapshot has no matching page"))?;
        plan_deletion(doc, page_id, id)?
    };
    let bounds: Vec<RectPt> = listed
        .iter()
        .filter(|annotation| victims.iter().any(|victim| victim.0 == annotation.id))
        .map(|annotation| union(&[annotation.rect], PAD_PT))
        .chain([union(&[target.rect], PAD_PT)])
        .collect();
    commit_annotation_edit(pdfium, open, page, revision, &bounds, |doc, page_id| {
        let kept: Vec<Object> = page_annots(doc, page_id)?
            .into_iter()
            .filter(|entry| !matches!(entry, Object::Reference(r) if victims.contains(r)))
            .collect();
        doc.get_dictionary_mut(page_id)
            .map_err(|_| refused("The page is missing"))?
            .set("Annots", kept);
        // An annotation object that another page still lists (a shared `/Annots` array) stays.
        let used_elsewhere: std::collections::HashSet<ObjectId> = doc
            .page_iter()
            .filter(|other| *other != page_id)
            .filter_map(|other| page_annots(doc, other).ok())
            .flatten()
            .filter_map(|entry| entry.as_reference().ok())
            .collect();
        for victim in &victims {
            if !used_elsewhere.contains(victim) {
                doc.objects.remove(victim);
            }
        }
        Ok(())
    })
}

/// The annotation, its popup and every annotation replying to either (to any depth), as object ids.
fn plan_deletion(doc: &Document, page_id: ObjectId, id: u32) -> CoreResult<Vec<ObjectId>> {
    let entries: Vec<ObjectId> = page_annots(doc, page_id)?
        .into_iter()
        .filter_map(|entry| entry.as_reference().ok())
        .collect();
    let target = *entries
        .iter()
        .find(|entry| entry.0 == id)
        .ok_or_else(|| refused("that annotation is not on this page"))?;
    let subtype = |object: ObjectId| {
        doc.get_dictionary(object)
            .ok()
            .and_then(|dict| dict.get(b"Subtype").ok())
            .and_then(|name| name.as_name().ok())
            .map(<[u8]>::to_vec)
    };
    if matches!(
        subtype(target).as_deref(),
        None | Some(b"Link" | b"Widget" | b"Popup")
    ) {
        return Err(refused("that annotation cannot be deleted"));
    }
    let mut victims = vec![target];
    let mut index = 0;
    while index < victims.len() && victims.len() < MAX_EXISTING_ANNOTS {
        let current = victims[index];
        index += 1;
        if let Some(Object::Reference(popup)) = doc
            .get_dictionary(current)
            .ok()
            .and_then(|dict| dict.get(b"Popup").ok())
        {
            if !victims.contains(popup) {
                victims.push(*popup);
            }
        }
        for entry in &entries {
            let replies_to_current = doc
                .get_dictionary(*entry)
                .ok()
                .and_then(|dict| dict.get(b"IRT").ok())
                .and_then(|irt| irt.as_reference().ok())
                == Some(current);
            if replies_to_current && !victims.contains(entry) {
                victims.push(*entry);
            }
        }
    }
    Ok(victims)
}

/// The page's `/Annots` entries (an indirect array is resolved), refused when malformed or huge.
pub(crate) fn page_annots(doc: &Document, page_id: ObjectId) -> CoreResult<Vec<Object>> {
    let page = doc
        .get_dictionary(page_id)
        .map_err(|_| refused("The page is missing"))?;
    let annots = match page.get(b"Annots") {
        Err(_) | Ok(Object::Null) => Vec::new(),
        Ok(Object::Array(list)) => list.clone(),
        Ok(Object::Reference(id)) => doc
            .get_object(*id)
            .and_then(Object::as_array)
            .map_err(|_| refused("The page has an unsupported /Annots entry"))?
            .clone(),
        Ok(_) => return Err(refused("The page has an unsupported /Annots entry")),
    };
    if annots.len() > MAX_EXISTING_ANNOTS {
        return Err(refused("The page has too many annotations to edit"));
    }
    Ok(annots)
}

pub(super) fn check_rect(frame: PageFrame, rect: RectPt) -> CoreResult<()> {
    let RectPt { x, y, w, h } = rect;
    if ![x, y, w, h].into_iter().all(f32::is_finite)
        || w < 0.5
        || h < 0.5
        || x < -0.5
        || y < -0.5
        || x + w > frame.displayed_width() + 0.5
        || y + h > frame.displayed_height() + 0.5
    {
        return Err(refused("the marked text is outside the page"));
    }
    Ok(())
}

pub(crate) fn union(rects: &[RectPt], pad: f32) -> RectPt {
    let x = rects.iter().map(|r| r.x).fold(f32::MAX, f32::min) - pad;
    let y = rects.iter().map(|r| r.y).fold(f32::MAX, f32::min) - pad;
    let right = rects.iter().map(|r| r.x + r.w).fold(f32::MIN, f32::max) + pad;
    let bottom = rects.iter().map(|r| r.y + r.h).fold(f32::MIN, f32::max) + pad;
    RectPt {
        x,
        y,
        w: right - x,
        h: bottom - y,
    }
}

/// Underline and strikethrough sit at these fractions of the line box, measured from its top.
const UNDERLINE_AT: f32 = 0.92;
const STRIKEOUT_AT: f32 = 0.55;

fn map_rect(frame: PageFrame, rect: RectPt, kind: MarkupKind) -> Mapped {
    let RectPt { x, y, w, h } = rect;
    mapped_from_quad(
        [
            frame.to_user_point(x, y),
            frame.to_user_point(x + w, y),
            frame.to_user_point(x, y + h),
            frame.to_user_point(x + w, y + h),
        ],
        kind,
    )
}

/// The drawing data of one marked line from its corners in user space (top-left, top-right,
/// bottom-left, bottom-right as the reader sees the line), shared by adding and updating.
pub(super) fn mapped_from_quad(quad: [(f32, f32); 4], kind: MarkupKind) -> Mapped {
    let [tl, tr, bl, br] = quad;
    let at = match kind {
        MarkupKind::Underline => UNDERLINE_AT,
        _ => STRIKEOUT_AT,
    };
    let along = |top: (f32, f32), bottom: (f32, f32)| {
        (
            top.0 + (bottom.0 - top.0) * at,
            top.1 + (bottom.1 - top.1) * at,
        )
    };
    let height = ((bl.0 - tl.0).powi(2) + (bl.1 - tl.1).powi(2)).sqrt();
    Mapped {
        quad,
        line: (along(tl, bl), along(tr, br)),
        stroke: (height * 0.07).clamp(0.6, 1.5),
    }
}

/// Appends `annotation` to the page's `/Annots`. An indirect or shared array is copied into the
/// page dictionary first, so other pages that share it keep theirs.
pub(super) fn append_annotation(
    doc: &mut Document,
    page_id: ObjectId,
    annotation: ObjectId,
) -> CoreResult<()> {
    let mut annots = page_annots(doc, page_id)?;
    annots.push(Object::Reference(annotation));
    doc.get_dictionary_mut(page_id)
        .map_err(|_| refused("The page is missing"))?
        .set("Annots", annots);
    Ok(())
}

/// `D:YYYYMMDDHHmmSSZ` for the current UTC time.
pub(super) fn pdf_date_now() -> String {
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let (days, rest) = ((seconds / 86_400) as i64, seconds % 86_400);
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "D:{year:04}{month:02}{day:02}{:02}{:02}{:02}Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_date_has_the_pdf_shape() {
        let date = pdf_date_now();
        assert!(
            date.starts_with("D:20") && date.ends_with('Z') && date.len() == 17,
            "{date}"
        );
    }
}
