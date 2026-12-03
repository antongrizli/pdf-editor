//! Task 1 of the text markup plan: dragging over page text returns the text and one rectangle
//! per line, in the displayed page's coordinates.

mod common;

use common::{text_lines_fixture as fixture, worker};
use pdf_core::{CoreError, DocId, DocWorker, RectPt};
use serde_json::json;

fn open(w: &DocWorker, path: std::path::PathBuf) -> DocId {
    w.open(path, None).unwrap().id
}

fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn contains(rect: &RectPt, x: f32, y: f32) -> bool {
    x >= rect.x - 1.0
        && x <= rect.x + rect.w + 1.0
        && y >= rect.y - 1.0
        && y <= rect.y + rect.h + 1.0
}

#[test]
fn selects_one_word_and_returns_its_text_and_one_rect() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let doc = open(&w, fixture(dir.path(), 0, None));
    // "Hello" spans x 72..99.4 on the line whose baseline is at displayed y=92.
    let selection = w.select_text(doc, 0, (74.0, 88.0), (95.0, 88.0)).unwrap();
    assert_eq!(words(&selection.text), "Hello");
    assert_eq!(selection.rects.len(), 1);
    let rect = selection.rects[0];
    assert!(
        contains(&rect, 74.0, 88.0) && contains(&rect, 95.0, 88.0),
        "{rect:?}"
    );
    assert!(rect.x >= 71.0 && rect.x + rect.w <= 101.0, "{rect:?}");
}

#[test]
fn selection_across_two_lines_returns_one_rect_per_line_in_reading_order() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let doc = open(&w, fixture(dir.path(), 0, None));
    let selection = w.select_text(doc, 0, (74.0, 88.0), (95.0, 108.0)).unwrap();
    assert_eq!(words(&selection.text), "Hello world Seco");
    assert_eq!(selection.rects.len(), 2, "{:?}", selection.rects);
    assert!(selection.rects[0].y < selection.rects[1].y);
    assert!(selection.rects[0].w > selection.rects[1].w * 0.5);
}

#[test]
fn dragging_backwards_selects_the_same_text() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let doc = open(&w, fixture(dir.path(), 0, None));
    let forward = w.select_text(doc, 0, (74.0, 88.0), (95.0, 88.0)).unwrap();
    let backward = w.select_text(doc, 0, (95.0, 88.0), (74.0, 88.0)).unwrap();
    assert_eq!(forward.text, backward.text);
    assert_eq!(forward.rects, backward.rects);
}

#[test]
fn a_drag_on_empty_space_returns_empty_text_and_no_rects() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let doc = open(&w, fixture(dir.path(), 0, None));
    let selection = w
        .select_text(doc, 0, (400.0, 600.0), (500.0, 650.0))
        .unwrap();
    assert!(selection.text.is_empty() && selection.rects.is_empty());
    // Non-finite points are refused the same way: nothing selected, nothing panics.
    let selection = w
        .select_text(doc, 0, (f32::NAN, 1.0), (f32::INFINITY, 1.0))
        .unwrap();
    assert!(selection.text.is_empty() && selection.rects.is_empty());
}

#[test]
fn cyrillic_text_is_returned_as_typed() {
    let w = worker();
    let doc = w.new_document(595.28, 841.89, 1).unwrap();
    let content = json!({"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"Привет, мир"}]}]});
    w.insert_text_block(
        doc.id,
        0,
        0,
        RectPt {
            x: 72.0,
            y: 150.0,
            w: 300.0,
            h: 40.0,
        },
        content,
    )
    .unwrap();
    let hit = w.search(doc.id, "Привет, мир".into()).unwrap()[0].rects[0];
    let y = hit.y + hit.h / 2.0;
    let selection = w
        .select_text(doc.id, 0, (hit.x + 1.0, y), (hit.x + hit.w - 1.0, y))
        .unwrap();
    assert_eq!(words(&selection.text), "Привет, мир");
}

#[test]
fn rects_follow_the_displayed_page_on_90_degree_and_cropbox_pages() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    // Rotated 90° clockwise: user (x, y) is displayed at (y, x); "Hello" starts at user (72, 700).
    let doc = open(&w, fixture(dir.path(), 90, None));
    let selection = w.select_text(doc, 0, (704.0, 75.0), (704.0, 95.0)).unwrap();
    assert_eq!(words(&selection.text), "Hello");
    assert!(
        contains(&selection.rects[0], 704.0, 76.0),
        "{:?}",
        selection.rects
    );
    // CropBox [50 50 562 742] at rotation 0: displayed (x - 50, 742 - y).
    let doc = open(&w, fixture(dir.path(), 0, Some([50, 50, 562, 742])));
    let selection = w.select_text(doc, 0, (24.0, 39.0), (45.0, 39.0)).unwrap();
    assert_eq!(words(&selection.text), "Hello");
    assert!(
        contains(&selection.rects[0], 24.0, 39.0),
        "{:?}",
        selection.rects
    );
}

#[test]
fn a_stale_or_out_of_range_page_is_refused() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let doc = open(&w, fixture(dir.path(), 0, None));
    assert!(matches!(
        w.select_text(doc, 5, (1.0, 1.0), (2.0, 2.0)),
        Err(CoreError::PageOutOfRange { .. })
    ));
    assert!(matches!(
        w.select_text(DocId(9999), 0, (1.0, 1.0), (2.0, 2.0)),
        Err(CoreError::UnknownDoc(_))
    ));
}
