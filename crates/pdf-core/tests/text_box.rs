mod common;

use common::worker;
use pdf_core::{CoreError, DocId, DocWorker, RectPt};
use serde_json::{json, Value};

fn rect(x: f32, y: f32, w: f32, h: f32) -> RectPt {
    RectPt { x, y, w, h }
}
fn para(text: &str) -> Value {
    if text.is_empty() {
        return json!({"type":"doc","content":[{"type":"paragraph"}]});
    }
    json!({"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":text}]}]})
}
fn unchanged(w: &DocWorker, id: DocId) {
    let info = w.info(id).unwrap();
    assert_eq!(info.revision, 0);
    assert!(!info.dirty && !info.can_undo && !info.can_redo);
}

#[test]
fn new_document_latin_and_cyrillic_boxes_survive_save_and_pdfium_reopen() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let doc = w.new_document(595.28, 841.89, 1).unwrap();
    let first = w
        .insert_text_block(
            doc.id,
            0,
            0,
            rect(72.0, 72.0, 300.0, 40.0),
            para("Hello world"),
        )
        .unwrap();
    assert_eq!(first.info.revision, 1);
    assert!(first.info.dirty && first.info.can_undo);
    assert!(first.notices.is_empty());
    let content = json!({"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"Привет, мир","marks":[{"type":"bold"}]}]}]});
    w.insert_text_block(doc.id, 0, 1, rect(72.0, 150.0, 300.0, 40.0), content)
        .unwrap();
    let path = dir.path().join("boxes.pdf");
    w.save_as(doc.id, path.clone()).unwrap();
    w.close(doc.id).unwrap();
    let reopened = w.open(path, None).unwrap();
    for (text, top) in [("Hello world", 72.0), ("Привет, мир", 150.0)] {
        let hits = w.search(reopened.id, text.into()).unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].page, 0);
        assert!(hits[0].rects[0].y >= top - 1.0 && hits[0].rects[0].y < top + 30.0);
        assert!(hits[0].rects[0].x >= 71.0 && hits[0].rects[0].x + hits[0].rects[0].w <= 373.0);
    }
    let blocks = w.text_blocks(reopened.id, 0).unwrap();
    assert_eq!(blocks.len(), 2);
    assert!(blocks.iter().all(|block| block.editable));
    let text: String = blocks
        .iter()
        .flat_map(|b| &b.content.paragraphs)
        .flat_map(|p| &p.runs)
        .map(|r| r.text.as_str())
        .collect();
    assert!(text.contains("Hello world") && text.contains("Привет, мир"));
    assert!(blocks[1].content.paragraphs[0].runs[0].style.bold);
    w.close(reopened.id).unwrap();
}

#[test]
fn text_box_wraps_within_its_width() {
    let w = worker();
    let doc = w.new_document(595.28, 841.89, 1).unwrap();
    w.insert_text_block(
        doc.id,
        0,
        0,
        rect(100.0, 100.0, 150.0, 20.0),
        para(&"word ".repeat(40)),
    )
    .unwrap();
    let blocks = w.text_blocks(doc.id, 0).unwrap();
    assert_eq!(blocks.len(), 1);
    assert!(blocks[0].rect.x >= 99.0 && blocks[0].rect.x + blocks[0].rect.w <= 251.0);
    assert!(blocks[0].rect.h > 36.0);
    w.close(doc.id).unwrap();
}

