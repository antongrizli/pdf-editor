//! Text search. Runs on the worker thread only.

use pdfium_render::prelude::*;

use crate::document::OpenDoc;
use crate::error::{CoreError, CoreResult};
use crate::geometry::PageFrame;
use crate::types::SearchHit;

fn pdfium_err(e: impl std::fmt::Debug) -> CoreError {
    CoreError::Pdfium(format!("{e:?}"))
}

/// Case-insensitive search of every page; one hit per occurrence, in page order.
pub(crate) fn search(doc: &OpenDoc, query: &str) -> CoreResult<Vec<SearchHit>> {
    let query = query.trim();
    if query.is_empty() {
        return Ok(Vec::new());
    }
    let options = PdfSearchOptions::new();
    let mut hits = Vec::new();
    for (index, page) in doc.doc.pages().iter().enumerate() {
        let frame = PageFrame::of(&page)?;
        let text = page.text().map_err(pdfium_err)?;
        let search = text.search(query, &options).map_err(pdfium_err)?;
        for found in search.iter(PdfSearchDirection::SearchForward) {
            let rects = found
                .iter()
                .map(|seg| frame.to_displayed_rect(&seg.bounds()))
                .collect();
            hits.push(SearchHit {
                page: index as u32,
                rects,
            });
        }
    }
    Ok(hits)
}
