//! Page-level edits. Runs on the worker thread only.

use std::os::raw::{c_int, c_ulong};
use std::path::{Path, PathBuf};

use pdfium_render::prelude::*;

use crate::document::OpenDoc;
use crate::error::{CoreError, CoreResult};
use crate::save::{serialize, write_atomic};

/// Checks a page selection against a document of `count` pages and returns it
/// sorted ascending. Errors (in this order): empty list, the first index that is
/// out of range, duplicate indices.
pub(crate) fn validate_pages(pages: &[u32], count: u32) -> CoreResult<Vec<u32>> {
    if pages.is_empty() {
        return Err(CoreError::InvalidRequest("no pages selected".into()));
    }
    if let Some(&page) = pages.iter().find(|&&p| p >= count) {
        return Err(CoreError::PageOutOfRange { page, count });
    }
    let mut sorted = pages.to_vec();
    sorted.sort_unstable();
    if sorted.windows(2).any(|w| w[0] == w[1]) {
        return Err(CoreError::InvalidRequest("duplicate page index".into()));
    }
    Ok(sorted)
}

/// Deletes the given pages. Validation errors are returned before the document
/// is touched; a document must keep at least one page.
pub(crate) fn delete_pages(open: &mut OpenDoc, pages: &[u32]) -> CoreResult<()> {
    let count = open.doc.pages().len() as u32;
    let sorted = validate_pages(pages, count)?;
    if sorted.len() == count as usize {
        return Err(CoreError::InvalidRequest(
            "a document must keep at least one page".into(),
        ));
    }
    // Descending, so earlier indices stay valid; `delete` consumes (drops) each
    // page before the next one is fetched.
    for &index in sorted.iter().rev() {
        let page = open
            .doc
            .pages()
            .get(index as PdfPageIndex)
            .map_err(pdfium_err)?;
        page.delete().map_err(pdfium_err)?;
    }
    Ok(())
}

/// Adds `quarter_turns` × 90° clockwise to each page's rotation (normalised mod 4).
pub(crate) fn rotate_pages(
    open: &mut OpenDoc,
    pages: &[u32],
    quarter_turns: i32,
) -> CoreResult<()> {
    let count = open.doc.pages().len() as u32;
    let sorted = validate_pages(pages, count)?;
    let turns = quarter_turns.rem_euclid(4);
    for &index in &sorted {
        let mut page = open
            .doc
            .pages()
            .get(index as PdfPageIndex)
            .map_err(pdfium_err)?;
        let old = match page.rotation().map_err(pdfium_err)? {
            PdfPageRenderRotation::None => 0,
            PdfPageRenderRotation::Degrees90 => 1,
            PdfPageRenderRotation::Degrees180 => 2,
            PdfPageRenderRotation::Degrees270 => 3,
        };
        page.set_rotation(match (old + turns).rem_euclid(4) {
            0 => PdfPageRenderRotation::None,
            1 => PdfPageRenderRotation::Degrees90,
            2 => PdfPageRenderRotation::Degrees180,
            _ => PdfPageRenderRotation::Degrees270,
        });
    }
    Ok(())
}

/// Moves `pages` (kept in ascending order) so the first lands at index `to` of
/// the result. All input is validated before the document is touched.
pub(crate) fn move_pages(open: &mut OpenDoc, pages: &[u32], to: u32) -> CoreResult<()> {
    let count = open.doc.pages().len() as u32;
    let sorted = validate_pages(pages, count)?;
    // `sorted` is unique and in range, so its length is at most `count`.
    if to > count - sorted.len() as u32 {
        return Err(CoreError::InvalidRequest("destination out of range".into()));
    }
    let b = open.doc.bindings();
    let h = b.get_handle_from_document(&open.doc);
    let idx: Vec<c_int> = sorted.iter().map(|&p| p as c_int).collect();
    // SAFETY: valid open document handle; indices validated, unique and in range; no PdfPage is alive,
    // so pdfium-render's page-index cache (keyed by live PdfPage handles) holds nothing stale.
    let ok = unsafe { b.FPDF_MovePages(h, idx.as_ptr(), idx.len() as c_ulong, to as c_int) };
    if ok == 0 {
        return Err(CoreError::Pdfium("FPDF_MovePages failed".into()));
    }
    Ok(())
}

