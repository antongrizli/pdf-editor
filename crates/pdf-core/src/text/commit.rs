//! Commits an edited text block (spec §7.5): the new content is laid out in the fonts it
//! resolves to, the block's source shows are blanked, the new text is appended as its own
//! content stream, and the candidate is verified before it replaces the open document.

use std::collections::{BTreeSet, HashMap, HashSet};

use fonts::{FontClass, SystemFontSource};
use lopdf::{Dictionary, Document, Object, ObjectId, Stream};
use pdfium_render::prelude::*;
use unicode_normalization::UnicodeNormalization;

use crate::document::{OpenDoc, SourceCache};
use crate::edit::record_edit;
use crate::geometry::PageFrame;
use crate::{CoreError, CoreResult, RectPt};

use super::background::paper_colour;
use super::content_stream::{apply_patches, blank_shows, editor_section_patch};
use super::embed::embed_subset;
use super::emit::{emit_block, emitted_runs, Encoder, WriteFont};
use super::extract::{detect, Detection, DUPLICATED_TEXT_REFUSAL};
use super::fontres::{resolve, FontRequest, FontSet, ResolvedFont, Tier};
use super::layout::{
    layout, layout_box_for, Grow, LayoutParagraph, LayoutResult, Measure, StyledRun,
};
use super::model::{
    BlockContent, ComplexReason, FontNotice, LayoutPreview, ParaKind, Run, RunStyle, TextBlock,
};
use super::prosemirror::parse_doc;
use super::replace::{
    prepare_replacement, verify_appearance, verify_drawing_appearance, Selection,
};
use super::source_index::{index_page, shows_for_runs, PageSource, SourceFontKind};

const MAX_STREAM_BYTES: usize = 16 * 1024 * 1024;
/// How far a reloaded text object may stick out of the laid-out box.
const READ_BACK_TOLERANCE_PT: f32 = 1.0;

fn refused(message: &str) -> CoreError {
    CoreError::InvalidRequest(message.into())
}

fn pdfium_error(error: PdfiumError) -> CoreError {
    CoreError::Pdfium(format!("{error:?}"))
}

pub(crate) enum Target {
    /// A detected block; `frame` moves and resizes it (displayed points).
    Block {
        id: u32,
        frame: Option<RectPt>,
    },
    NewBox(RectPt),
}

pub(crate) fn box_default_style() -> RunStyle {
    RunStyle {
        family: "Noto Sans".into(),
        css_family: "\"Noto Sans\", sans-serif".into(),
        size_pt: 12.0,
        bold: false,
        italic: false,
        underline: false,
        color: "#000000".into(),
    }
}

pub(crate) fn insert_text_block(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    system: &dyn SystemFontSource,
    page: u32,
    rect: RectPt,
    revision: u64,
    content: &serde_json::Value,
) -> CoreResult<Vec<FontNotice>> {
    check_box_request(open, page, revision, rect)?;
    commit_target(
        pdfium,
        open,
        system,
        page,
        &Target::NewBox(rect),
        revision,
        content,
    )
}

pub(super) fn check_box_request(
    open: &OpenDoc,
    page: u32,
    revision: u64,
    rect: RectPt,
) -> CoreResult<()> {
    check_revision_page(open, page, revision)?;
    let original = open
        .doc
        .pages()
        .get(page as PdfPageIndex)
        .map_err(pdfium_error)?;
    let frame = PageFrame::of(&original)?;
    if ![rect.x, rect.y, rect.w, rect.h]
        .into_iter()
        .all(f32::is_finite)
        || rect.w < 1.0
        || rect.h < 0.0
        || rect.x < -0.5
        || rect.y < -0.5
        || rect.x + rect.w > frame.displayed_width() + 0.5
        || rect.y >= frame.displayed_height()
    {
        return Err(refused("the text box is outside the page"));
    }
    if !super::replace::verifiable_page(frame.displayed_width(), frame.displayed_height()) {
        return Err(refused(
            "Text boxes are not available on pages this large yet.",
        ));
    }
    Ok(())
}

/// Replaces block `block` of `page` with `content` (a ProseMirror document) as one undoable
/// edit, returning a notice for each family that had to be substituted. Every refusal happens
/// before `open` changes; content equal to the block's own is not an edit at all.
#[allow(clippy::too_many_arguments)]
pub(crate) fn edit_text_block(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    system: &dyn SystemFontSource,
    page: u32,
    block: u32,
    revision: u64,
    content: &serde_json::Value,
    frame: Option<RectPt>,
) -> CoreResult<Vec<FontNotice>> {
    commit_target(
        pdfium,
        open,
        system,
        page,
        &Target::Block { id: block, frame },
        revision,
        content,
    )
}

