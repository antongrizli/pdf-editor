//! The edit pipeline (spec §7.8, §7.9): every content change snapshots the
//! document first so it can be undone. Runs on the worker thread only.

use std::path::PathBuf;

use pdfium_render::prelude::*;

use crate::document::{open_document, OpenDoc};
use crate::error::{CoreError, CoreResult};
use crate::history::Snapshot;
use crate::pages;
use crate::save::serialize;
use crate::text::{commit, replace, FontNotice};

/// A content-changing operation.
pub(crate) enum EditOp {
    ReplaceText {
        page: u32,
        revision: u64,
        selection: replace::Selection,
        replacement: String,
    },
    /// Replaces a detected block with a ProseMirror document (spec §7.5).
    EditText {
        page: u32,
        block: u32,
        revision: u64,
        content: serde_json::Value,
        frame: Option<crate::RectPt>,
    },
    /// Replaces a block the in-place writer cannot map, through PDFium (see
    /// `commit::replace_unmapped_block`).
    ReplaceUnmapped {
        page: u32,
        block: u32,
        revision: u64,
        content: serde_json::Value,
        frame: Option<crate::RectPt>,
    },
    InsertText {
        page: u32,
        rect: crate::RectPt,
        revision: u64,
        content: serde_json::Value,
    },
    /// Draws a signature image on a page (see `stamp::place_signature`).
    PlaceSignature {
        page: u32,
        rect: crate::RectPt,
        revision: u64,
        png: Vec<u8>,
    },
    /// Adds a highlight, underline or strikethrough annotation (see `markup::add_markup`).
    AddMarkup {
        page: u32,
        revision: u64,
        spec: crate::MarkupSpec,
    },
    /// Moves, resizes or deletes an added image (see `images::revise_image`).
    ReviseImage {
        page: u32,
        revision: u64,
        id: String,
        rect: Option<crate::RectPt>,
    },
    /// Moves, resizes or deletes an isolated existing object (see `images::revise_foreign_object`).
    ReviseForeignObject {
        page: u32,
        revision: u64,
        id: String,
        change: crate::ForeignObjectChange,
    },
    /// Swaps an added image's picture (see `images::replace_image`).
    ReplaceImage {
        page: u32,
        revision: u64,
        id: String,
        bytes: Vec<u8>,
    },
    /// Swaps an existing image's picture (see `images::replace_foreign_image`).
    ReplaceForeignImage {
        page: u32,
        revision: u64,
        id: String,
        bytes: Vec<u8>,
    },
    /// Draws an image as page content (see `images::place_image`).
    PlaceImage {
        page: u32,
        rect: crate::RectPt,
        revision: u64,
        bytes: Vec<u8>,
    },
    /// Fills a form field (see `forms::set_field_value`).
    SetFieldValue {
        page: u32,
        revision: u64,
        patch: crate::FieldPatch,
    },
    /// Adds a shape (see `markup::add_shape`).
    AddShape {
        page: u32,
        revision: u64,
        spec: crate::ShapeSpec,
    },
    /// Adds a freehand drawing (see `markup::add_ink`).
    AddInk {
        page: u32,
        revision: u64,
        spec: crate::InkSpec,
    },
    /// Adds a free-text box (see `markup::add_free_text`).
    AddFreeText {
        page: u32,
        revision: u64,
        spec: crate::FreeTextSpec,
    },
    /// Adds a sticky note (see `markup::add_note`).
    AddNote {
        page: u32,
        revision: u64,
        spec: crate::NoteSpec,
    },
    /// Changes an annotation this editor made (see `markup::update_annotation`).
    UpdateAnnotation {
        page: u32,
        revision: u64,
        id: u32,
        patch: crate::AnnotationPatch,
    },
    /// Deletes an annotation with its popup and replies (see `markup::delete_annotation`).
    DeleteAnnotation {
        page: u32,
        revision: u64,
        id: u32,
    },
    Delete {
        pages: Vec<u32>,
    },
    Rotate {
        pages: Vec<u32>,
        quarter_turns: i32,
    },
    Move {
        pages: Vec<u32>,
        to: u32,
    },
    InsertBlank {
        at: u32,
        width_pt: f32,
        height_pt: f32,
    },
    InsertFromFile {
        at: u32,
        source: PathBuf,
        password: Option<String>,
    },
}

