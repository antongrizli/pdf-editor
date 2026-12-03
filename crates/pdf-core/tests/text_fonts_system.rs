//! An installed face of the requested family is used without a substitution notice.

mod common;

use std::path::{Path, PathBuf};

use common::fixture;
use fonts::{FontClass, StaticFontSource};
use pdf_core::DocWorker;
use serde_json::json;

fn worker() -> DocWorker {
    let dir = std::env::var_os("PDFIUM_LIB_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/pdfium/lib"));
    // The bundled Sans, relabelled as the page's family, stands in for an installed font.
    let mut helvetica = fonts::bundled(FontClass::Sans, false, false);
    helvetica.family = "Helvetica".into();
    DocWorker::spawn_with_fonts(&dir, Box::new(StaticFontSource(vec![helvetica])))
        .expect("spawn pdfium worker")
}

#[test]
fn system_font_same_family_no_notice() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    let blocks = worker.text_blocks(doc.id, 3).unwrap();
    let block = &blocks[0];
    // Cyrillic is not in the page's WinAnsi Helvetica, so tier 1 cannot be used.
    let content = json!({
        "type": "doc",
        "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": "Страница" }] }]
    });
    let outcome = worker
        .edit_text_block(doc.id, 3, block.id, block.revision, content)
        .unwrap();
    assert_eq!(outcome.notices, []);
    let blocks = worker.text_blocks(doc.id, 3).unwrap();
    assert_eq!(blocks[0].content.paragraphs[0].runs[0].text, "Страница");
    worker.close(doc.id).unwrap();
}
