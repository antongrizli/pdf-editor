//! Free-text annotations: a box of text drawn with an embedded font, wrapped to the box width and
//! clipped to it. The text colour and size live in `/DA`; `/C` (the box colour) is left unset.

use lopdf::{dictionary, text_string, Document, Object, Stream};
use pdfium_render::prelude::*;

use super::font::{clean, AnnotationFont};
use super::note::{reals, upright_box};
use super::update::MAX_CONTENTS_CHARS;
use super::write::{append_annotation, check_rect, new_name, pdf_date_now, refused, union, PAD_PT};
use super::FreeTextSpec;
use crate::document::OpenDoc;
use crate::error::{CoreError, CoreResult};
use crate::geometry::PageFrame;
use crate::text::commit::{check_revision_page, commit_annotation_edit};
use crate::RectPt;

pub const MIN_FONT_SIZE: f32 = 6.0;
pub const MAX_FONT_SIZE: f32 = 72.0;
const LINE_HEIGHT: f32 = 1.2;
const PADDING: f32 = 2.0;

pub(super) fn check_size(size: f32) -> CoreResult<()> {
    if size.is_finite() && (MIN_FONT_SIZE..=MAX_FONT_SIZE).contains(&size) {
        Ok(())
    } else {
        Err(refused("the font size must be between 6 and 72 points"))
    }
}

pub(super) fn check_text(text: &str) -> CoreResult<()> {
    if text.chars().count() > MAX_CONTENTS_CHARS {
        return Err(refused("the text is longer than 10,000 characters"));
    }
    if clean(text).trim().is_empty() {
        return Err(refused("type some text first"));
    }
    Ok(())
}

/// `/DA` string for a colour and size.
pub(super) fn default_appearance(color: [u8; 3], size: f32) -> String {
    let [r, g, b] = color.map(|c| f32::from(c) / 255.0);
    format!("/Helv {size:.2} Tf {r:.4} {g:.4} {b:.4} rg")
}

/// Size and colour from a `/DA` string (`... /F 12 Tf 1 0 0 rg`, or `g` for gray).
pub(crate) fn parse_default_appearance(da: &[u8]) -> (Option<f32>, Option<[u8; 3]>) {
    let text = String::from_utf8_lossy(da);
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let number = |i: usize| tokens.get(i).and_then(|t| t.parse::<f32>().ok());
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    let mut size = None;
    let mut color = None;
    for (index, token) in tokens.iter().enumerate() {
        match *token {
            "Tf" if index >= 1 => size = number(index - 1),
            "rg" if index >= 3 => {
                if let (Some(r), Some(g), Some(b)) =
                    (number(index - 3), number(index - 2), number(index - 1))
                {
                    color = Some([byte(r), byte(g), byte(b)]);
                }
            }
            "g" if index >= 1 => color = number(index - 1).map(|v| [byte(v); 3]),
            _ => {}
        }
    }
    (size, color)
}

/// Greedy word wrap of `text` (already cleaned) to `width` points at `size` points: hard breaks on
/// newlines, breaks at spaces, and a word longer than the line is split between characters.
pub(crate) fn wrap(font: &AnnotationFont, text: &str, size: f32, width: f32) -> Vec<String> {
    let measure = |s: &str| s.chars().map(|c| font.advance(c)).sum::<f32>() * size;
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let mut line = String::new();
        for word in paragraph.split(' ') {
            let candidate = if line.is_empty() {
                word.to_owned()
            } else {
                format!("{line} {word}")
            };
            if measure(&candidate) <= width {
                line = candidate;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            // A word wider than the box: fill lines character by character.
            let mut piece = String::new();
            for ch in word.chars() {
                if !piece.is_empty() && measure(&format!("{piece}{ch}")) > width {
                    lines.push(std::mem::take(&mut piece));
                }
                piece.push(ch);
            }
            line = piece;
        }
        lines.push(line);
    }
    lines
}