impl EditOp {
    /// Loads any outside input the op needs. Runs before the snapshot and before
    /// the document is touched, so its errors leave everything unchanged.
    fn prepare(&self, pdfium: &'static Pdfium) -> CoreResult<Option<OpenDoc>> {
        match self {
            EditOp::InsertFromFile {
                source, password, ..
            } => open_document(pdfium, source, password.as_deref()).map(Some),
            _ => Ok(None),
        }
    }

    /// `source` is what [`EditOp::prepare`] returned; it is dropped on return.
    fn run(&self, open: &mut OpenDoc, source: Option<OpenDoc>) -> CoreResult<()> {
        match self {
            EditOp::ReplaceText { .. }
            | EditOp::EditText { .. }
            | EditOp::ReplaceUnmapped { .. }
            | EditOp::InsertText { .. }
            | EditOp::PlaceSignature { .. }
            | EditOp::AddMarkup { .. }
            | EditOp::DeleteAnnotation { .. }
            | EditOp::UpdateAnnotation { .. }
            | EditOp::AddNote { .. }
            | EditOp::AddFreeText { .. }
            | EditOp::AddInk { .. }
            | EditOp::AddShape { .. }
            | EditOp::SetFieldValue { .. }
            | EditOp::PlaceImage { .. }
            | EditOp::ReviseImage { .. }
            | EditOp::ReplaceImage { .. }
            | EditOp::ReviseForeignObject { .. }
            | EditOp::ReplaceForeignImage { .. } => {
                unreachable!("text edits and stamps validate an isolated candidate")
            }
            EditOp::Delete { pages } => pages::delete_pages(open, pages),
            EditOp::Rotate {
                pages,
                quarter_turns,
            } => pages::rotate_pages(open, pages, *quarter_turns),
            EditOp::Move { pages, to } => pages::move_pages(open, pages, *to),
            EditOp::InsertBlank {
                at,
                width_pt,
                height_pt,
            } => pages::insert_blank_page(open, *at, *width_pt, *height_pt),
            EditOp::InsertFromFile { at, .. } => {
                let src = source.expect("prepare opened the source");
                pages::insert_pages_from(open, *at, &src.doc)
            }
        }
    }
}

/// Ops validate before touching the document, so these errors mean it is
/// unchanged; anything else may have left it partly edited.
fn may_have_mutated(e: &CoreError) -> bool {
    !matches!(
        e,
        CoreError::InvalidRequest(_) | CoreError::PageOutOfRange { .. }
    )
}

/// Runs `op`, recording the pre-edit state for undo. On failure the document,
/// its state and history are as before (best effort if a rollback reload fails).
/// `fonts` is where text edits find installed fonts; the notices say which were substituted.
pub(crate) fn apply_edit(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    op: EditOp,
    fonts: &dyn fonts::SystemFontSource,
) -> CoreResult<Vec<FontNotice>> {
    open.invalidate_page_cache();
    let scope_pages: Option<Vec<u32>> = match &op {
        EditOp::ReplaceText { page, .. }
        | EditOp::EditText { page, .. }
        | EditOp::ReplaceUnmapped { page, .. }
        | EditOp::InsertText { page, .. }
        | EditOp::PlaceSignature { page, .. }
        | EditOp::AddMarkup { page, .. }
        | EditOp::ReviseImage { page, .. }
        | EditOp::ReviseForeignObject { page, .. }
        | EditOp::ReplaceImage { page, .. }
        | EditOp::ReplaceForeignImage { page, .. }
        | EditOp::PlaceImage { page, .. }
        | EditOp::AddShape { page, .. }
        | EditOp::AddInk { page, .. }
        | EditOp::AddFreeText { page, .. }
        | EditOp::AddNote { page, .. }
        | EditOp::UpdateAnnotation { page, .. }
        | EditOp::DeleteAnnotation { page, .. } => Some(vec![*page]),
        EditOp::Rotate { pages, .. } => Some(pages.clone()),
        EditOp::SetFieldValue { .. }
        | EditOp::Delete { .. }
        | EditOp::Move { .. }
        | EditOp::InsertBlank { .. }
        | EditOp::InsertFromFile { .. } => None,
    };
    let prev_revs = scope_pages.as_ref().map(|_| open.page_revisions.clone());
    let rev_before = open.revision;
    let notices = apply_edit_inner(pdfium, open, op, fonts)?;
    if let (Some(pages), Some(prev)) = (scope_pages, prev_revs) {
        if open.revision != rev_before && prev.len() == open.doc.pages().len() as usize {
            open.page_revisions = prev;
            open.bump_page_revisions(&pages);
        }
    }
    Ok(notices)
}

