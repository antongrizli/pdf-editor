//! Font substitution with no installed fonts: only the page's own and the bundled ones.

mod common;

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use common::fixture;
use pdf_core::{DocWorker, FontNotice};
use serde_json::json;

fn worker() -> DocWorker {
    static WORKER: OnceLock<DocWorker> = OnceLock::new();
    WORKER
        .get_or_init(|| {
            let dir = std::env::var_os("PDFIUM_LIB_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/pdfium/lib")
                });
            DocWorker::spawn_with_fonts(&dir, Box::new(fonts::NoSystemFonts))
                .expect("spawn pdfium worker")
        })
        .clone()
}

#[test]
fn missing_helvetica_uses_its_metric_twin_without_a_notice() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    let blocks = worker.text_blocks(doc.id, 3).unwrap();
    let block = &blocks[0];
    assert!(block.content.paragraphs[0].runs[0]
        .text
        .starts_with("Plain Helvetica"));
    let content = json!({
        "type": "doc",
        "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Страница" }] }]
    });
    let preview = worker
        .preview_text_layout(doc.id, 3, block.id, block.revision, content.clone())
        .unwrap();
    assert_eq!(worker.info(doc.id).unwrap().revision, doc.revision);
    let outcome = worker
        .edit_text_block(doc.id, 3, block.id, block.revision, content)
        .unwrap();
    // Helvetica's metric twin (Liberation Sans) draws Cyrillic and lays text out like the
    // original, so nothing needs reporting. Fonts without a twin still get a notice: see
    // `text_twins.rs`.
    assert_eq!(outcome.notices, Vec::<FontNotice>::new());
    assert_eq!(preview.notices, outcome.notices);
    let blocks = worker.text_blocks(doc.id, 3).unwrap();
    assert_eq!(blocks[0].content.paragraphs[0].runs[0].text, "Страница");
    worker.close(doc.id).unwrap();
}

#[test]
fn standard_helvetica_without_widths_edits_without_substitution() {
    let worker = worker();
    let (dir, path) = common::copy_to_temp("text_blocks.pdf", "original.pdf");
    let original = lopdf::Document::load(&path).unwrap();
    let original_fonts = original
        .get_page_fonts(original.get_pages()[&4])
        .unwrap()
        .len();
    let doc = worker.open(path, None).unwrap();
    let block = worker.text_blocks(doc.id, 3).unwrap().remove(0);
    let content = json!({"type": "doc", "content": [{"type": "paragraph", "content": [
        {"type": "text", "text": "Plain Helvetica paragraph corrected and extended with more text."}
    ]}]});
    let preview = worker
        .preview_text_layout(doc.id, 3, block.id, block.revision, content.clone())
        .unwrap();
    assert!(preview.notices.is_empty(), "{:?}", preview.notices);
    let outcome = worker
        .edit_text_block(doc.id, 3, block.id, block.revision, content)
        .unwrap();
    assert!(outcome.notices.is_empty(), "{:?}", outcome.notices);
    assert_eq!(
        worker.search(doc.id, "corrected".into()).unwrap()[0].page,
        3
    );
    let saved = dir.path().join("edited.pdf");
    worker.save_as(doc.id, saved.clone()).unwrap();
    let edited = lopdf::Document::load(saved).unwrap();
    assert_eq!(
        edited.get_page_fonts(edited.get_pages()[&4]).unwrap().len(),
        original_fonts
    );
    worker.close(doc.id).unwrap();
}
