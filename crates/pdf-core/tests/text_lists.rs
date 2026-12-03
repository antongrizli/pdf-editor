mod common;

use common::{fixture, worker};
use pdf_core::TextBlock;
use serde_json::{json, Value};

fn item(text: &str, nested: Option<Value>) -> Value {
    let mut children = vec![json!({"type":"paragraph","content":[{"type":"text","text":text}]})];
    children.extend(nested);
    json!({"type":"listItem","content":children})
}

fn caption(w: &pdf_core::DocWorker, doc: pdf_core::DocId) -> TextBlock {
    w.text_blocks(doc, 0)
        .unwrap()
        .into_iter()
        .find(|b| {
            b.content
                .paragraphs
                .iter()
                .any(|p| p.runs.iter().any(|r| r.text.contains("Centered caption")))
        })
        .unwrap()
}

#[test]
fn nested_list_items_are_written_further_right_and_stay_searchable() {
    let w = worker();
    let doc = w.open(fixture("text_blocks.pdf"), None).unwrap();
    let block = caption(&w, doc.id);
    let inner =
        json!({"type":"orderedList","content":[item("Child one", None), item("Child two", None)]});
    let content = json!({"type":"doc","content":[
        {"type":"bulletList","content":[item("Parent item", Some(inner)), item("Second parent", None)]}
    ]});
    w.edit_text_block(doc.id, 0, block.id, block.revision, content)
        .unwrap();
    let x_of = |needle: &str| {
        let hits = w.search(doc.id, needle.into()).unwrap();
        assert_eq!(hits.len(), 1, "{needle}");
        hits[0].rects[0].x
    };
    let size = block.content.paragraphs[0].runs[0].style.size_pt;
    let (parent, child, second) = (
        x_of("Parent item"),
        x_of("Child one"),
        x_of("Second parent"),
    );
    assert!(
        child > parent + 1.2 * size,
        "nested text must be indented: {parent} vs {child}"
    );
    assert!(
        (second - parent).abs() < 0.5,
        "back at the outer level: {parent} vs {second}"
    );
    assert_eq!(x_of("Child two"), child);
    // The numbered marker restarts per level.
    assert!(!w.search(doc.id, "1.".into()).unwrap().is_empty());
}

#[test]
fn a_nested_list_edit_is_one_undo_step() {
    let w = worker();
    let doc = w.open(fixture("text_blocks.pdf"), None).unwrap();
    let block = caption(&w, doc.id);
    let inner = json!({"type":"bulletList","content":[item("Inner", None)]});
    let content = json!({"type":"doc","content":[{"type":"bulletList","content":[item("Outer", Some(inner))]}]});
    let out = w
        .edit_text_block(doc.id, 0, block.id, block.revision, content)
        .unwrap();
    assert!(out.info.can_undo);
    w.undo(doc.id).unwrap();
    assert!(!w
        .search(doc.id, "Centered caption".into())
        .unwrap()
        .is_empty());
    assert!(w.search(doc.id, "Outer".into()).unwrap().is_empty());
}