fn apply_edit_inner(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    op: EditOp,
    fonts: &dyn fonts::SystemFontSource,
) -> CoreResult<Vec<FontNotice>> {
    if let EditOp::InsertText {
        page,
        rect,
        revision,
        content,
    } = &op
    {
        return commit::insert_text_block(pdfium, open, fonts, *page, *rect, *revision, content);
    }
    if let EditOp::PlaceSignature {
        page,
        rect,
        revision,
        png,
    } = &op
    {
        crate::stamp::place_signature(pdfium, open, *page, *rect, *revision, png)?;
        return Ok(Vec::new());
    }
    if let EditOp::AddMarkup {
        page,
        revision,
        spec,
    } = &op
    {
        crate::markup::add_markup(pdfium, open, *page, *revision, spec)?;
        return Ok(Vec::new());
    }
    if let EditOp::ReviseImage {
        page,
        revision,
        id,
        rect,
    } = &op
    {
        crate::images::revise_image(pdfium, open, *page, *revision, id, *rect)?;
        return Ok(Vec::new());
    }
    if let EditOp::ReviseForeignObject {
        page,
        revision,
        id,
        change,
    } = &op
    {
        crate::images::revise_foreign_object(pdfium, open, *page, *revision, id, *change)?;
        return Ok(Vec::new());
    }
    if let EditOp::ReplaceImage {
        page,
        revision,
        id,
        bytes,
    } = &op
    {
        crate::images::replace_image(pdfium, open, *page, *revision, id, bytes)?;
        return Ok(Vec::new());
    }
    if let EditOp::ReplaceForeignImage {
        page,
        revision,
        id,
        bytes,
    } = &op
    {
        crate::images::replace_foreign_image(pdfium, open, *page, *revision, id, bytes)?;
        return Ok(Vec::new());
    }
    if let EditOp::PlaceImage {
        page,
        rect,
        revision,
        bytes,
    } = &op
    {
        crate::images::place_image(pdfium, open, *page, *revision, *rect, bytes)?;
        return Ok(Vec::new());
    }
    if let EditOp::SetFieldValue {
        page,
        revision,
        patch,
    } = &op
    {
        crate::forms::set_field_value(pdfium, open, *page, *revision, patch)?;
        return Ok(Vec::new());
    }
    if let EditOp::AddShape {
        page,
        revision,
        spec,
    } = &op
    {
        crate::markup::add_shape(pdfium, open, *page, *revision, spec)?;
        return Ok(Vec::new());
    }
    if let EditOp::AddInk {
        page,
        revision,
        spec,
    } = &op
    {
        crate::markup::add_ink(pdfium, open, *page, *revision, spec)?;
        return Ok(Vec::new());
    }
    if let EditOp::AddFreeText {
        page,
        revision,
        spec,
    } = &op
    {
        crate::markup::add_free_text(pdfium, open, *page, *revision, spec)?;
        return Ok(Vec::new());
    }
    if let EditOp::AddNote {
        page,
        revision,
        spec,
    } = &op
    {
        crate::markup::add_note(pdfium, open, *page, *revision, spec)?;
        return Ok(Vec::new());
    }
    if let EditOp::UpdateAnnotation {
        page,
        revision,
        id,
        patch,
    } = &op
    {
        crate::markup::update_annotation(pdfium, open, *page, *revision, *id, patch)?;
        return Ok(Vec::new());
    }
    if let EditOp::DeleteAnnotation { page, revision, id } = &op {
        crate::markup::delete_annotation(pdfium, open, *page, *revision, *id)?;
        return Ok(Vec::new());
    }
    if let EditOp::ReplaceUnmapped {
        page,
        block,
        revision,
        content,
        frame,
    } = &op
    {
        return commit::replace_unmapped_block(
            pdfium, open, fonts, *page, *block, *revision, content, *frame,
        );
    }
    if let EditOp::EditText {
        page,
        block,
        revision,
        content,
        frame,
    } = &op
    {
        // Validates and verifies an isolated candidate, then records it like `ReplaceText`.
        return commit::edit_text_block(
            pdfium, open, fonts, *page, *block, *revision, content, *frame,
        );
    }
    if let EditOp::ReplaceText {
        page,
        revision,
        selection,
        replacement,
    } = &op
    {
        replace::check_request(open, *page, *revision, selection, replacement)?;
        open.source()?;
        let source = open
            .source_cache
            .as_ref()
            .expect("source() filled the cache");
        replace::refuse_duplicated_block(open, source, *page, selection)?;
        let candidate =
            replace::prepare_replacement(pdfium, open, source, *page, selection, replacement)?;
        // The source snapshot is the current revision's bytes, so it is the undo snapshot.
        let before = open.source_cache.take().expect("still cached").bytes;
        open.invalidate_page_cache();
        open.doc = candidate;
        record_edit(open, before);
        return Ok(Vec::new());
    }

    let source = op.prepare(pdfium)?;
    let before = serialize(&open.doc)?;
    match op.run(open, source) {
        Ok(()) => {
            record_edit(open, before);
            Ok(Vec::new())
        }
        Err(e) => {
            if may_have_mutated(&e) {
                // The original error matters more than a failed rollback.
                match open.reload(pdfium, before) {
                    Ok(doc) => {
                        open.invalidate_page_cache();
                        open.doc = doc;
                    }
                    // The content may have changed while the revision did not, so the
                    // source index of this revision can no longer be trusted.
                    Err(_) => open.source_cache = None,
                }
            }
            Err(e)
        }
    }
}