/// Replaces an unmapped or invisible OCR block with a text box in one undo step.
/// For OCR, the scanned pixels under the original box are covered before drawing the text.
/// Empty content removes the block. Every failure leaves the open document intact.
#[allow(clippy::too_many_arguments)]
pub(crate) fn replace_unmapped_block(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    system: &dyn SystemFontSource,
    page: u32,
    block: u32,
    revision: u64,
    content: &serde_json::Value,
    frame: Option<RectPt>,
) -> CoreResult<Vec<FontNotice>> {
    load_snapshot(open, page, revision)?;
    let before = open
        .source_cache
        .as_ref()
        .expect("source() filled the cache")
        .bytes
        .clone();
    let (rect, cover, mut objects) = {
        let cache = open
            .source_cache
            .as_ref()
            .expect("source() filled the cache");
        let original = open
            .doc
            .pages()
            .get(page as PdfPageIndex)
            .map_err(pdfium_error)?;
        let source = index_page(&cache.doc, page)?;
        let Detection {
            runs,
            groups,
            blocks,
            ..
        } = detect(&original, page, revision, Some(&source))?;
        let target = blocks
            .get(block as usize)
            .ok_or_else(|| refused("no such text block"))?;
        let replacement_rect = target
            .replace_rect
            .ok_or_else(|| refused("this block can't be edited in place"))?;
        let cover = target.scan_patch;
        let own: Vec<usize> = groups[block as usize].run_indices().collect();
        let objects: Vec<usize> = own.iter().map(|&index| runs[index].object_index).collect();
        // A text object that also draws other blocks' text cannot be removed without them.
        if runs
            .iter()
            .enumerate()
            .any(|(index, run)| !own.contains(&index) && objects.contains(&run.object_index))
        {
            return Err(refused(UNSAFE_REPLACE));
        }
        // The user's frame (moved or resized in the editor) wins, kept on the page; otherwise the
        // default box the detector offered.
        let boxed = match frame {
            Some(frame) => clamp_frame(frame, &PageFrame::of(&original)?, target.line_height_pt),
            None => replacement_rect,
        };
        (boxed, cover, objects)
    };
    objects.sort_unstable_by(|a, b| b.cmp(a));
    objects.dedup();

    let working = open.reload(pdfium, before.clone())?;
    let mut expected = object_counts(&working, page)?;
    {
        let page_objects = working
            .pages()
            .get(page as PdfPageIndex)
            .map_err(pdfium_error)?;
        for index in &objects {
            let kind = page_objects
                .objects()
                .get(*index)
                .map_err(pdfium_error)?
                .object_type();
            if let Some(count) = expected.get_mut(&format!("{kind:?}")) {
                *count -= 1;
            }
        }
    }
    expected.retain(|_, count| *count > 0);
    {
        let mut target_page = working
            .pages()
            .get(page as PdfPageIndex)
            .map_err(pdfium_error)?;
        for index in &objects {
            target_page
                .objects_mut()
                .remove_object_at_index(*index)
                .map_err(pdfium_error)?;
        }
        target_page.regenerate_content().map_err(pdfium_error)?;
    }
    let intermediate = working.save_to_bytes().map_err(pdfium_error)?;
    drop(working);
    let removed = open.reload(pdfium, intermediate)?;
    if removed.pages().len() != open.doc.pages().len() {
        return Err(CoreError::TextReadBack);
    }
    // PDFium rewrites the whole page. It must keep every object but the removed text, or the
    // page would lose content the user never touched (it drops some inline images).
    if object_counts(&removed, page)? != expected {
        return Err(refused(UNSAFE_REPLACE));
    }
    let removed = if let Some(rect) = cover {
        let original = open
            .doc
            .pages()
            .get(page as PdfPageIndex)
            .map_err(pdfium_error)?;
        let [a, b, c, d, e, f] = PageFrame::of(&original)?.rect_matrix(rect);
        let bytes = removed.save_to_bytes().map_err(pdfium_error)?;
        let mut patched = Document::load_mem(&bytes).map_err(|_| refused(UNSAFE_REPLACE))?;
        let source = index_page(&patched, page)?;
        // Fill with the paper colour around the box, taken from the unedited page.
        let [red, green, blue] = paper_colour(&original, rect)?.map(|c| f32::from(c) / 255.0);
        let cover = format!(
            "q {a:.6} {b:.6} {c:.6} {d:.6} {e:.6} {f:.6} cm {red:.4} {green:.4} {blue:.4} rg 0 0 1 1 re f Q"
        );
        apply_patches(&mut patched, &source, &[], Some(cover.as_bytes()))?;
        let mut bytes = Vec::new();
        patched
            .save_to(&mut bytes)
            .map_err(|_| refused(UNSAFE_REPLACE))?;
        let covered = open.reload(pdfium, bytes)?;
        {
            let edited = covered
                .pages()
                .get(page as PdfPageIndex)
                .map_err(pdfium_error)?;
            verify_appearance(&original, &edited, &[], &[rect])?;
        }
        covered
    } else {
        removed
    };
    if !has_visible_text(content) {
        open.doc = removed;
        record_edit(open, before);
        return Ok(Vec::new());
    }

    // Write the new text onto the page without the old block: that page is the baseline the
    // candidate is verified against.
    let kept = std::mem::replace(&mut open.doc, removed);
    open.source_cache = None;
    let written = (|| {
        load_snapshot(open, page, revision)?;
        let cache = open
            .source_cache
            .as_ref()
            .expect("source() filled the cache");
        prepare(
            pdfium,
            open,
            cache,
            system,
            page,
            &Target::NewBox(rect),
            content,
        )?
        .ok_or_else(|| refused("there is no text to write"))
    })();
    match written {
        Ok((candidate, notices)) => {
            open.doc = candidate;
            record_edit(open, before);
            Ok(notices)
        }
        Err(error) => {
            open.doc = kept;
            open.source_cache = None;
            Err(error)
        }
    }
}

/// Space kept between a replaced line and a neighbour on the same row.
const REPLACE_GAP_PT: f32 = 6.0;
/// The page margin a widened replacement stops at.
const REPLACE_MARGIN_PT: f32 = 36.0;

/// The text box a replaced block is rewritten into. A paragraph keeps its column width. A single
/// line may use the room to its right, up to the next block on the same row or the page margin,
/// so a longer entry stays on one line instead of wrapping inside the old line's tight box. It is
/// never narrower than the block it replaces.
pub(super) fn replacement_box(
    target: RectPt,
    line_count: usize,
    others: &[RectPt],
    page_width: f32,
) -> RectPt {
    if line_count != 1 || !page_width.is_finite() {
        return target;
    }
    let own_right = target.x + target.w;
    let beside = others
        .iter()
        .filter(|other| {
            other.x > target.x + 0.5
                && other.y < target.y + target.h
                && target.y < other.y + other.h
        })
        .map(|other| other.x - REPLACE_GAP_PT)
        .fold(f32::INFINITY, f32::min);
    let right = beside.min(page_width - REPLACE_MARGIN_PT).max(own_right);
    RectPt {
        w: right - target.x,
        ..target
    }
}

const UNSAFE_REPLACE: &str =
    "This block can't be replaced without risking other content on the page, so it was left as it is.";

/// How many page objects of each kind a page holds.
fn object_counts(
    doc: &PdfDocument,
    page: u32,
) -> CoreResult<std::collections::BTreeMap<String, usize>> {
    let page = doc
        .pages()
        .get(page as PdfPageIndex)
        .map_err(pdfium_error)?;
    let mut counts = std::collections::BTreeMap::new();
    for object in page.objects().iter() {
        *counts
            .entry(format!("{:?}", object.object_type()))
            .or_insert(0) += 1;
    }
    Ok(counts)
}

pub(super) fn has_visible_text(content: &serde_json::Value) -> bool {
    match content {
        serde_json::Value::Object(map) => {
            map.get("text")
                .and_then(serde_json::Value::as_str)
                .is_some_and(|text| text.chars().any(|c| !c.is_whitespace()))
                || map.values().any(has_visible_text)
        }
        serde_json::Value::Array(items) => items.iter().any(has_visible_text),
        _ => false,
    }
}

#[allow(clippy::too_many_arguments)]
fn commit_target(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    system: &dyn SystemFontSource,
    page: u32,
    target: &Target,
    revision: u64,
    content: &serde_json::Value,
) -> CoreResult<Vec<FontNotice>> {
    load_snapshot(open, page, revision)?;
    let cache = open
        .source_cache
        .as_ref()
        .expect("source() filled the cache");
    let Some((candidate, notices)) = prepare(pdfium, open, cache, system, page, target, content)?
    else {
        return Ok(Vec::new());
    };
    // The source snapshot is the current revision's bytes, so it is the undo snapshot.
    let before = open.source_cache.take().expect("still cached").bytes;
    open.doc = candidate;
    record_edit(open, before);
    Ok(notices)
}

