//! Document outline (bookmarks), read-only. Runs on the worker thread only.

use pdfium_render::prelude::*;

use crate::document::OpenDoc;
use crate::error::CoreResult;
use crate::types::OutlineItem;

/// Most items ever returned for one document; guards against cyclic or huge trees.
pub const MAX_OUTLINE_ITEMS: usize = 5_000;
/// Deepest nesting returned.
pub const MAX_OUTLINE_DEPTH: usize = 32;

fn target_page(bookmark: &PdfBookmark) -> Option<u32> {
    if let Some(page) = bookmark.destination().and_then(|d| d.page_index().ok()) {
        return Some(page as u32);
    }
    let action = bookmark.action()?;
    let local = action.as_local_destination_action()?;
    let dest = local.destination().ok()?;
    dest.page_index().ok().map(|p| p as u32)
}

fn title_of(bookmark: &PdfBookmark) -> String {
    match bookmark.title() {
        Some(t) if !t.trim().is_empty() => t.trim().to_string(),
        _ => "(untitled)".to_string(),
    }
}

/// Walks one sibling chain starting at `first`, recursing into children.
/// `emitted` counts items across the whole tree.
fn walk(first: Option<PdfBookmark>, depth: usize, emitted: &mut usize) -> Vec<OutlineItem> {
    let mut items = Vec::new();
    let mut current = first;
    while let Some(bookmark) = current {
        if *emitted >= MAX_OUTLINE_ITEMS {
            break;
        }
        *emitted += 1;
        let children = if depth + 1 < MAX_OUTLINE_DEPTH {
            walk(bookmark.first_child(), depth + 1, emitted)
        } else {
            Vec::new()
        };
        items.push(OutlineItem {
            title: title_of(&bookmark),
            page: target_page(&bookmark),
            children,
        });
        current = bookmark.next_sibling();
    }
    items
}

pub(crate) fn outline(doc: &OpenDoc) -> CoreResult<Vec<OutlineItem>> {
    let mut emitted = 0;
    Ok(walk(doc.doc.bookmarks().root(), 0, &mut emitted))
}