/// Makes the current document the next revision, with `before` as its undo snapshot.
pub(crate) fn record_edit(open: &mut OpenDoc, before: Vec<u8>) {
    open.invalidate_page_cache();
    open.source_cache = None;
    open.history.record(Snapshot {
        bytes: before,
        state: open.state,
    });
    open.state = open.next_state;
    open.next_state += 1;
    open.revision += 1;
    open.sync_all_page_revisions();
}

#[derive(Clone, Copy)]
enum Direction {
    Undo,
    Redo,
}

/// Steps back one edit. A no-op when there is nothing to undo.
pub(crate) fn undo(pdfium: &'static Pdfium, open: &mut OpenDoc) -> CoreResult<()> {
    step(pdfium, open, Direction::Undo)
}

/// Re-applies the last undone edit. A no-op when there is nothing to redo.
pub(crate) fn redo(pdfium: &'static Pdfium, open: &mut OpenDoc) -> CoreResult<()> {
    step(pdfium, open, Direction::Redo)
}

/// The target snapshot is loaded before the stacks change, so a failed
/// serialize or reload leaves the document, its state and both stacks exactly
/// as they were (no eviction can happen on the failure path).
fn step(pdfium: &'static Pdfium, open: &mut OpenDoc, dir: Direction) -> CoreResult<()> {
    let target = match dir {
        Direction::Undo => open.history.peek_undo(),
        Direction::Redo => open.history.peek_redo(),
    };
    let Some(target) = target else {
        return Ok(());
    };
    // Copy: the load consumes its buffer and the snapshot must survive a failure.
    let target_bytes = target.bytes.clone();
    let current = Snapshot {
        bytes: serialize(&open.doc)?,
        state: open.state,
    };
    let doc = open.reload(pdfium, target_bytes)?;

    let target = match dir {
        Direction::Undo => open.history.undo(current),
        Direction::Redo => open.history.redo(current),
    }
    .expect("peeked snapshot is still there");
    open.invalidate_page_cache();
    open.doc = doc;
    open.source_cache = None;
    open.state = target.state;
    open.revision += 1;
    open.sync_all_page_revisions();
    Ok(())
}
