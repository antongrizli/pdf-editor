mod common;

use common::{fixture, worker};
use pdf_core::{ComplexReason, CoreError, RectPt};
use serde_json::json;

fn content(text: &str) -> serde_json::Value {
    json!({"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":text}]}]})
}
fn rect() -> RectPt {
    RectPt {
        x: 72.0,
        y: 72.0,
        w: 300.0,
        h: 40.0,
    }
}

#[test]
fn preview_box_is_read_only_and_reports_overflow_and_stale() {
    let w = worker();
    let doc = w.new_document(595.28, 841.89, 1).unwrap();
    let preview = w
        .preview_text_box(doc.id, 0, 0, rect(), content("Hello"))
        .unwrap();
    assert!(!preview.exceeds_page);
    assert!((preview.rect.x - 72.0).abs() < 1.0);
    let after = w.info(doc.id).unwrap();
    assert!(!after.dirty && !after.can_undo && after.revision == 0);
    assert!(matches!(
        w.preview_text_box(doc.id, 0, 3, rect(), content("Hello")),
        Err(CoreError::Stale)
    ));
    let preview = w
        .preview_text_box(
            doc.id,
            0,
            0,
            RectPt { y: 800.0, ..rect() },
            content(&"Line\n".repeat(60)),
        )
        .unwrap();
    assert!(preview.exceeds_page);
    w.close(doc.id).unwrap();
}

#[test]
fn overlapping_box_keeps_original_and_undo_removes_only_the_box() {
    let w = worker();
    let doc = w.open(fixture("text_blocks.pdf"), None).unwrap();
    let target = w.text_blocks(doc.id, 0).unwrap().remove(0);
    let preview = w
        .preview_text_box(doc.id, 0, doc.revision, target.rect, content("Overlay"))
        .unwrap();
    assert!(preview.overlaps.contains(&target.rect));
    w.insert_text_block(doc.id, 0, doc.revision, target.rect, content("Overlay"))
        .unwrap();
    assert_eq!(
        w.search(doc.id, "Quarterly Report".into()).unwrap().len(),
        1
    );
    assert_eq!(w.search(doc.id, "Overlay".into()).unwrap().len(), 1);
    w.undo(doc.id).unwrap();
    assert!(w.search(doc.id, "Overlay".into()).unwrap().is_empty());
    assert_eq!(
        w.search(doc.id, "Quarterly Report".into()).unwrap().len(),
        1
    );
    w.close(doc.id).unwrap();
}

#[test]
fn boxes_on_rotated_pages_are_upright_reeditable_and_removable() {
    let w = worker();
    for turns in 1..=3 {
        let doc = w.new_document(595.28, 841.89, 1).unwrap();
        let rotated = w.rotate_pages(doc.id, vec![0], turns).unwrap();
        w.insert_text_block(doc.id, 0, rotated.revision, rect(), content("Hello Привет"))
            .unwrap();
        assert_eq!(w.search(doc.id, "Hello Привет".into()).unwrap().len(), 1);
        let block = w.text_blocks(doc.id, 0).unwrap().remove(0);
        assert!(block.editable, "{:?}", block.reasons);
        assert!(!block.reasons.contains(&ComplexReason::Rotated));
        assert!((block.rect.x - 72.0).abs() < 2.0);
        assert!(
            block.rect.y >= 71.0 && block.rect.y < 102.0,
            "turns {turns}: {:?}",
            block.rect
        );
        w.edit_text_block(doc.id, 0, block.id, block.revision, content("Hello again"))
            .unwrap();
        assert!(w.search(doc.id, "Привет".into()).unwrap().is_empty());
        let blocks = w.text_blocks(doc.id, 0).unwrap();
        assert_eq!(blocks.len(), 1);
        w.edit_text_block(
            doc.id,
            0,
            blocks[0].id,
            blocks[0].revision,
            json!({"type":"doc","content":[{"type":"paragraph"}]}),
        )
        .unwrap();
        assert!(w.text_blocks(doc.id, 0).unwrap().is_empty());
        w.undo(doc.id).unwrap();
        assert_eq!(w.search(doc.id, "Hello again".into()).unwrap().len(), 1);
        w.close(doc.id).unwrap();
    }
}
