mod common;

use common::{copy_to_temp, fixture, worker};
use pdf_core::{CoreError, DocId, DocWorker, RectPt, TextBlock};
use serde_json::{json, Value};

fn block(worker: &DocWorker, doc: DocId, text: &str) -> TextBlock {
    worker
        .text_blocks(doc, 0)
        .unwrap()
        .into_iter()
        .find(|block| {
            block
                .content
                .paragraphs
                .iter()
                .flat_map(|para| &para.runs)
                .any(|run| run.text.contains(text))
        })
        .unwrap()
}

fn paragraph(text: &str) -> Value {
    json!({"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":text}]}]})
}

fn intersects(a: RectPt, b: RectPt) -> bool {
    a.x < b.x + b.w && b.x < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h
}

#[test]
fn preview_reports_overlap_without_changing_document() {
    let worker = worker();
    let (dir, path) = copy_to_temp("text_blocks.pdf", "original.pdf");
    let initial_bytes = std::fs::read(&path).unwrap();
    let doc = worker.open(path.clone(), None).unwrap();
    let target = block(&worker, doc.id, "The quick brown fox");
    let below = block(&worker, doc.id, "Съешь же ещё");
    let content = paragraph(&"The quick brown fox walks across the wide green field. ".repeat(8));
    let preview = worker
        .preview_text_layout(doc.id, 0, target.id, target.revision, content)
        .unwrap();
    assert!(!preview.exceeds_page);
    assert!(intersects(preview.rect, below.rect));
    assert!(preview.overlaps.contains(&below.rect));
    let after = worker.info(doc.id).unwrap();
    assert_eq!(
        serde_json::to_value(&doc).unwrap(),
        serde_json::to_value(after).unwrap()
    );
    assert_eq!(std::fs::read(path).unwrap(), initial_bytes);
    assert!(std::fs::read_dir(dir.path()).unwrap().count() == 1);
    worker.close(doc.id).unwrap();
}

#[test]
fn preview_distinguishes_overflow_and_stale_revision() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    let target = block(&worker, doc.id, "Quarterly Report");
    let content = json!({"type":"doc","content":[{"type":"paragraph","content":[{
        "type":"text","text":"Heading",
        "marks":[{"type":"textStyle","attrs":{"fontSize":"500pt"}}]
    }]}]});
    let preview = worker
        .preview_text_layout(doc.id, 0, target.id, target.revision, content.clone())
        .unwrap();
    assert!(preview.exceeds_page);
    let result = worker.edit_text_block(doc.id, 0, target.id, target.revision, content.clone());
    assert!(
        matches!(result, Err(CoreError::InvalidRequest(message)) if message == "the text does not fit on the page")
    );
    let stale = worker.preview_text_layout(doc.id, 0, target.id, target.revision + 1, content);
    assert!(matches!(stale, Err(CoreError::Stale)));
    assert_eq!(worker.info(doc.id).unwrap().revision, doc.revision);
    worker.close(doc.id).unwrap();
}

#[test]
fn heading_and_list_text_remain_searchable_after_commit() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    let target = block(&worker, doc.id, "The quick brown fox");
    let content = json!({"type":"doc","content":[
        {"type":"heading","attrs":{"level":2},"content":[{"type":"text","text":"Overview"}]},
        {"type":"bulletList","content":[
            {"type":"listItem","content":[{"type":"paragraph","content":[{"type":"text","text":"First item"}]}]},
            {"type":"listItem","content":[{"type":"paragraph","content":[{"type":"text","text":"Second item"}]}]}
        ]}
    ]});
    let outcome = worker
        .edit_text_block(doc.id, 0, target.id, target.revision, content)
        .unwrap();
    assert_eq!(outcome.info.revision, doc.revision + 1);
    for term in ["Overview", "First item", "Second item", "•"] {
        assert!(
            !worker.search(doc.id, term.into()).unwrap().is_empty(),
            "missing {term}"
        );
    }
    assert_eq!(worker.search(doc.id, "•".into()).unwrap().len(), 2);
    worker.close(doc.id).unwrap();
}

#[test]
fn underline_is_read_back_and_removed_on_reedit() {
    let worker = worker();
    let (dir, path) = copy_to_temp("text_blocks.pdf", "original.pdf");
    let doc = worker.open(path, None).unwrap();
    let target = block(&worker, doc.id, "Quarterly Report");
    let underlined = json!({"type":"doc","content":[{"type":"paragraph","content":[{
        "type":"text","text":"Quarterly Results","marks":[{"type":"underline"}]
    }]}]});
    worker
        .edit_text_block(doc.id, 0, target.id, target.revision, underlined.clone())
        .unwrap();
    let edited = block(&worker, doc.id, "Quarterly Results");
    assert!(edited.content.paragraphs[0].runs[0].style.underline);
    let outcome = worker
        .edit_text_block(doc.id, 0, edited.id, edited.revision, underlined)
        .unwrap();
    assert_eq!(outcome.info.revision, edited.revision);

    let saved = dir.path().join("underlined.pdf");
    worker.save_as(doc.id, saved.clone()).unwrap();
    let pdf = lopdf::Document::load(saved).unwrap();
    let content = pdf.get_page_content(pdf.get_pages()[&1]);
    assert_eq!(
        String::from_utf8_lossy(&content)
            .matches("/PdfEditorUnderline")
            .count(),
        1
    );

    worker
        .edit_text_block(
            doc.id,
            0,
            edited.id,
            edited.revision,
            paragraph("Quarterly Results"),
        )
        .unwrap();
    let edited = block(&worker, doc.id, "Quarterly Results");
    assert!(!edited.content.paragraphs[0].runs[0].style.underline);
    let saved = dir.path().join("no-underline.pdf");
    worker.save_as(doc.id, saved.clone()).unwrap();
    let pdf = lopdf::Document::load(saved).unwrap();
    let content = pdf.get_page_content(pdf.get_pages()[&1]);
    assert!(!String::from_utf8_lossy(&content).contains("/PdfEditorUnderline"));
    worker.close(doc.id).unwrap();
}

#[test]
fn justified_block_keeps_both_edges_on_read_back() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    let target = block(&worker, doc.id, "The quick brown fox");
    let text = format!(
        "{} A short end.",
        "The quick brown fox walks across the wide green field. ".repeat(6)
    );
    let content = json!({"type":"doc","content":[{"type":"paragraph","attrs":{"textAlign":"justify"},
        "content":[{"type":"text","text":text}]
    }]});
    worker
        .edit_text_block(doc.id, 0, target.id, target.revision, content)
        .unwrap();
    let justified = block(&worker, doc.id, "The quick brown fox");
    assert_eq!(
        justified.content.paragraphs[0].align,
        pdf_core::Align::Justify,
        "{justified:?}"
    );
    worker.close(doc.id).unwrap();
}
