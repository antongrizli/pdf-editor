use image::RgbImage;
use pdfium_render::prelude::*;

use crate::document::{OpenDoc, SourceCache};
use crate::geometry::PageFrame;
use crate::render::raster_region;
use crate::{CoreError, CoreResult, RectPt};

use super::model::ComplexReason;
use super::{content_stream, content_stream::ShowEdit, extract, source_index};

const SCALE: f32 = 2.0;
const PAD_PT: f32 = 2.0;
const MAX_PIXELS: u64 = 12_000_000;

fn invalid(message: &str) -> CoreError {
    CoreError::InvalidRequest(message.into())
}

fn pdfium_error(error: PdfiumError) -> CoreError {
    CoreError::Pdfium(format!("{error:?}"))
}

pub(crate) enum Selection {
    UniqueText(String),
    Block(u32),
}

pub(crate) fn check_request(
    open: &OpenDoc,
    page: u32,
    revision: u64,
    selection: &Selection,
    replacement: &str,
) -> CoreResult<()> {
    if open.revision != revision {
        return Err(CoreError::Stale);
    }
    let count = open.doc.pages().len() as u32;
    if page >= count {
        return Err(CoreError::PageOutOfRange { page, count });
    }
    if let Selection::UniqueText(expected) = selection {
        check_text(expected, replacement)?;
    } else if !valid_block_text(replacement) {
        return Err(invalid(
            "A block edit needs nonempty text with valid line breaks",
        ));
    }
    Ok(())
}

fn valid_text(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= 1024 && !text.chars().any(char::is_control)
}

fn valid_block_text(text: &str) -> bool {
    text.len() <= 1024 && text.split('\n').all(valid_text)
}

fn check_text(expected: &str, replacement: &str) -> CoreResult<()> {
    if expected.trim() == replacement.trim() || !valid_text(expected) || !valid_text(replacement) {
        return Err(invalid(
            "A text edit needs different, nonempty text on one line",
        ));
    }
    Ok(())
}

/// Refuses a [`Selection::Block`] whose block is drawn more than once at its place. The anchored
/// rewrite patches only the show the block maps to, so an overprinted copy would stay visible
/// under the new text; [`super::commit`] refuses such blocks the same way before writing.
pub(crate) fn refuse_duplicated_block(
    open: &OpenDoc,
    source: &SourceCache,
    page: u32,
    selection: &Selection,
) -> CoreResult<()> {
    let Selection::Block(block) = selection else {
        // Equal shows make a unique-text selection ambiguous in `content_stream::rewrite`.
        return Ok(());
    };
    let page_source = source_index::index_page(&source.doc, page)?;
    let original = open
        .doc
        .pages()
        .get(page as PdfPageIndex)
        .map_err(pdfium_error)?;
    let detection = extract::detect(&original, page, open.revision, Some(&page_source))?;
    let duplicated = detection
        .blocks
        .get(*block as usize)
        .is_some_and(|block| block.reasons.contains(&ComplexReason::DuplicatedText));
    if duplicated {
        return Err(invalid(extract::DUPLICATED_TEXT_REFUSAL));
    }
    Ok(())
}

/// Create the next document off to the side. None of these steps can dirty the live PDF.
pub(crate) fn prepare_replacement(
    pdfium: &'static Pdfium,
    open: &OpenDoc,
    source: &SourceCache,
    page: u32,
    selection: &Selection,
    replacement: &str,
) -> CoreResult<PdfDocument<'static>> {
    let original = open
        .doc
        .pages()
        .get(page as PdfPageIndex)
        .map_err(pdfium_error)?;
    let block_edits;
    let shows = match selection {
        Selection::Block(id) => {
            block_edits = extract::resolve_block(&original, *id, replacement)?;
            if block_edits.len() == 1 {
                check_text(&block_edits[0].before.run.text, replacement)?;
            } else if block_edits
                .iter()
                .all(|edit| edit.expected == edit.replacement)
                || block_edits
                    .iter()
                    .any(|edit| !valid_text(&edit.expected) || !valid_text(&edit.replacement))
            {
                return Err(invalid(
                    "A block edit needs different, nonempty text in its existing runs",
                ));
            }
            block_edits
                .iter()
                .map(|edit| ShowEdit {
                    expected: &edit.expected,
                    replacement: &edit.replacement,
                    anchor: Some(edit.before.position),
                })
                .collect()
        }
        Selection::UniqueText(text) => {
            block_edits = Vec::new();
            vec![ShowEdit {
                expected: text,
                replacement,
                anchor: None,
            }]
        }
    };
    let page_source = source_index::index_page(&source.doc, page)?;
    let bytes = content_stream::rewrite(&source.doc, &page_source, &shows)?;
    let candidate = open.reload(pdfium, bytes)?;
    let edited = candidate
        .pages()
        .get(page as PdfPageIndex)
        .map_err(pdfium_error)?;
    let (old_bounds, new_bounds) = if !block_edits.is_empty() {
        let updated = extract::verify_replaced_block(&edited, &block_edits)?;
        block_edits
            .iter()
            .zip(updated)
            .filter(|(edit, _)| edit.expected != edit.replacement)
            .map(|(edit, rect)| (edit.before.rect, rect))
            .unzip()
    } else {
        let expected = shows[0].expected;
        let old = unique_match(&original, expected.trim())?;
        let new = unique_match(&edited, replacement.trim())?;
        let edited_text = edited.text().map_err(pdfium_error)?;
        let old_search = edited_text
            .search(expected.trim(), &PdfSearchOptions::new().match_case(true))
            .map_err(pdfium_error)?;
        if old_search
            .iter(PdfSearchDirection::SearchForward)
            .next()
            .is_some()
        {
            return Err(invalid(
                "The original text remains searchable after replacement",
            ));
        }
        (old, new)
    };
    verify_appearance(&original, &edited, &old_bounds, &new_bounds)?;
    drop(edited);
    Ok(candidate)
}