/// The verified candidate document and its notices, or `None` when nothing changes.
pub(super) fn prepare(
    pdfium: &'static Pdfium,
    open: &OpenDoc,
    cache: &SourceCache,
    system: &dyn SystemFontSource,
    page: u32,
    target: &Target,
    content: &serde_json::Value,
) -> CoreResult<Option<(PdfDocument<'static>, Vec<FontNotice>)>> {
    let original = open
        .doc
        .pages()
        .get(page as PdfPageIndex)
        .map_err(pdfium_error)?;
    let edit = plan_edit(cache, &original, page, target, open.revision, content)?;
    let new_box = matches!(target, Target::NewBox(_));
    if (new_box
        && !edit
            .parsed
            .paragraphs
            .iter()
            .flat_map(|p| &p.runs)
            .any(|r| r.text.chars().any(|c| !c.is_whitespace())))
        || (!new_box && edit.framed.is_none() && edit.parsed == edit.target.content)
    {
        return Ok(None);
    }
    if let Target::Block { id: block, .. } = target {
        if edit.underline_objects.is_empty() && edit.framed.is_none() {
            if let Some(text) = slot_replacement(&edit.target.content, &edit.parsed) {
                if let Ok(candidate) =
                    prepare_replacement(pdfium, open, cache, page, &Selection::Block(*block), &text)
                {
                    return Ok(Some((candidate, Vec::new())));
                }
            }
        }
    }
    let source = &edit.source;
    let mut set = edit.resolve_fonts(system)?;
    let prepare_candidate = |set: &FontSet| -> CoreResult<Candidate> {
        let result = edit.layout(set);
        if result.exceeds_page {
            return Err(refused("the text does not fit on the page"));
        }

        let mut doc = cache.doc.clone();
        let visible = result
            .placed
            .iter()
            .any(|placed| placed.text.chars().any(|ch| !ch.is_whitespace()));
        let emitted = if visible {
            let fonts = write_fonts(&mut doc, source, &set.0, &result)?;
            let missing: BTreeSet<_> = emitted_runs(&result.placed)
                .filter(|(placed, text)| !fonts[placed.font].missing(text).is_empty())
                .map(|(placed, _)| placed.font)
                .collect();
            if !missing.is_empty() {
                return Ok(Candidate::RetryFonts(missing));
            }
            Some(emit_block(
                &result.placed,
                &fonts,
                edit.frame,
                open.next_state as i64,
            ))
        } else {
            None
        };
        let first_object =
            if let Some(section) = editor_section_patch(source, &edit.shows, emitted.as_deref()) {
                apply_patches(&mut doc, source, &[section], None)?;
                edit.first_object
            } else {
                let patches = blank_shows(source, &edit.shows)?;
                apply_patches(&mut doc, source, &patches, emitted.as_deref())?;
                None
            };
        check_integrity(&cache.doc, &doc, page)?;

        let mut bytes = Vec::new();
        doc.save_to(&mut bytes)
            .map_err(|error| CoreError::Io(error.to_string()))?;
        let candidate = open.reload(pdfium, bytes)?;
        let edited = candidate
            .pages()
            .get(page as PdfPageIndex)
            .map_err(pdfium_error)?;
        #[cfg(feature = "test-hooks")]
        open.text_edit_hooks.begin_verification()?;
        let mut read_back = verify_written_objects(&edited, &result, first_object)?;
        if !read_back.incorrect_text.is_empty() {
            // PDFium can suppress duplicate glyphs when neighboring text overlaps exactly,
            // even when extracting from a single object. Check the same stream and resources
            // in isolation before rejecting the candidate.
            let emission = emitted.ok_or(CoreError::TextReadBack)?;
            if doc.max_id == u32::MAX {
                return Err(CoreError::TextReadBack);
            }
            let stream = doc.add_object(Stream::new(Dictionary::new(), emission));
            doc.get_dictionary_mut(source.page_id)
                .map_err(|error| CoreError::Io(error.to_string()))?
                .set("Contents", stream);
            let mut bytes = Vec::new();
            doc.save_to(&mut bytes)
                .map_err(|error| CoreError::Io(error.to_string()))?;
            let isolated = open.reload(pdfium, bytes)?;
            let page = isolated
                .pages()
                .get(page as PdfPageIndex)
                .map_err(pdfium_error)?;
            let checked = verify_written_objects(&page, &result, None)?;
            read_back.incorrect_text = checked.incorrect_text;
        }
        read_back
            .incorrect_bounds
            .append(&mut read_back.incorrect_text);
        #[cfg(feature = "test-hooks")]
        if open.text_edit_hooks.take_read_back_failure() {
            read_back
                .incorrect_bounds
                .extend(emitted_runs(&result.placed).map(|(placed, _)| placed.font));
        }
        if !read_back.incorrect_bounds.is_empty() {
            return Ok(Candidate::RetryFonts(read_back.incorrect_bounds));
        }
        let mut old_bounds = if new_box {
            Vec::new()
        } else {
            vec![edit.target.rect]
        };
        for &index in &edit.underline_objects {
            let object = original.objects().get(index).map_err(pdfium_error)?;
            if object.as_path_object().is_none() {
                return Err(CoreError::TextReadBack);
            }
            old_bounds.push(object_rect(&object, edit.frame)?);
        }
        verify_appearance(&original, &edited, &old_bounds, &read_back.bounds)?;
        drop(edited);

        Ok(Candidate::Verified(candidate))
    };
    let candidate = match prepare_candidate(&set)? {
        Candidate::Verified(candidate) => candidate,
        Candidate::RetryFonts(fonts) => {
            let original: Vec<_> = fonts
                .into_iter()
                .filter(|&index| matches!(set.0[index].tier, Tier::Original(_)))
                .collect();
            if original.is_empty() {
                return Err(CoreError::TextReadBack);
            }
            for index in original {
                set.0[index] = edit.resolve_font(system, index, true)?;
            }
            match prepare_candidate(&set)? {
                Candidate::Verified(candidate) => candidate,
                Candidate::RetryFonts(_) => return Err(CoreError::TextReadBack),
            }
        }
    };

    Ok(Some((candidate, font_notices(&set))))
}

/// Adds new drawing on top of `page` as one undoable edit, through the same snapshot and
/// verification as a text box. `draw` adds its objects to a copy of the revision's snapshot
/// (`page_id` is the page's object there) and returns the instructions to append; they run after
/// the page's own content, which is closed in a `q`/`Q` pair of its own. The candidate must keep
/// every other page as it was, keep every object of `page`, and change no pixel of `page` outside
/// `rect` (displayed points). Every refusal happens before `open` changes.
pub(crate) fn commit_drawing(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
    rect: RectPt,
    draw: impl FnOnce(&mut Document, ObjectId) -> CoreResult<Vec<u8>>,
) -> CoreResult<()> {
    load_snapshot(open, page, revision)?;
    let original = open
        .doc
        .pages()
        .get(page as PdfPageIndex)
        .map_err(pdfium_error)?;
    let cache = open
        .source_cache
        .as_ref()
        .expect("source() filled the cache");
    let source = index_page(&cache.doc, page)?;
    let mut doc = cache.doc.clone();
    let append = draw(&mut doc, source.page_id)?;
    apply_patches(&mut doc, &source, &[], Some(&append))?;
    check_integrity(&cache.doc, &doc, page)?;

    let mut bytes = Vec::new();
    doc.save_to(&mut bytes)
        .map_err(|error| CoreError::Io(error.to_string()))?;
    let candidate = open.reload(pdfium, bytes)?;
    if candidate.pages().len() != open.doc.pages().len() {
        return Err(CoreError::TextReadBack);
    }
    let before_counts = object_counts(&open.doc, page)?;
    let after_counts = object_counts(&candidate, page)?;
    if before_counts
        .iter()
        .any(|(kind, count)| after_counts.get(kind).is_none_or(|after| after < count))
        || after_counts.values().sum::<usize>() <= before_counts.values().sum::<usize>()
    {
        return Err(refused(
            "The page could not be changed without risking its other content, so it was left as it is.",
        ));
    }
    {
        let edited = candidate
            .pages()
            .get(page as PdfPageIndex)
            .map_err(pdfium_error)?;
        verify_drawing_appearance(&original, &edited, &[], &[rect])?;
    }
    drop(original);
    // The source snapshot is the current revision's bytes, so it is the undo snapshot.
    let before = open.source_cache.take().expect("still cached").bytes;
    open.doc = candidate;
    record_edit(open, before);
    Ok(())
}

