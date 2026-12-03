//! Append an invisible Unicode text layer and publish its batch only after verification.

use std::collections::{BTreeSet, HashSet};
use std::fmt::Write;
use std::sync::atomic::{AtomicBool, Ordering};

use ::ocr::{OcrLine, OcrQuad};
use fonts::{FontClass, FontFace};
use pdfium_render::prelude::*;

use super::commit::check_integrity_pages;
use super::content_stream::{apply_patches, decimal};
use super::embed::{add_invisible_font, register_font, Embedded, OCR_FALLBACK_GLYPH};
use super::source_index::index_page;
use crate::document::OpenDoc;
use crate::edit::record_edit;
use crate::geometry::PageFrame;
use crate::ocr::{self, OcrPageResult, OcrSourceVersion};
use crate::render::{get_page, ocr_size, raster_region};
use crate::{CoreError, CoreResult, DocId};

fn invalid(message: &str) -> CoreError {
    CoreError::InvalidRequest(message.into())
}

fn check_cancel(cancelled: &AtomicBool) -> CoreResult<()> {
    if cancelled.load(Ordering::SeqCst) {
        Err(CoreError::Cancelled)
    } else {
        Ok(())
    }
}

fn pdfium_error(error: impl std::fmt::Debug) -> CoreError {
    CoreError::Pdfium(format!("{error:?}"))
}

pub(crate) fn commit(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    doc: DocId,
    source: OcrSourceVersion,
    pages: Vec<OcrPageResult>,
    cancelled: &AtomicBool,
) -> CoreResult<()> {
    source.validate(doc, open)?;
    check_cancel(cancelled)?;
    let mut seen = HashSet::new();
    let mut ready = Vec::new();
    for mut item in pages {
        if !seen.insert(item.page) {
            return Err(invalid("A page appears more than once in the OCR batch."));
        }
        item.lines.retain(|line| !line.text.trim().is_empty());
        if !item.lines.is_empty() && ocr::eligible(open, item.page)? {
            ready.push(item);
        }
        check_cancel(cancelled)?;
    }
    if ready.is_empty() {
        return Ok(());
    }

    open.source()?;
    let original = open
        .source_cache
        .as_ref()
        .expect("source() filled the cache");
    let mut patched = original.doc.clone();
    let face = fonts::bundled(FontClass::Sans, false, false);
    // One subset of every character in the batch, shared by its pages.
    let chars: BTreeSet<char> = ready
        .iter()
        .flat_map(|item| &item.lines)
        .flat_map(|line| line.text.chars())
        .collect();
    let (font, codes) = add_invisible_font(&mut patched, &face, &chars)?;
    let mut embedded = Embedded {
        resource: Vec::new(),
        codes,
    };
    for item in &ready {
        check_cancel(cancelled)?;
        let original_page = get_page(open, item.page)?;
        let matrix = PageFrame::of(&original_page)?.raster_matrix();
        let source_page = index_page(&patched, item.page)?;
        embedded.resource = register_font(&mut patched, source_page.page_id, font)?;
        let commands = content(&item.lines, matrix, &face, &embedded)?;
        apply_patches(&mut patched, &source_page, &[], Some(commands.as_bytes()))?;
    }

    let changed: Vec<_> = ready.iter().map(|item| item.page).collect();
    check_integrity_pages(&original.doc, &patched, &changed)?;
    let mut bytes = Vec::new();
    patched
        .save_to(&mut bytes)
        .map_err(|error| CoreError::Io(error.to_string()))?;
    let candidate = open.reload(pdfium, bytes)?;
    if candidate.pages().len() != open.doc.pages().len() {
        return Err(CoreError::TextReadBack);
    }
    for item in &ready {
        check_cancel(cancelled)?;
        let before = get_page(open, item.page)?;
        let after = candidate
            .pages()
            .get(item.page as PdfPageIndex)
            .map_err(pdfium_error)?;
        let frame = PageFrame::of(&before)?;
        let size = ocr_size(frame, 144)?;
        if raster_region(&before, size, (0, 0), size)? != raster_region(&after, size, (0, 0), size)?
        {
            return Err(invalid(
                "The searchable layer changed the page's appearance.",
            ));
        }
        let text = after.text().map_err(pdfium_error)?;
        // Bounded text takes unrotated PDF coordinates. PdfPageText::all()
        // uses displayed dimensions and can clip text on rotated or offset pages.
        let bounds = after.boundaries().bounding().map_err(pdfium_error)?.bounds;
        let extracted = whitespace(&text.inside_rect(bounds));
        let searchable = |query: &str| -> CoreResult<bool> {
            Ok(extracted.contains(query)
                && text
                    .search(query, &PdfSearchOptions::new())
                    .map_err(pdfium_error)?
                    .iter(PdfSearchDirection::SearchForward)
                    .next()
                    .is_some())
        };
        for line in &item.lines {
            let phrase = whitespace(&line.text);
            if searchable(&phrase)? {
                continue;
            }
            // PDFium can interleave nearby text and drop a hyphen at a line break.
            // Verify each word when it cannot read back the complete phrase in order.
            let mut words = phrase.split_whitespace().peekable();
            while let Some(word) = words.next() {
                if searchable(word)? {
                    continue;
                }
                if words.peek().is_none() {
                    if let Some(prefix) = word.strip_suffix('-').filter(|s| !s.is_empty()) {
                        if searchable(prefix)? {
                            continue;
                        }
                    }
                }
                return Err(CoreError::TextReadBack);
            }
        }
    }
    source.validate(doc, open)?;
    check_cancel(cancelled)?;
    let snapshot = open
        .source_cache
        .take()
        .expect("source remains cached")
        .bytes;
    open.doc = candidate;
    record_edit(open, snapshot);
    Ok(())
}

