//! Sticky notes: a `Text` annotation drawn as a small icon, with a linked popup that carries
//! nothing but its position (the note text lives in the note's `/Contents`).

use lopdf::{dictionary, text_string, Object, ObjectId};
use pdfium_render::prelude::*;

use super::appearance::note_appearance;
use super::update::MAX_CONTENTS_CHARS;
use super::write::{new_name, page_annots, pdf_date_now, refused, union, PAD_PT};
use super::NoteSpec;
use crate::document::OpenDoc;
use crate::error::{CoreError, CoreResult};
use crate::geometry::PageFrame;
use crate::text::commit::{check_revision_page, commit_annotation_edit};
use crate::RectPt;

/// Side of the note icon, in points.
pub const NOTE_SIZE: f32 = 20.0;
const POPUP_W: f32 = 160.0;
const POPUP_H: f32 = 100.0;
/// Print + no zoom: the icon keeps its size on screen; its appearance is already upright, so no
/// `NoRotate` flag (readers would rotate it a second time).
pub(super) const NOTE_FLAGS: i64 = 4 | 8;

/// The icon box with its top-left at `point`, kept inside the page.
pub(super) fn icon_rect(frame: PageFrame, point: (f32, f32)) -> RectPt {
    let x = point
        .0
        .clamp(0.0, (frame.displayed_width() - NOTE_SIZE).max(0.0));
    let y = point
        .1
        .clamp(0.0, (frame.displayed_height() - NOTE_SIZE).max(0.0));
    RectPt {
        x,
        y,
        w: NOTE_SIZE,
        h: NOTE_SIZE,
    }
}

/// Where the popup sits: right of the icon, or left of it when there is no room, on the page.
pub(super) fn popup_rect(frame: PageFrame, icon: RectPt) -> RectPt {
    let right = icon.x + icon.w + 4.0;
    let x = if right + POPUP_W <= frame.displayed_width() {
        right
    } else {
        (icon.x - 4.0 - POPUP_W).max(0.0)
    };
    let y = icon.y.min((frame.displayed_height() - POPUP_H).max(0.0));
    RectPt {
        x,
        y,
        w: POPUP_W.min(frame.displayed_width()),
        h: POPUP_H.min(frame.displayed_height()),
    }
}

/// A displayed rectangle as `[left, bottom, right, top]` in user space plus the form matrix that
/// draws a `size`-square box upright inside it.
pub(crate) fn upright_box(
    frame: PageFrame,
    rect: RectPt,
    width: f32,
    height: f32,
) -> ([f32; 4], [f32; 6]) {
    let [a, b, c, d, e, f] = frame.rect_matrix(rect);
    let left = e + a.min(0.0) + c.min(0.0);
    let bottom = f + b.min(0.0) + d.min(0.0);
    let right = e + a.max(0.0) + c.max(0.0);
    let top = f + b.max(0.0) + d.max(0.0);
    (
        [left, bottom, right, top],
        [
            a / width,
            b / width,
            c / height,
            d / height,
            e - left,
            f - bottom,
        ],
    )
}

pub(super) fn user_rect(frame: PageFrame, rect: RectPt) -> [f32; 4] {
    let a = frame.to_user_point(rect.x, rect.y);
    let b = frame.to_user_point(rect.x + rect.w, rect.y + rect.h);
    [a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1)]
}

pub(super) fn reals(values: &[f32]) -> Object {
    Object::Array(values.iter().map(|v| Object::Real(*v)).collect())
}

/// Adds the note as one undoable edit. Bad input (a point that is not finite, text over 10 000
/// characters) is refused with nothing changed; a stale revision is `Stale`.
pub(crate) fn add_note(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
    spec: &NoteSpec,
) -> CoreResult<()> {
    check_revision_page(open, page, revision)?;
    if !(spec.point.0.is_finite() && spec.point.1.is_finite()) {
        return Err(refused("the note position is not valid"));
    }
    if spec.contents.chars().count() > MAX_CONTENTS_CHARS {
        return Err(refused("the text is longer than 10,000 characters"));
    }
    let frame = {
        let current = open
            .doc
            .pages()
            .get(page as PdfPageIndex)
            .map_err(|error| CoreError::Pdfium(format!("{error:?}")))?;
        PageFrame::of(&current)?
    };
    let icon = icon_rect(frame, spec.point);
    let popup = popup_rect(frame, icon);
    let (bounds, matrix) = upright_box(frame, icon, NOTE_SIZE, NOTE_SIZE);
    let popup_user = user_rect(frame, popup);
    let [r, g, b] = spec.color.map(|c| f32::from(c) / 255.0);
    commit_annotation_edit(
        pdfium,
        open,
        page,
        revision,
        &[union(&[icon], PAD_PT)],
        |doc, page_id| {
            if doc.max_id > u32::MAX - 4 {
                return Err(refused("Cannot allocate PDF annotation objects"));
            }
            let appearance = doc.add_object(note_appearance(spec.color, NOTE_SIZE, matrix));
            let note: ObjectId = doc.new_object_id();
            let popup_id: ObjectId = doc.new_object_id();
            doc.set_object(
                note,
                dictionary! {
                    "Type" => "Annot", "Subtype" => "Text", "Name" => "Note", "F" => NOTE_FLAGS,
                    "Rect" => reals(&bounds), "Contents" => text_string(&spec.contents),
                    "C" => reals(&[r, g, b]), "CA" => 1, "Open" => false,
                    "M" => Object::string_literal(pdf_date_now()),
                    "NM" => Object::string_literal(new_name()),
                    "Popup" => popup_id,
                    "AP" => dictionary! { "N" => appearance },
                },
            );
            doc.set_object(
                popup_id,
                dictionary! {
                    "Type" => "Annot", "Subtype" => "Popup", "Rect" => reals(&popup_user),
                    "Parent" => note, "Open" => false, "F" => 28,
                },
            );
            let mut annots = page_annots(doc, page_id)?;
            annots.push(note.into());
            annots.push(popup_id.into());
            doc.get_dictionary_mut(page_id)
                .map_err(|_| refused("The page is missing"))?
                .set("Annots", annots);
            Ok(())
        },
    )
}