#[test]
fn uninstalled_family_is_substituted_with_a_notice() {
    let w = worker();
    let doc = w.new_document(595.28, 841.89, 1).unwrap();
    let content = json!({"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"Hello","marks":[{"type":"textStyle","attrs":{"fontFamily":"Imaginary Sans"}}]}]}]});
    let outcome = w
        .insert_text_block(doc.id, 0, 0, rect(72.0, 72.0, 300.0, 40.0), content)
        .unwrap();
    assert_eq!(
        outcome.notices[0].message,
        "Font Imaginary Sans unavailable — substituted with Noto Sans"
    );
    w.close(doc.id).unwrap();
}

#[test]
fn undo_and_redo_text_box() {
    let w = worker();
    let doc = w.new_document(595.28, 841.89, 1).unwrap();
    w.insert_text_block(
        doc.id,
        0,
        0,
        rect(72.0, 72.0, 300.0, 40.0),
        para("Hello world"),
    )
    .unwrap();
    let undo = w.undo(doc.id).unwrap();
    assert!(!undo.dirty && undo.can_redo && !undo.can_undo);
    assert!(w.search(doc.id, "Hello world".into()).unwrap().is_empty());
    let redo = w.redo(doc.id).unwrap();
    assert!(redo.dirty && redo.can_undo);
    assert_eq!(w.search(doc.id, "Hello world".into()).unwrap().len(), 1);
    w.close(doc.id).unwrap();
}

#[test]
fn empty_text_box_is_a_no_op() {
    let w = worker();
    let doc = w.new_document(595.28, 841.89, 1).unwrap();
    for text in ["", "   \u{00a0} "] {
        let outcome = w
            .insert_text_block(doc.id, 0, 0, rect(72.0, 72.0, 300.0, 40.0), para(text))
            .unwrap();
        assert!(outcome.notices.is_empty());
        unchanged(&w, doc.id);
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("empty.pdf");
    w.save_as(doc.id, path.clone()).unwrap();
    let saved = lopdf::Document::load(path).unwrap();
    assert!(
        !String::from_utf8_lossy(&saved.get_page_content(saved.get_pages()[&1]))
            .contains("PdfEditorBlock")
    );
    w.close(doc.id).unwrap();
}

#[test]
fn bad_box_requests_leave_document_unchanged() {
    let w = worker();
    let doc = w.new_document(595.28, 841.89, 1).unwrap();
    let r = rect(72.0, 72.0, 300.0, 40.0);
    assert!(matches!(
        w.insert_text_block(doc.id, 0, 7, r, para("A")),
        Err(CoreError::Stale)
    ));
    assert!(matches!(
        w.insert_text_block(doc.id, 3, 0, r, para("A")),
        Err(CoreError::PageOutOfRange { page: 3, count: 1 })
    ));
    for r in [
        rect(f32::NAN, 72.0, 300.0, 40.0),
        rect(500.0, 72.0, 200.0, 20.0),
        rect(72.0, 900.0, 100.0, 20.0),
        rect(72.0, 72.0, 0.5, 20.0),
        rect(72.0, 72.0, 300.0, -1.0),
    ] {
        assert!(matches!(
            w.insert_text_block(doc.id, 0, 0, r, para("A")),
            Err(CoreError::InvalidRequest(_))
        ));
        unchanged(&w, doc.id);
    }
    w.close(doc.id).unwrap();
}

#[test]
fn text_that_does_not_fit_is_refused_unchanged() {
    let w = worker();
    let doc = w.new_document(100.0, 100.0, 1).unwrap();
    let content = json!({"type":"doc","content":(0..30).map(|_|json!({"type":"paragraph","content":[{"type":"text","text":"Line"}]})).collect::<Vec<_>>()});
    assert!(
        matches!(w.insert_text_block(doc.id,0,0,rect(10.0,80.0,80.0,10.0),content),Err(CoreError::InvalidRequest(m)) if m.contains("does not fit"))
    );
    unchanged(&w, doc.id);
    w.close(doc.id).unwrap();
}

#[test]
fn text_box_on_tiny_and_huge_pages_is_refused_unchanged() {
    let w = worker();
    for (size, r, message) in [
        (3.0, rect(0.0, 0.0, 3.0, 3.0), "does not fit"),
        (14400.0, rect(72.0, 72.0, 200.0, 20.0), "this large"),
    ] {
        let doc = w.new_document(size, size, 1).unwrap();
        assert!(
            matches!(w.insert_text_block(doc.id,0,0,r,para("A")),Err(CoreError::InvalidRequest(m)) if m.contains(message))
        );
        unchanged(&w, doc.id);
        w.close(doc.id).unwrap();
    }
}

fn block_text(block: &pdf_core::TextBlock) -> String {
    block
        .content
        .paragraphs
        .iter()
        .flat_map(|p| &p.runs)
        .map(|r| r.text.as_str())
        .collect()
}

fn saved_page_content(w: &DocWorker, id: DocId) -> String {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("saved.pdf");
    w.save_as(id, path.clone()).unwrap();
    let saved = lopdf::Document::load(path).unwrap();
    String::from_utf8_lossy(&saved.get_page_content(saved.get_pages()[&1])).into_owned()
}

#[test]
fn box_is_detected_and_reeditable() {
    let w = worker();
    let doc = w.new_document(595.28, 841.89, 1).unwrap();
    w.insert_text_block(doc.id, 0, 0, rect(72.0, 72.0, 300.0, 40.0), para("Goodbye"))
        .unwrap();
    let block = w.text_blocks(doc.id, 0).unwrap().remove(0);
    assert!(block.editable, "{:?}", block.reasons);
    w.edit_text_block(doc.id, 0, block.id, block.revision, para("Hello world"))
        .unwrap();
    let blocks = w.text_blocks(doc.id, 0).unwrap();
    assert_eq!(blocks.len(), 1);
    assert_eq!(block_text(&blocks[0]), "Hello world");
    assert!(w.search(doc.id, "Goodbye".into()).unwrap().is_empty());
    assert_eq!(w.search(doc.id, "Hello world".into()).unwrap().len(), 1);
    let content = saved_page_content(&w, doc.id);
    assert_eq!(content.matches("PdfEditorBlock").count(), 1, "{content}");
    w.close(doc.id).unwrap();
}

#[test]
fn deleting_a_box_leaves_no_text_behind() {
    let w = worker();
    let doc = w.new_document(595.28, 841.89, 1).unwrap();
    w.insert_text_block(
        doc.id,
        0,
        0,
        rect(72.0, 72.0, 300.0, 40.0),
        para("Hello world"),
    )
    .unwrap();
    let block = w.text_blocks(doc.id, 0).unwrap().remove(0);
    w.edit_text_block(doc.id, 0, block.id, block.revision, para(""))
        .unwrap();
    assert!(w.text_blocks(doc.id, 0).unwrap().is_empty());
    assert!(w.search(doc.id, "Hello".into()).unwrap().is_empty());
    let content = saved_page_content(&w, doc.id);
    assert!(!content.contains("PdfEditorBlock"), "{content}");
    assert!(!content.contains("BT"), "{content}");
    w.close(doc.id).unwrap();
}

#[test]
fn plain_box_uses_the_default_style() {
    let w = worker();
    let doc = w.new_document(595.28, 841.89, 1).unwrap();
    w.insert_text_block(doc.id, 0, 0, rect(72.0, 72.0, 300.0, 40.0), para("Hello"))
        .unwrap();
    let block = w.text_blocks(doc.id, 0).unwrap().remove(0);
    let style = &block.content.paragraphs[0].runs[0].style;
    assert_eq!(style.family, "Noto Sans");
    assert!((style.size_pt - 12.0).abs() < 0.05, "{}", style.size_pt);
    assert_eq!(style.color.to_lowercase(), "#000000");
    assert!(!style.bold && !style.italic && !style.underline);
    assert!(
        (block.line_height_pt - 14.4).abs() < 0.2,
        "{}",
        block.line_height_pt
    );
    w.close(doc.id).unwrap();
}