fn whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn content(
    lines: &[OcrLine],
    matrix: [f32; 6],
    face: &FontFace,
    font: &Embedded,
) -> CoreResult<String> {
    let name = std::str::from_utf8(&font.resource).map_err(|_| CoreError::TextReadBack)?;
    let mut out = format!("/PdfEditorOcr BMC\nBT /{name} 1 Tf 3 Tr\n");
    for (id, line) in lines.iter().enumerate() {
        writeln!(out, "/PdfEditorOcrLine <</ID {id}>> BDC").unwrap();
        if !valid_words(line) {
            let text = line.text.trim();
            show(&mut out, text, text, line.quad, matrix, face, font)?;
            out.push_str("EMC\n");
            continue;
        }
        for (index, word) in line.words.iter().enumerate() {
            let start = word.byte_range.start;
            let end = line
                .words
                .get(index + 1)
                .map_or(word.byte_range.end, |next| next.byte_range.start);
            let word_text = &line.text[word.byte_range.clone()];
            show(
                &mut out,
                word_text,
                &line.text[start..end],
                word.quad,
                matrix,
                face,
                font,
            )?;
        }
        out.push_str("EMC\n");
    }
    out.push_str("ET\nEMC\n");
    Ok(out)
}

fn valid_words(line: &OcrLine) -> bool {
    if line.words.is_empty() {
        return false;
    }
    let mut previous = 0;
    for word in &line.words {
        let range = &word.byte_range;
        if range.start < previous
            || !line
                .text
                .get(previous..range.start)
                .is_some_and(|gap| gap.trim().is_empty())
            || !line
                .text
                .get(range.clone())
                .is_some_and(|text| !text.is_empty() && !text.contains(char::is_whitespace))
        {
            return false;
        }
        previous = range.end;
    }
    line.text[previous..].trim().is_empty()
}

fn show(
    output: &mut String,
    width_text: &str,
    text: &str,
    quad: OcrQuad,
    [a, b, c, d, e, f]: [f32; 6],
    face: &FontFace,
    font: &Embedded,
) -> CoreResult<()> {
    let corners = [
        quad.top_left,
        quad.top_right,
        quad.bottom_left,
        quad.bottom_right,
    ];
    if !corners
        .iter()
        .flatten()
        .all(|coordinate| (0.0..=1.0).contains(coordinate))
    {
        return Err(invalid("The OCR text box is outside the scan."));
    }
    let user = |[x, y]: [f32; 2]| (a * x + c * (1.0 - y) + e, b * x + d * (1.0 - y) + f);
    let [tl, tr, bl, br] = corners.map(user);
    let metrics = face.metrics();
    let em = f32::from(metrics.units_per_em);
    let descender = f32::from(metrics.descender) / em;
    let height_em = (f32::from(metrics.ascender) - f32::from(metrics.descender)) / em;
    let advance = width_text
        .chars()
        .map(|ch| {
            face.advance_em(ch)
                .or_else(|| face.advance_em(OCR_FALLBACK_GLYPH))
                .map(|advance| (advance * 1000.0).round() / 1000.0)
                .ok_or(CoreError::TextReadBack)
        })
        .sum::<CoreResult<f32>>()?;
    if advance <= 0.0 || height_em <= 0.0 {
        return Err(CoreError::TextReadBack);
    }
    let up = ((tl.0 - bl.0) / height_em, (tl.1 - bl.1) / height_em);
    let right = (
        ((br.0 - bl.0) + (tr.0 - tl.0)) / (2.0 * advance),
        ((br.1 - bl.1) + (tr.1 - tl.1)) / (2.0 * advance),
    );
    let origin = (bl.0 - up.0 * descender, bl.1 - up.1 * descender);
    let matrix = [right.0, right.1, up.0, up.1, origin.0, origin.1];
    if !matrix.iter().all(|v| v.is_finite()) || (right.0 * up.1 - right.1 * up.0).abs() < 0.0001 {
        return Err(invalid("The OCR text box has no usable area."));
    }
    for v in matrix {
        write!(output, "{} ", decimal(f64::from(v))).unwrap();
    }
    output.push_str("Tm <");
    for ch in text.chars() {
        let cid = font.codes.get(&ch).ok_or(CoreError::TextReadBack)?;
        write!(output, "{cid:04X}").unwrap();
    }
    output.push_str("> Tj\n");
    Ok(())
}