fn unique_match(page: &PdfPage, text: &str) -> CoreResult<Vec<RectPt>> {
    let frame = PageFrame::of(page)?;
    let page_text = page.text().map_err(pdfium_error)?;
    let search = page_text
        .search(text, &PdfSearchOptions::new().match_case(true))
        .map_err(pdfium_error)?;
    let mut matches = search.iter(PdfSearchDirection::SearchForward);
    let hit = matches
        .next()
        .ok_or_else(|| invalid("The text could not be verified after extraction"))?;
    if matches.next().is_some() {
        return Err(invalid("The visible text match is ambiguous"));
    }
    let bounds: Vec<_> = hit
        .iter()
        .map(|segment| frame.to_displayed_rect(&segment.bounds()))
        .collect();
    if bounds.is_empty() {
        return Err(invalid("The matched text has no visible bounds"));
    }
    Ok(bounds)
}

pub(super) fn verifiable_page(width_pt: f32, height_pt: f32) -> bool {
    let width = (width_pt * SCALE).ceil() as u32;
    let height = (height_pt * SCALE).ceil() as u32;
    width > 0 && height > 0 && u64::from(width) * u64::from(height) <= MAX_PIXELS
}

pub(crate) fn verify_appearance(
    original: &PdfPage,
    edited: &PdfPage,
    old_bounds: &[RectPt],
    new_bounds: &[RectPt],
) -> CoreResult<()> {
    let size = |page: &PdfPage| {
        (
            (page.width().value * SCALE).ceil() as u32,
            (page.height().value * SCALE).ceil() as u32,
        )
    };
    let (width, height) = size(original);
    if size(edited) != (width, height)
        || !verifiable_page(original.width().value, original.height().value)
    {
        return Err(invalid(
            "The edited page cannot be compared at verification resolution",
        ));
    }
    if appearance_differs_outside(
        original,
        edited,
        (width, height),
        (SCALE, SCALE),
        old_bounds,
        new_bounds,
    )? {
        return Err(invalid(
            "The text edit changed the page outside the selected text",
        ));
    }
    Ok(())
}

/// Compare stamp edits at full verification resolution where it fits, and scale down the
/// entire page for larger formats to keep both verification bitmaps within the pixel budget.
pub(crate) fn verify_drawing_appearance(
    original: &PdfPage,
    edited: &PdfPage,
    old_bounds: &[RectPt],
    new_bounds: &[RectPt],
) -> CoreResult<()> {
    let size = (original.width().value, original.height().value);
    if size != (edited.width().value, edited.height().value)
        || ![size.0, size.1]
            .into_iter()
            .all(|side| side.is_finite() && side > 0.0)
    {
        return Err(invalid(
            "The page dimensions could not be verified after the signature edit",
        ));
    }
    let (width, height) = size;
    let (pixels, scales) = if verifiable_page(width, height) {
        (
            (
                (width * SCALE).ceil() as u32,
                (height * SCALE).ceil() as u32,
            ),
            (SCALE, SCALE),
        )
    } else {
        let (width, height) = (f64::from(width), f64::from(height));
        // The edge limit also bounds unusually wide or narrow pages when one axis rounds to 1 px.
        const MAX_EDGE_PX: f64 = 32_768.0;
        let scale = (MAX_PIXELS as f64 / (width * height))
            .sqrt()
            .min(MAX_EDGE_PX / width.max(height))
            .min(f64::from(SCALE));
        let pixels = (
            (width * scale).floor().max(1.0) as u32,
            (height * scale).floor().max(1.0) as u32,
        );
        let scales = (pixels.0 as f64 / width, pixels.1 as f64 / height);
        (pixels, (scales.0 as f32, scales.1 as f32))
    };
    if appearance_differs_outside(original, edited, pixels, scales, old_bounds, new_bounds)? {
        return Err(invalid(
            "The signature edit changed the page outside the signature area",
        ));
    }
    Ok(())
}

fn appearance_differs_outside(
    original: &PdfPage,
    edited: &PdfPage,
    pixels: (u32, u32),
    (scale_x, scale_y): (f32, f32),
    old_bounds: &[RectPt],
    new_bounds: &[RectPt],
) -> CoreResult<bool> {
    let before = raster_region(original, pixels, (0, 0), pixels)?;
    let after = raster_region(edited, pixels, (0, 0), pixels)?;
    let padded: Vec<_> = old_bounds
        .iter()
        .chain(new_bounds)
        .map(|rect| {
            (
                ((rect.x - PAD_PT) * scale_x).floor() as u32,
                ((rect.y - PAD_PT) * scale_y).floor() as u32,
                ((rect.x + rect.w + PAD_PT) * scale_x).ceil() as u32,
                ((rect.y + rect.h + PAD_PT) * scale_y).ceil() as u32,
            )
        })
        .collect();
    Ok(changes_outside(&before, &after, &padded))
}

fn changes_outside(
    before: &RgbImage,
    after: &RgbImage,
    permitted: &[(u32, u32, u32, u32)],
) -> bool {
    before
        .enumerate_pixels()
        .zip(after.pixels())
        .any(|((x, y, original), next)| {
            original
                .0
                .iter()
                .zip(next.0)
                .any(|(a, b)| a.abs_diff(b) > 2)
                && !permitted.iter().any(|&(left, top, right, bottom)| {
                    x >= left && x < right && y >= top && y < bottom
                })
        })
}
