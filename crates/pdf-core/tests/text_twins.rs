//! Fonts the machine lacks but that have a bundled metric-compatible twin are written without a
//! notice; others still say they were replaced.

mod common;

use common::worker;
use pdf_core::RectPt;
use serde_json::{json, Value};

fn styled(text: &str, family: &str) -> Value {
    json!({"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":text,
        "marks":[{"type":"textStyle","attrs":{"fontFamily":format!("\"{family}\", sans-serif"),"fontSize":"12pt","color":"#000000"}}]}]}]})
}

fn insert(
    family: &str,
    text: &str,
) -> (
    pdf_core::DocWorker,
    pdf_core::DocId,
    Vec<pdf_core::FontNotice>,
) {
    let w = worker();
    let doc = w.new_document(595.0, 842.0, 1).unwrap();
    let rect = RectPt {
        x: 72.0,
        y: 72.0,
        w: 400.0,
        h: 20.0,
    };
    let out = w
        .insert_text_block(doc.id, 0, doc.revision, rect, styled(text, family))
        .unwrap();
    (w, doc.id, out.notices)
}

#[test]
fn text_in_calibri_is_written_without_a_notice_and_stays_searchable() {
    let text = "ZUS Centrum Obsługi Świadczeń dla Rodzin";
    let (w, doc, notices) = insert("Calibri", text);
    assert!(notices.is_empty(), "{notices:?}");
    assert_eq!(w.search(doc, text.into()).unwrap().len(), 1);
}

#[test]
fn the_other_popular_office_fonts_are_silent_too() {
    for family in [
        "Cambria",
        "Arial",
        "Times New Roman",
        "Courier New",
        "Segoe UI",
    ] {
        let (_w, _doc, notices) = insert(family, "Hello World");
        // A machine that has the real font uses it; either way there is nothing to report.
        assert!(notices.is_empty(), "{family}: {notices:?}");
    }
}

#[test]
fn a_font_with_no_twin_still_reports_the_substitution() {
    let (_w, _doc, notices) = insert("Zapfino Nonexistent", "Hello");
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert_eq!(notices[0].substitute, "Noto Sans");
}