/// Inserts an unrotated blank page of the given size before index `at`
/// (`at == count` appends). All input is validated before the document is touched.
pub(crate) fn insert_blank_page(
    open: &mut OpenDoc,
    at: u32,
    width_pt: f32,
    height_pt: f32,
) -> CoreResult<()> {
    check_page_size(width_pt, height_pt)?;
    let count = open.doc.pages().len() as u32;
    if at > count {
        return Err(CoreError::InvalidRequest(
            "insert position out of range".into(),
        ));
    }
    open.doc
        .pages_mut()
        .create_page_at_index(
            PdfPagePaperSize::new_custom(PdfPoints::new(width_pt), PdfPoints::new(height_pt)),
            at as PdfPageIndex,
        )
        .map_err(pdfium_err)?;
    Ok(())
}

/// Inserts every page of `src` before index `at` (`at == count` appends).
/// All input is validated before the document is touched.
pub(crate) fn insert_pages_from(open: &mut OpenDoc, at: u32, src: &PdfDocument) -> CoreResult<()> {
    let n = src.pages().len();
    if n == 0 {
        return Err(CoreError::InvalidRequest("source has no pages".into()));
    }
    let count = open.doc.pages().len() as u32;
    if at > count {
        return Err(CoreError::InvalidRequest(
            "insert position out of range".into(),
        ));
    }
    open.doc
        .pages_mut()
        .copy_page_range_from_document(src, 0..=n - 1, at as PdfPageIndex)
        .map_err(pdfium_err)
}

/// Writes `pages` (in ascending document order) to a new PDF at `dest`
/// atomically. The open document, its state and history are not changed.
pub(crate) fn extract_pages(
    pdfium: &'static Pdfium,
    open: &OpenDoc,
    pages: &[u32],
    dest: &Path,
) -> CoreResult<PathBuf> {
    let count = open.doc.pages().len() as u32;
    let sorted = validate_pages(pages, count)?;
    if open
        .path
        .as_deref()
        .is_some_and(|own| is_same_path(dest, own))
    {
        return Err(CoreError::InvalidRequest(
            "cannot extract over the open document".into(),
        ));
    }
    let mut out = pdfium.create_new_pdf().map_err(pdfium_err)?;
    for (pos, &index) in sorted.iter().enumerate() {
        out.pages_mut()
            .copy_page_from_document(&open.doc, index as PdfPageIndex, pos as PdfPageIndex)
            .map_err(pdfium_err)?;
    }
    write_atomic(dest, &serialize(&out)?, false)?;
    Ok(dest.to_path_buf())
}

/// Equal paths, or two existing paths that resolve to the same file.
fn is_same_path(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (a.canonicalize(), b.canonicalize()),
            (Ok(x), Ok(y)) if x == y
        )
}

/// Smallest and largest page side accepted for a new page, in points (the PDF
/// spec's user-space limits at the default unit size).
pub const MIN_PAGE_PT: f32 = 3.0;
pub const MAX_PAGE_PT: f32 = 14400.0;
/// Most pages a new document may be created with.
pub const MAX_NEW_DOCUMENT_PAGES: u32 = 500;

/// Refuses a page side that is not finite or outside `MIN_PAGE_PT..=MAX_PAGE_PT`.
pub(crate) fn check_page_size(width_pt: f32, height_pt: f32) -> CoreResult<()> {
    let size_ok = |v: f32| v.is_finite() && (MIN_PAGE_PT..=MAX_PAGE_PT).contains(&v);
    if !size_ok(width_pt) || !size_ok(height_pt) {
        return Err(CoreError::InvalidRequest("page size out of range".into()));
    }
    Ok(())
}

fn pdfium_err(e: impl std::fmt::Debug) -> CoreError {
    CoreError::Pdfium(format!("{e:?}"))
}