/// The appearance stream and `[left, bottom, right, top]` of a free-text box. Embeds the font into
/// `doc`; refuses text the font cannot draw.
pub(super) fn build_appearance(
    doc: &mut Document,
    frame: PageFrame,
    rect: RectPt,
    contents: &str,
    size: f32,
    color: [u8; 3],
) -> CoreResult<(Stream, [f32; 4])> {
    let text = clean(contents);
    let font = AnnotationFont::embed(doc, &text)?;
    let (bounds, matrix) = upright_box(frame, rect, rect.w, rect.h);
    let [r, g, b] = color.map(|c| f32::from(c) / 255.0);
    let mut content = format!(
        "q 0 0 {:.3} {:.3} re W n BT /F {size:.3} Tf {r:.4} {g:.4} {b:.4} rg\n",
        rect.w, rect.h
    );
    for (index, line) in wrap(&font, &text, size, rect.w - 2.0 * PADDING)
        .iter()
        .enumerate()
    {
        if line.is_empty() {
            continue;
        }
        let baseline = rect.h - PADDING - size * 0.95 - index as f32 * size * LINE_HEIGHT;
        content.push_str(&format!("1 0 0 1 {PADDING:.3} {baseline:.3} Tm "));
        let mut bytes = content.into_bytes();
        lopdf::Writer::write_object(&mut bytes, &font.encode(line))
            .map_err(|_| refused("The text could not be written"))?;
        bytes.extend_from_slice(b" Tj\n");
        content = String::from_utf8(bytes).map_err(|_| refused("The text could not be written"))?;
    }
    content.push_str("ET Q\n");
    let stream = Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "Resources" => dictionary! { "Font" => dictionary! { "F" => font.id } },
            "BBox" => vec![0.into(), 0.into(), Object::Real(rect.w), Object::Real(rect.h)],
            "Matrix" => matrix.iter().map(|v| Object::Real(*v)).collect::<Vec<_>>(),
        },
        content.into_bytes(),
    );
    Ok((stream, bounds))
}

/// Adds the free-text box as one undoable edit. Empty or over-long text, a font size outside
/// 6-72 pt, a rectangle off the page or smaller than half a point, and text the font cannot draw
/// are refused with nothing changed.
pub(crate) fn add_free_text(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
    spec: &FreeTextSpec,
) -> CoreResult<()> {
    check_revision_page(open, page, revision)?;
    check_size(spec.font_size)?;
    check_text(&spec.contents)?;
    let frame = {
        let current = open
            .doc
            .pages()
            .get(page as PdfPageIndex)
            .map_err(|error| CoreError::Pdfium(format!("{error:?}")))?;
        PageFrame::of(&current)?
    };
    check_rect(frame, spec.rect)?;
    commit_annotation_edit(
        pdfium,
        open,
        page,
        revision,
        &[union(&[spec.rect], PAD_PT)],
        |doc, page_id| {
            if doc.max_id > u32::MAX - 8 {
                return Err(refused("Cannot allocate PDF annotation objects"));
            }
            let (appearance, bounds) = build_appearance(
                doc,
                frame,
                spec.rect,
                &spec.contents,
                spec.font_size,
                spec.color,
            )?;
            let appearance = doc.add_object(appearance);
            let annotation = doc.add_object(dictionary! {
                "Type" => "Annot", "Subtype" => "FreeText", "F" => 4,
                "Rect" => reals(&bounds), "Contents" => text_string(&clean(&spec.contents)),
                "DA" => Object::string_literal(default_appearance(spec.color, spec.font_size)),
                "Q" => 0, "BS" => dictionary! { "W" => 0 }, "CA" => 1,
                "M" => Object::string_literal(pdf_date_now()),
                "NM" => Object::string_literal(new_name()),
                "AP" => dictionary! { "N" => appearance },
            });
            append_annotation(doc, page_id, annotation)
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_appearance_round_trips() {
        let da = default_appearance([255, 0, 128], 14.0);
        let (size, color) = parse_default_appearance(da.as_bytes());
        assert_eq!(size, Some(14.0));
        assert_eq!(color, Some([255, 0, 128]));
        assert_eq!(
            parse_default_appearance(b"/Helv 0 Tf 0 g"),
            (Some(0.0), Some([0, 0, 0]))
        );
        assert_eq!(parse_default_appearance(b"garbage"), (None, None));
    }
}
