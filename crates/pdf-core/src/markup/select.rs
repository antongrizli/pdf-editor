//! Selecting page text by dragging between two points, on PDFium's character boxes.

use pdfium_render::prelude::*;

use super::TextSelection;
use crate::document::OpenDoc;
use crate::error::{CoreError, CoreResult};
use crate::geometry::PageFrame;
use crate::RectPt;

/// How far from a character a drag point may be and still pick it, in points.
const TOLERANCE_PT: f32 = 6.0;

fn pdfium_error(error: PdfiumError) -> CoreError {
    CoreError::Pdfium(format!("{error:?}"))
}

/// The text between displayed points `from` and `to` (either order) on `page`. Points that miss
/// every character, or are not finite, select nothing.
pub(crate) fn select_text(
    open: &OpenDoc,
    page: u32,
    from: (f32, f32),
    to: (f32, f32),
) -> CoreResult<TextSelection> {
    let count = open.doc.pages().len() as u32;
    if page >= count {
        return Err(CoreError::PageOutOfRange { page, count });
    }
    let empty = || TextSelection {
        text: String::new(),
        rects: Vec::new(),
    };
    if ![from.0, from.1, to.0, to.1].iter().all(|v| v.is_finite()) {
        return Ok(empty());
    }
    let page = open
        .doc
        .pages()
        .get(page as PdfPageIndex)
        .map_err(pdfium_error)?;
    let frame = PageFrame::of(&page)?;
    let text = page.text().map_err(pdfium_error)?;
    let chars = text.chars();
    let near = |point: (f32, f32)| {
        let (x, y) = frame.to_user_point(point.0, point.1);
        let tolerance = PdfPoints::new(TOLERANCE_PT);
        chars
            .get_char_near_point(PdfPoints::new(x), tolerance, PdfPoints::new(y), tolerance)
            .map(|found| found.index())
    };
    let (Some(a), Some(b)) = (near(from), near(to)) else {
        return Ok(empty());
    };
    let (first, last) = (a.min(b), a.max(b));

    let mut selection = empty();
    let mut line: Option<RectPt> = None;
    for index in first..=last {
        let Ok(found) = chars.get(index) else {
            continue;
        };
        if let Some(ch) = found.unicode_char() {
            selection.text.push(ch);
        }
        let Ok(bounds) = found.loose_bounds() else {
            continue;
        };
        let rect = frame.to_displayed_rect(&bounds);
        if ![rect.x, rect.y, rect.w, rect.h]
            .iter()
            .all(|v| v.is_finite())
            || rect.w <= 0.0
            || rect.h <= 0.0
        {
            continue;
        }
        line = Some(match line {
            Some(current) if same_line(&current, &rect) => union(&current, &rect),
            Some(current) => {
                selection.rects.push(current);
                rect
            }
            None => rect,
        });
    }
    selection.rects.extend(line);
    Ok(selection)
}

/// `next` continues `line`: it overlaps it vertically by over half the smaller height and starts
/// within one line height of its right edge.
fn same_line(line: &RectPt, next: &RectPt) -> bool {
    let overlap = (line.y + line.h).min(next.y + next.h) - line.y.max(next.y);
    let smaller = line.h.min(next.h);
    let gap = next.x - (line.x + line.w);
    overlap > smaller * 0.5 && gap < line.h.max(next.h)
}

fn union(a: &RectPt, b: &RectPt) -> RectPt {
    let (x, y) = (a.x.min(b.x), a.y.min(b.y));
    RectPt {
        x,
        y,
        w: (a.x + a.w).max(b.x + b.w) - x,
        h: (a.y + a.h).max(b.y + b.h) - y,
    }
}