/// Applies `edit` to a copy of the current page snapshot (annotations and other changes that
/// draw nothing into the page's own content), reloads it, and keeps it only if every other page
/// is unchanged, the page keeps every drawn object, and no pixel of `page` changes outside
/// the rectangles in `bounds` (displayed points, padded by the caller). Every refusal happens
/// before `open` changes; success records one undo step.
pub(crate) fn commit_annotation_edit(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
    bounds: &[RectPt],
    edit: impl FnOnce(&mut Document, ObjectId) -> CoreResult<()>,
) -> CoreResult<()> {
    load_snapshot(open, page, revision)?;
    let original = open
        .doc
        .pages()
        .get(page as PdfPageIndex)
        .map_err(pdfium_error)?;
    let cache = open
        .source_cache
        .as_ref()
        .expect("source() filled the cache");
    let page_id = cache
        .doc
        .page_iter()
        .nth(page as usize)
        .ok_or_else(|| refused("The document snapshot has no matching page"))?;
    let mut doc = cache.doc.clone();
    edit(&mut doc, page_id)?;
    check_integrity(&cache.doc, &doc, page)?;

    let mut bytes = Vec::new();
    doc.save_to(&mut bytes)
        .map_err(|error| CoreError::Io(error.to_string()))?;
    let candidate = open.reload(pdfium, bytes)?;
    if candidate.pages().len() != open.doc.pages().len()
        || object_counts(&open.doc, page)? != object_counts(&candidate, page)?
    {
        return Err(refused(
            "The page could not be changed without risking its other content, so it was left as it is.",
        ));
    }
    {
        let edited = candidate
            .pages()
            .get(page as PdfPageIndex)
            .map_err(pdfium_error)?;
        verify_drawing_appearance(&original, &edited, &[], bounds)?;
    }
    drop(original);
    let before = open.source_cache.take().expect("still cached").bytes;
    open.doc = candidate;
    record_edit(open, before);
    Ok(())
}

pub(crate) fn check_revision_page(open: &OpenDoc, page: u32, revision: u64) -> CoreResult<()> {
    if revision != open.revision {
        return Err(CoreError::Stale);
    }
    let count = open.doc.pages().len() as u32;
    if page >= count {
        return Err(CoreError::PageOutOfRange { page, count });
    }
    Ok(())
}

fn load_snapshot(open: &mut OpenDoc, page: u32, revision: u64) -> CoreResult<()> {
    check_revision_page(open, page, revision)?;
    open.source()?;
    Ok(())
}

pub(crate) fn preview_text_block(
    open: &mut OpenDoc,
    system: &dyn SystemFontSource,
    page: u32,
    block: u32,
    revision: u64,
    content: &serde_json::Value,
    frame: Option<RectPt>,
) -> CoreResult<LayoutPreview> {
    preview_target(
        open,
        system,
        page,
        &Target::Block { id: block, frame },
        revision,
        content,
    )
}

pub(crate) fn preview_text_box(
    open: &mut OpenDoc,
    system: &dyn SystemFontSource,
    page: u32,
    rect: RectPt,
    revision: u64,
    content: &serde_json::Value,
) -> CoreResult<LayoutPreview> {
    check_box_request(open, page, revision, rect)?;
    preview_target(open, system, page, &Target::NewBox(rect), revision, content)
}

fn preview_target(
    open: &mut OpenDoc,
    system: &dyn SystemFontSource,
    page: u32,
    target: &Target,
    revision: u64,
    content: &serde_json::Value,
) -> CoreResult<LayoutPreview> {
    load_snapshot(open, page, revision)?;
    let cache = open
        .source_cache
        .as_ref()
        .expect("source() filled the cache");
    let original = open
        .doc
        .pages()
        .get(page as PdfPageIndex)
        .map_err(pdfium_error)?;
    let edit = plan_edit(cache, &original, page, target, revision, content)?;
    let fonts = edit.resolve_fonts(system)?;
    let result = edit.layout(&fonts);
    let mut overlaps: Vec<_> = edit
        .other_blocks
        .into_iter()
        .filter(|rect| intersects(*rect, result.rect))
        .collect();
    for (index, object) in original.objects().iter().enumerate() {
        if object.as_text_object().is_some() || edit.underline_objects.contains(&index) {
            continue;
        }
        let rect = object_rect(&object, edit.frame)?;
        if (matches!(target, Target::NewBox(_)) || !intersects(rect, edit.target.rect))
            && intersects(rect, result.rect)
        {
            overlaps.push(rect);
        }
    }
    let line_height = edit.target.line_height_pt;
    let (frame_height, first_line_ink) = match target {
        Target::NewBox(rect) => (Some(rect.h), line_height),
        Target::Block { .. } => (
            edit.framed.map(|frame| frame.h),
            (edit.target.rect.h - edit.line_count.saturating_sub(1) as f32 * line_height).max(0.0),
        ),
    };
    let overflows_frame = frame_height
        .is_some_and(|height| text_outgrows(height, &result, line_height, first_line_ink));
    Ok(LayoutPreview {
        rect: result.rect,
        overlaps,
        exceeds_page: result.exceeds_page,
        overflows_frame,
        notices: font_notices(&fonts),
    })
}

fn object_rect(object: &PdfPageObject, frame: PageFrame) -> CoreResult<RectPt> {
    Ok(frame.to_displayed_rect(&object.bounds().map_err(pdfium_error)?.to_rect()))
}

fn intersects(a: RectPt, b: RectPt) -> bool {
    a.w > 0.0
        && a.h > 0.0
        && b.w > 0.0
        && b.h > 0.0
        && a.x < b.x + b.w
        && b.x < a.x + a.w
        && a.y < b.y + b.h
        && b.y < a.y + a.h
}

type SourceStyles = Vec<(usize, String, bool, bool)>;

struct EditLayout {
    source: PageSource,
    frame: PageFrame,
    target: TextBlock,
    other_blocks: Vec<RectPt>,
    /// The clamped user frame when it differs from the detected block's rect.
    framed: Option<RectPt>,
    parsed: BlockContent,
    line_count: usize,
    first_size: f32,
    shows: Vec<usize>,
    first_object: Option<usize>,
    underline_objects: Vec<usize>,
    source_styles: SourceStyles,
    requests: Vec<FontRequest>,
    font_of: Vec<Vec<usize>>,
}

impl EditLayout {
    fn resolve_font(
        &self,
        system: &dyn SystemFontSource,
        index: usize,
        exclude_original: bool,
    ) -> CoreResult<ResolvedFont> {
        let request = &self.requests[index];
        let font = resolve(
            request,
            &self.source,
            &self.source_styles,
            system,
            exclude_original,
        );
        let missing: String = request
            .chars
            .iter()
            .filter(|ch| !font.widths_em.contains_key(ch))
            .collect();
        if missing.is_empty() {
            Ok(font)
        } else {
            Err(refused(&format!("{} cannot draw {missing:?}", font.family)))
        }
    }

    fn resolve_fonts(&self, system: &dyn SystemFontSource) -> CoreResult<FontSet> {
        (0..self.requests.len())
            .map(|index| self.resolve_font(system, index, false))
            .collect::<CoreResult<_>>()
            .map(FontSet)
    }

    fn layout(&self, fonts: &FontSet) -> LayoutResult {
        lay_out(
            &self.parsed,
            &self.font_of,
            fonts,
            &self.target,
            self.line_count,
            self.frame,
            &self.source,
            &self.shows,
            self.first_size,
            self.framed,
        )
    }
}

fn plan_edit(
    cache: &SourceCache,
    original: &PdfPage,
    page: u32,
    target: &Target,
    revision: u64,
    content: &serde_json::Value,
) -> CoreResult<EditLayout> {
    if let Target::NewBox(rect) = target {
        return plan_box(cache, original, page, *rect, revision, content);
    }
    let Target::Block {
        id: block,
        frame: requested,
    } = target
    else {
        unreachable!()
    };
    let source = index_page(&cache.doc, page)?;
    let frame = PageFrame::of(original)?;
    let Detection {
        runs,
        groups,
        mut blocks,
        ..
    } = detect(original, page, revision, Some(&source))?;
    let target_index = *block as usize;
    if target_index >= blocks.len() {
        return Err(refused("no such text block"));
    }
    let target = blocks.remove(target_index);
    let cannot_edit = || refused("this block can't be edited in place");
    if target.reasons.contains(&ComplexReason::DuplicatedText) {
        // Refused before anything is written: blanking only the copy the block maps to would
        // leave the other copies visible under the new text.
        return Err(refused(DUPLICATED_TEXT_REFUSAL));
    }
    if !target.editable {
        return Err(cannot_edit());
    }
    let group = &groups[target_index];
    let block_runs: Vec<_> = group.run_indices().map(|index| &runs[index]).collect();
    let first_style = &target
        .content
        .paragraphs
        .iter()
        .find_map(|paragraph| paragraph.runs.first())
        .ok_or_else(cannot_edit)?
        .style;
    let mut parsed = parse_doc(content, first_style)?;
    for paragraph in &mut parsed.paragraphs {
        if marker_text(&paragraph.kind).is_some() && paragraph.runs.is_empty() {
            paragraph.runs.push(Run {
                text: String::new(),
                style: first_style.clone(),
            });
        }
    }
    let shows = shows_for_runs(&source, &block_runs).map_err(|_| cannot_edit())?;
    let source_styles = block_runs
        .iter()
        .zip(&shows)
        .map(|(run, &show)| {
            let style = &run.run.style;
            (
                source.shows[show].font,
                style.family.clone(),
                style.bold,
                style.italic,
            )
        })
        .collect();
    let first_object = block_runs.iter().map(|run| run.object_index).min();
    let underline_objects = block_runs
        .iter()
        .zip(&shows)
        .filter(|(_, show)| source.shows[**show].editor_underline.is_some())
        .map(|(run, _)| run.object_index + 1)
        .collect();
    let (requests, font_of) = font_requests(&parsed);
    let first_size = first_style.size_pt;
    let framed = requested
        .map(|requested| clamp_frame(requested, &frame, target.line_height_pt))
        .filter(|clamped| !same_rect(*clamped, target.rect));
    Ok(EditLayout {
        source,
        frame,
        target,
        framed,
        other_blocks: blocks.into_iter().map(|block| block.rect).collect(),
        parsed,
        line_count: group.line_count(),
        first_size,
        shows,
        first_object,
        underline_objects,
        source_styles,
        requests,
        font_of,
    })
}

fn plan_box(
    cache: &SourceCache,
    original: &PdfPage,
    page: u32,
    rect: RectPt,
    revision: u64,
    content: &serde_json::Value,
) -> CoreResult<EditLayout> {
    let source = index_page(&cache.doc, page)?;
    let frame = PageFrame::of(original)?;
    let parsed = parse_doc(content, &box_default_style())?;
    let first_size = parsed
        .paragraphs
        .iter()
        .find_map(|p| p.runs.first())
        .map_or(12.0, |r| r.style.size_pt);
    let (requests, font_of) = font_requests(&parsed);
    let other_blocks = detect(original, page, revision, Some(&source))?
        .blocks
        .into_iter()
        .map(|b| b.rect)
        .collect();
    Ok(EditLayout {
        source,
        frame,
        target: TextBlock {
            id: u32::MAX,
            page,
            revision,
            rect,
            confidence: 1.0,
            editable: true,
            reasons: Vec::new(),
            content: BlockContent {
                paragraphs: Vec::new(),
            },
            // The same spacing the layout uses, so a small font fits a short box.
            line_height_pt: first_size * super::layout::DEFAULT_LINE_RATIO,
            replace_rect: None,
            scan_patch: None,
        },
        other_blocks,
        framed: None,
        parsed,
        line_count: 0,
        first_size,
        shows: Vec::new(),
        first_object: None,
        underline_objects: Vec::new(),
        source_styles: Vec::new(),
        requests,
        font_of,
    })
}

fn font_notices(set: &FontSet) -> Vec<FontNotice> {
    let mut notices = Vec::new();
    for notice in set.0.iter().filter_map(|font| font.notice.clone()) {
        if !notices.contains(&notice) {
            notices.push(notice);
        }
    }
    notices
}

enum Candidate {
    Verified(PdfDocument<'static>),
    RetryFonts(BTreeSet<usize>),
}

/// Match the original alignment and the style at each existing character slot.
fn slot_replacement(original: &BlockContent, updated: &BlockContent) -> Option<String> {
    if original.paragraphs.len() != updated.paragraphs.len()
        || !original
            .paragraphs
            .iter()
            .zip(&updated.paragraphs)
            .all(|(before, after)| {
                after.kind == ParaKind::Plain
                    && before.align == after.align
                    && before
                        .runs
                        .iter()
                        .flat_map(|run| run.text.chars().map(|_| &run.style))
                        .eq(after
                            .runs
                            .iter()
                            .flat_map(|run| run.text.chars().map(|_| &run.style)))
            })
    {
        return None;
    }
    let paragraphs: Vec<String> = updated
        .paragraphs
        .iter()
        .map(|paragraph| paragraph.runs.iter().map(|run| run.text.as_str()).collect())
        .collect();
    Some(paragraphs.join("\n"))
}

/// The font class a run's CSS stack ends in, else the one its family name suggests.
fn class_of(style: &RunStyle) -> FontClass {
    match style.css_family.rsplit(',').next().map(str::trim) {
        Some("monospace") => FontClass::Mono,
        Some("serif") => FontClass::Serif,
        Some("sans-serif") => FontClass::Sans,
        _ => fonts::classify(&style.family),
    }
}

fn marker_text(kind: &ParaKind) -> Option<String> {
    match kind {
        ParaKind::Bullet => Some("•".into()),
        ParaKind::Ordered { number } => Some(format!("{number}.")),
        _ => None,
    }
}

/// One request per distinct (family, bold, italic), and the request index of every run,
/// paragraph by paragraph.
fn font_requests(content: &BlockContent) -> (Vec<FontRequest>, Vec<Vec<usize>>) {
    let mut keys: Vec<(String, bool, bool)> = Vec::new();
    let mut texts: Vec<(FontClass, String)> = Vec::new();
    let mut font_of = Vec::new();
    for paragraph in &content.paragraphs {
        let mut fonts = Vec::new();
        for (run_index, run) in paragraph.runs.iter().enumerate() {
            let style = &run.style;
            let key = (style.family.clone(), style.bold, style.italic);
            let index = match keys.iter().position(|known| *known == key) {
                Some(index) => index,
                None => {
                    keys.push(key);
                    texts.push((class_of(style), String::new()));
                    keys.len() - 1
                }
            };
            if run_index == 0 {
                if let Some(marker) = marker_text(&paragraph.kind) {
                    texts[index].1.push_str(&marker);
                }
            }
            texts[index].1.push_str(&run.text);
            fonts.push(index);
        }
        font_of.push(fonts);
    }
    let requests = keys
        .into_iter()
        .zip(texts)
        .map(|((family, bold, italic), (class, text))| {
            FontRequest::new(&family, bold, italic, class, &text)
        })
        .collect();
    (requests, font_of)
}

/// `#rrggbb` as bytes; anything else is black.
fn rgb(color: &str) -> [u8; 3] {
    let channel = |index: usize| {
        color
            .strip_prefix('#')
            .and_then(|hex| hex.get(index..index + 2))
            .and_then(|hex| u8::from_str_radix(hex, 16).ok())
    };
    match (channel(0), channel(2), channel(4)) {
        (Some(r), Some(g), Some(b)) => [r, g, b],
        _ => [0, 0, 0],
    }
}

/// Lays the content out where the source text was: from the first show's pen origin (not the
/// ink box, which starts a side bearing to the right), with the first baseline where it was
/// and the right edge where the longest source line ended.
#[allow(clippy::too_many_arguments)]
fn lay_out(
    content: &BlockContent,
    font_of: &[Vec<usize>],
    set: &FontSet,
    target: &TextBlock,
    line_count: usize,
    frame: PageFrame,
    source: &PageSource,
    shows: &[usize],
    first_size: f32,
    framed: Option<RectPt>,
) -> LayoutResult {
    let paragraphs: Vec<LayoutParagraph> = content
        .paragraphs
        .iter()
        .zip(font_of)
        .map(|(paragraph, fonts)| {
            let mut styled = paragraph
                .runs
                .iter()
                .zip(fonts)
                .map(|(run, &font)| StyledRun {
                    text: run.text.clone(),
                    font,
                    size: run.style.size_pt,
                    color: rgb(&run.style.color),
                    underline: run.style.underline,
                });
            let marker = marker_text(&paragraph.kind).and_then(|text| {
                styled.clone().next().map(|run| StyledRun {
                    text,
                    underline: false,
                    ..run
                })
            });
            LayoutParagraph {
                align: paragraph.align,
                left_indent: if marker.is_some() {
                    (1.0 + f32::from(paragraph.indent)) * 1.5 * first_size
                } else {
                    0.0
                },
                level_offset: if marker.is_some() {
                    f32::from(paragraph.indent) * 1.5 * first_size
                } else {
                    0.0
                },
                marker,
                runs: styled.by_ref().collect(),
            }
        })
        .collect();
    let mut layout_box = layout_box_for(
        target,
        line_count,
        frame.displayed_width(),
        frame.displayed_height(),
    );
    let pens: Vec<_> = shows
        .iter()
        .filter_map(|&index| {
            let show = &source.shows[index];
            let position = show.position?;
            let (x, baseline) = frame.to_displayed_point(position.x, position.y);
            // The advance is in unscaled text space; the position's size is the effective one.
            let advance = show
                .advance
                .zip(show.text_scale)
                .map(|(advance, (size, _))| advance * position.size / size)
                .filter(|advance| advance.is_finite());
            Some((x, baseline, advance))
        })
        .collect();
    if let Some(user) = framed {
        // The frame is in the detected block's ink-rect coordinates: keep the offset between
        // the ink rect and the first line's pen so a pure move lands where the frame says.
        layout_box.grow = Grow::Fixed;
        let (dx, dy) = pens.first().map_or((0.0, 0.0), |&(x, baseline, _)| {
            let top = baseline
                - set.ascent(
                    font_of.iter().flatten().next().copied().unwrap_or(0),
                    first_size,
                );
            (x - target.rect.x, top - target.rect.y)
        });
        // The unframed layout is as wide as the first line's pen to the right-most advance,
        // a little wider than the ink rect. Keep that slack so an unchanged frame wraps as before.
        let ink_right = target.rect.x + target.rect.w;
        let slack = pens.first().map_or(0.0, |&(x, _, _)| {
            let right = pens
                .iter()
                .map(|&(x, _, advance)| advance.map_or(ink_right, |advance| x + advance))
                .fold(ink_right, f32::max);
            ((right - x) - target.rect.w).max(0.0)
        });
        // The pen can sit left of the ink and the ascent above it, so keep the box on the page.
        layout_box.x = (user.x + dx).max(0.0);
        layout_box.top = (user.y + dy).max(0.0);
        layout_box.width = user.w + slack + 0.05;
    } else if let Some(&(x, baseline, _)) = pens.first() {
        let ink_right = target.rect.x + target.rect.w;
        let right = pens
            .iter()
            .map(|&(x, _, advance)| advance.map_or(ink_right, |advance| x + advance))
            .fold(ink_right, f32::max);
        let first_font = font_of.iter().flatten().next().copied().unwrap_or(0);
        layout_box.x = x;
        layout_box.width = (right - x).max(0.0);
        layout_box.top = baseline - set.ascent(first_font, first_size);
    }
    layout(&paragraphs, &layout_box, set)
}

/// Whether the laid-out lines are taller than a frame of `frame_height`. It counts lines
/// instead of comparing line boxes with the frame, because a frame is in ink-rect coordinates
/// and a line box is a little taller than the ink it holds. The first line's ink height is
/// `first_line_ink`; each further line adds one `line_height`.
fn text_outgrows(
    frame_height: f32,
    result: &LayoutResult,
    line_height: f32,
    first_line_ink: f32,
) -> bool {
    if !(line_height.is_finite() && line_height > 0.0) {
        return false;
    }
    let baselines = result.placed.iter().map(|placed| placed.baseline);
    let first = baselines.clone().fold(f32::INFINITY, f32::min);
    let last = baselines.fold(f32::NEG_INFINITY, f32::max);
    if !first.is_finite() || !last.is_finite() {
        return false;
    }
    let extra_lines = ((last - first) / line_height).round();
    extra_lines * line_height + first_line_ink > frame_height + 0.25 * line_height
}

const MIN_FRAME_WIDTH_PT: f32 = 24.0;

fn same_rect(a: RectPt, b: RectPt) -> bool {
    [(a.x, b.x), (a.y, b.y), (a.w, b.w), (a.h, b.h)]
        .iter()
        .all(|(p, q)| (p - q).abs() <= 0.01)
}

/// Keeps a requested frame on the page and at least one glyph wide and one line high.
fn clamp_frame(frame: RectPt, page: &PageFrame, line_height: f32) -> RectPt {
    let (pw, ph) = (page.displayed_width(), page.displayed_height());
    let finite = |v: f32, fallback: f32| if v.is_finite() { v } else { fallback };
    let w = finite(frame.w, MIN_FRAME_WIDTH_PT).clamp(MIN_FRAME_WIDTH_PT.min(pw), pw);
    let h = finite(frame.h, line_height).clamp(line_height.min(ph), ph);
    RectPt {
        x: finite(frame.x, 0.0).clamp(0.0, pw - w),
        y: finite(frame.y, 0.0).clamp(0.0, ph - h),
        w,
        h,
    }
}

/// The page's fonts for every resolved font, embedding the system and bundled ones the layout
/// places, each as a subset of exactly the characters it draws.
fn write_fonts(
    doc: &mut Document,
    source: &PageSource,
    resolved: &[ResolvedFont],
    result: &LayoutResult,
) -> CoreResult<Vec<WriteFont>> {
    let mut chars: Vec<Option<BTreeSet<char>>> = vec![None; resolved.len()];
    for placed in &result.placed {
        chars[placed.font]
            .get_or_insert_with(BTreeSet::new)
            .extend(placed.text.chars().filter(|ch| !ch.is_whitespace()));
    }
    resolved
        .iter()
        .zip(chars)
        .map(|(font, chars)| {
            let unused = || WriteFont {
                resource: Vec::new(),
                encoder: Encoder::TwoByte(HashMap::new()),
                space_glyph: false,
                space_em: font.space_em,
            };
            let Some(chars) = chars else {
                return Ok(unused());
            };
            Ok(match &font.tier {
                Tier::Original(index) => {
                    let page_font = &source.fonts[*index];
                    let encoder = match &page_font.kind {
                        SourceFontKind::Simple { codes, .. } => Encoder::OneByte(codes.clone()),
                        SourceFontKind::Identity { codes, .. } => Encoder::TwoByte(codes.clone()),
                        SourceFontKind::Type3 | SourceFontKind::Unsupported(_) => {
                            return Err(CoreError::Pdfium("text could not be encoded".into()))
                        }
                    };
                    WriteFont {
                        resource: page_font.resource.clone(),
                        encoder,
                        space_glyph: font.space_code,
                        space_em: font.space_em,
                    }
                }
                Tier::System(face) | Tier::Bundled(face) => {
                    let embedded = embed_subset(doc, source.page_id, face, &chars)?;
                    WriteFont {
                        resource: embedded.resource,
                        space_glyph: font.space_code && embedded.codes.contains_key(&' '),
                        encoder: Encoder::TwoByte(embedded.codes),
                        space_em: font.space_em,
                    }
                }
            })
        })
        .collect()
}

/// The effective `/Resources` entry of a page, inherited through the page tree.
fn page_resources(doc: &Document, page: ObjectId) -> Option<&Object> {
    let mut node = doc.get_dictionary(page).ok()?;
    for _ in 0..64 {
        if let Ok(resources) = node.get(b"Resources") {
            return Some(resources);
        }
        let parent = node.get(b"Parent").ok()?.as_reference().ok()?;
        node = doc.get_dictionary(parent).ok()?;
    }
    None
}

/// Deep equality of an object in two versions of one document, following references by id.
fn same_object(
    before: &Document,
    after: &Document,
    a: &Object,
    b: &Object,
    seen: &mut HashSet<ObjectId>,
) -> bool {
    match (a, b) {
        (Object::Reference(x), Object::Reference(y)) => {
            x == y
                && (!seen.insert(*x)
                    || match (before.objects.get(x), after.objects.get(y)) {
                        (Some(a), Some(b)) => same_object(before, after, a, b, seen),
                        (None, None) => true,
                        _ => false,
                    })
        }
        (Object::Array(x), Object::Array(y)) => {
            x.len() == y.len()
                && x.iter()
                    .zip(y)
                    .all(|(a, b)| same_object(before, after, a, b, seen))
        }
        (Object::Dictionary(x), Object::Dictionary(y)) => {
            same_dictionary(before, after, x, y, seen)
        }
        (Object::Stream(x), Object::Stream(y)) => {
            x.content == y.content && same_dictionary(before, after, &x.dict, &y.dict, seen)
        }
        _ => a == b,
    }
}

fn same_dictionary(
    before: &Document,
    after: &Document,
    x: &lopdf::Dictionary,
    y: &lopdf::Dictionary,
    seen: &mut HashSet<ObjectId>,
) -> bool {
    x.len() == y.len()
        && x.iter().all(|(key, a)| {
            y.get(key)
                .is_ok_and(|b| same_object(before, after, a, b, seen))
        })
}

fn field_count(doc: &Document) -> Option<usize> {
    let form = doc.catalog().ok()?.get_deref(b"AcroForm", doc).ok()?;
    let fields = form.as_dict().ok()?.get_deref(b"Fields", doc).ok()?;
    fields.as_array().ok().map(Vec::len)
}

/// Every other page's decoded content and resources, and the form's field count, are as they
/// were in the source snapshot.
pub(crate) fn check_integrity(before: &Document, after: &Document, page: u32) -> CoreResult<()> {
    check_integrity_pages(before, after, &[page])
}

pub(super) fn check_integrity_pages(
    before: &Document,
    after: &Document,
    changed: &[u32],
) -> CoreResult<()> {
    let outside = || CoreError::Pdfium("the edit would change content outside the block".into());
    let pages: Vec<ObjectId> = before.page_iter().collect();
    if after.page_iter().collect::<Vec<_>>() != pages {
        return Err(outside());
    }
    let mut seen = HashSet::new();
    for (index, &id) in pages.iter().enumerate() {
        if changed.contains(&(index as u32)) {
            continue;
        }
        let content = |doc: &Document| doc.get_page_content_with_limit(id, MAX_STREAM_BYTES).ok();
        let resources_equal = match (page_resources(before, id), page_resources(after, id)) {
            (Some(a), Some(b)) => same_object(before, after, a, b, &mut seen),
            (None, None) => true,
            _ => false,
        };
        if content(before) != content(after) || !resources_equal {
            return Err(outside());
        }
    }
    if field_count(before) != field_count(after) {
        return Err(outside());
    }
    Ok(())
}

/// NFC with runs of whitespace collapsed to one space.
/// Compare read-back text in NFC with whitespace collapsed. PDFium extracts a Latin
/// presentation-form ligature glyph (U+FB00..=U+FB06, e.g. "\u{FB01}") as its letters, so
/// those few characters alone are compared by their compatibility decomposition.
fn normalised(text: &str) -> String {
    text.chars()
        .flat_map(|ch| {
            let ligature = ('\u{FB00}'..='\u{FB06}').contains(&ch);
            let folded: Vec<char> = if ligature {
                std::iter::once(ch).nfkc().collect()
            } else {
                vec![ch]
            };
            folded
        })
        .nfc()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn within(inner: RectPt, outer: RectPt, tolerance: f32) -> bool {
    inner.x >= outer.x - tolerance
        && inner.y >= outer.y - tolerance
        && inner.x + inner.w <= outer.x + outer.w + tolerance
        && inner.y + inner.h <= outer.y + outer.h + tolerance
}

struct ReadBack {
    bounds: Vec<RectPt>,
    incorrect_text: BTreeSet<usize>,
    incorrect_bounds: BTreeSet<usize>,
}

/// Validate only the emitted objects, in the order they were appended.
fn verify_written_objects(
    edited: &PdfPage,
    layout: &LayoutResult,
    first_object: Option<usize>,
) -> CoreResult<ReadBack> {
    let shows: Vec<_> = emitted_runs(&layout.placed).collect();
    let mut bounds = Vec::new();
    let mut incorrect_text = BTreeSet::new();
    let mut incorrect_bounds = BTreeSet::new();
    if !shows.is_empty() {
        let frame = PageFrame::of(edited)?;
        let text = edited.text().map_err(pdfium_error)?;
        let objects = edited.objects();
        // A new block is at the tail. For a replaced marked section, use the
        // old section's first object index. Each visible run has one text object.
        let object_count: usize = shows
            .iter()
            .map(|(run, _)| 1 + usize::from(run.underline.is_some()))
            .sum();
        let last_start = objects
            .len()
            .checked_sub(object_count)
            .ok_or(CoreError::TextReadBack)?;
        let first = first_object.unwrap_or(last_start);
        if first > last_start {
            return Err(CoreError::TextReadBack);
        }
        let mut index = first;
        for (expected, value) in shows {
            let object = objects.get(index).map_err(pdfium_error)?;
            let run = object.as_text_object().ok_or(CoreError::TextReadBack)?;
            let matrix = run.matrix().map_err(pdfium_error)?;
            let (x, y) = frame.to_displayed_point(matrix.e(), matrix.f());
            let rect = frame.to_displayed_rect(&run.bounds().map_err(pdfium_error)?.to_rect());
            if (x - expected.x).abs() > READ_BACK_TOLERANCE_PT
                || (y - expected.baseline).abs() > READ_BACK_TOLERANCE_PT
            {
                return Err(CoreError::TextReadBack);
            }
            if !within(rect, layout.rect, READ_BACK_TOLERANCE_PT) {
                incorrect_bounds.insert(expected.font);
            }
            if normalised(&text.for_object(run)) != normalised(value) {
                incorrect_text.insert(expected.font);
            }
            bounds.push(rect);
            index += 1;
            if expected.underline.is_some() {
                let underline = objects.get(index).map_err(pdfium_error)?;
                if underline.as_path_object().is_none() {
                    return Err(CoreError::TextReadBack);
                }
                let rect = object_rect(&underline, frame)?;
                if !within(rect, layout.rect, READ_BACK_TOLERANCE_PT) {
                    return Err(CoreError::TextReadBack);
                }
                bounds.push(rect);
                index += 1;
            }
        }
        bounds.push(layout.rect);
    }
    Ok(ReadBack {
        bounds,
        incorrect_text,
        incorrect_bounds,
    })
}

#[cfg(test)]
mod tests {
    use super::normalised;
    use super::replacement_box;
    use crate::RectPt;

    #[test]
    fn read_back_folds_only_latin_ligatures() {
        assert_eq!(normalised("\u{FB01}x  \u{FB00}"), normalised("fix ff"));
        assert_eq!(normalised("и\u{306}"), normalised("й"));
        assert_ne!(normalised("x\u{B2}"), normalised("x2"));
        assert_ne!(normalised("X"), normalised("Z"));
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> RectPt {
        RectPt { x, y, w, h }
    }

    #[test]
    fn a_single_line_replacement_may_use_the_room_to_the_page_margin() {
        let target = rect(91.0, 86.0, 174.0, 10.0);
        let wide = replacement_box(target, 1, &[], 595.0);
        assert_eq!((wide.x, wide.y, wide.h), (91.0, 86.0, 10.0));
        assert_eq!(wide.x + wide.w, 595.0 - 36.0);
    }

    #[test]
    fn a_neighbour_on_the_same_row_limits_the_width() {
        let target = rect(91.0, 86.0, 54.0, 10.0);
        let beside = rect(300.0, 84.0, 80.0, 12.0);
        let boxed = replacement_box(target, 1, &[beside], 595.0);
        assert_eq!(boxed.x + boxed.w, 300.0 - 6.0);
    }

    #[test]
    fn neighbours_above_below_or_to_the_left_do_not_limit_it() {
        let target = rect(200.0, 100.0, 60.0, 10.0);
        let others = [
            rect(300.0, 130.0, 50.0, 10.0), // below
            rect(300.0, 70.0, 50.0, 10.0),  // above
            rect(40.0, 100.0, 50.0, 10.0),  // left
        ];
        assert_eq!(
            replacement_box(target, 1, &others, 595.0).x
                + replacement_box(target, 1, &others, 595.0).w,
            595.0 - 36.0
        );
    }

    #[test]
    fn a_paragraph_keeps_its_column_width() {
        let target = rect(91.0, 265.0, 447.0, 51.0);
        assert_eq!(replacement_box(target, 4, &[], 595.0), target);
    }

    #[test]
    fn the_box_is_never_narrower_than_the_block_it_replaces() {
        let target = rect(91.0, 86.0, 174.0, 10.0);
        let crowding = rect(200.0, 86.0, 80.0, 10.0); // closer than the block's own right edge
        assert_eq!(replacement_box(target, 1, &[crowding], 595.0), target);
        assert_eq!(replacement_box(target, 1, &[], f32::NAN), target);
    }
}
