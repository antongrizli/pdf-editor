mod common;

use std::collections::HashSet;
use std::path::PathBuf;

use common::{copy_to_temp, fixture, worker};
use lopdf::{dictionary, Document, Object};
use pdf_core::{
    ComplexReason, CoreError, DocId, DocInfo, DocWorker, RectPt, TextBlock, TextEditFaults,
    TileRequest,
};
use serde_json::{json, Value};

/// One unmarked paragraph; an empty `text` is an empty paragraph.
fn para(text: &str) -> Value {
    if text.is_empty() {
        return json!({ "type": "doc", "content": [{ "type": "paragraph" }] });
    }
    json!({
        "type": "doc",
        "content": [{ "type": "paragraph", "content": [{ "type": "text", "text": text }] }]
    })
}

fn block_text(block: &TextBlock) -> String {
    block
        .content
        .paragraphs
        .iter()
        .map(|paragraph| {
            paragraph
                .runs
                .iter()
                .map(|run| run.text.as_str())
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn find_in<'a>(blocks: &'a [TextBlock], needle: &str) -> Option<&'a TextBlock> {
    blocks
        .iter()
        .find(|block| block_text(block).contains(needle))
}

fn find(worker: &DocWorker, doc: DocId, page: u32, needle: &str) -> TextBlock {
    let blocks = worker.text_blocks(doc, page).unwrap();
    find_in(&blocks, needle)
        .unwrap_or_else(|| {
            let texts: Vec<_> = blocks.iter().map(block_text).collect();
            panic!("no block contains {needle:?}: {texts:#?}")
        })
        .clone()
}

fn hits(worker: &DocWorker, doc: DocId, text: &str) -> Vec<u32> {
    worker
        .search(doc, text.into())
        .unwrap()
        .into_iter()
        .map(|hit| hit.page)
        .collect()
}

fn near(a: f32, b: f32, tolerance: f32) -> bool {
    (a - b).abs() <= tolerance
}

/// Edits the block containing `needle` with `content`, at the document's current revision.
fn edit(
    worker: &DocWorker,
    doc: DocId,
    page: u32,
    needle: &str,
    content: Value,
) -> Result<pdf_core::TextEditOutcome, CoreError> {
    let block = find(worker, doc, page, needle);
    worker.edit_text_block(doc, page, block.id, block.revision, content)
}

#[test]
fn edit_single_line_same_font() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    let before = find(&worker, doc.id, 0, "Quarterly Report");
    let outcome = edit(
        &worker,
        doc.id,
        0,
        "Quarterly Report",
        para("Quarterly Results"),
    )
    .unwrap();
    assert_eq!(outcome.notices, []);
    assert!(outcome.info.dirty && outcome.info.can_undo && !outcome.info.can_redo);
    assert_eq!(outcome.info.revision, doc.revision + 1);

    let block = find(&worker, doc.id, 0, "Quarterly Results");
    assert_eq!(block_text(&block), "Quarterly Results");
    let style = &block.content.paragraphs[0].runs[0].style;
    assert!(style.bold, "{style:?}");
    assert!(near(style.size_pt, 20.0, 0.1), "{style:?}");
    // The pen starts at x = 72; the ink box starts after bold 'Q's 1.16 pt side bearing, and
    // the new text starts exactly where the old ink did.
    assert!(near(block.rect.x, 72.0, 1.5), "{block:?}");
    assert!(
        near(block.rect.x, before.rect.x, 0.05),
        "{before:?}\n{block:?}"
    );
    assert!(
        near(block.rect.y, before.rect.y, 0.5),
        "{before:?}\n{block:?}"
    );
    assert!(block.editable, "{:?}", block.reasons);
    worker.close(doc.id).unwrap();
}

#[test]
fn encrypted_doc_text_edit_undo_redo() {
    let worker = worker();
    let (dir, path) = copy_to_temp("encrypted.pdf", "protected.pdf");
    let original = std::fs::read(&path).unwrap();
    let doc = worker.open(path.clone(), Some("secret".into())).unwrap();
    let before = find(&worker, doc.id, 0, "Page one alpha");
    assert!(before.editable, "{:?}", before.reasons);
    let outcome = edit(&worker, doc.id, 0, "Page one alpha", para("Page one beta")).unwrap();
    assert!(outcome.info.encrypted && outcome.info.dirty && outcome.info.can_undo);
    assert_eq!(hits(&worker, doc.id, "Page one beta"), [0]);
    assert!(hits(&worker, doc.id, "Page one alpha").is_empty());

    let undone = worker.undo(doc.id).unwrap();
    assert!(!undone.dirty && undone.can_redo);
    assert_eq!(hits(&worker, doc.id, "Page one alpha"), [0]);
    assert!(hits(&worker, doc.id, "Page one beta").is_empty());
    let restored_path = dir.path().join("restored.pdf");
    let saved = worker.save_as(doc.id, restored_path.clone()).unwrap();
    assert!(!saved.encryption_dropped);
    assert!(matches!(
        worker.open(restored_path, None),
        Err(CoreError::PasswordRequired)
    ));
    worker.redo(doc.id).unwrap();
    assert_eq!(hits(&worker, doc.id, "Page one beta"), [0]);
    assert_eq!(std::fs::read(&path).unwrap(), original);
}

#[test]
fn owner_only_doc_text_edit() {
    let worker = worker();
    let doc = worker.open(fixture("owner_only.pdf"), None).unwrap();
    assert!(doc.encrypted);
    edit(&worker, doc.id, 0, "Page one alpha", para("Page one beta")).unwrap();
    assert_eq!(hits(&worker, doc.id, "Page one beta"), [0]);
    assert!(hits(&worker, doc.id, "Page one alpha").is_empty());
}

#[test]
fn save_after_encrypted_edit_reports_encryption_dropped() {
    let worker = worker();
    let (_dir, path) = copy_to_temp("encrypted.pdf", "protected.pdf");
    let original = std::fs::read(&path).unwrap();
    let doc = worker.open(path.clone(), Some("secret".into())).unwrap();
    edit(&worker, doc.id, 0, "Page one alpha", para("Page one beta")).unwrap();

    let saved = worker.save(doc.id).unwrap();
    assert!(saved.encryption_dropped);
    assert_eq!(std::fs::read(saved.backup.unwrap()).unwrap(), original);
    let reopened = worker.open(path, None).unwrap();
    assert!(!reopened.encrypted);
    assert_eq!(hits(&worker, reopened.id, "Page one beta"), [0]);
}

// The fixture's standard-14 Helvetica has no /Widths; it is measured with the built-in
// Core-14 metrics. This worker may also see host fonts, so it only pins "no notice"; the proof
// that the page font itself is reused with no installed fonts is
// `text_fonts::standard_helvetica_without_widths_edits_without_substitution`.
#[test]
fn standard_helvetica_block_edit_has_no_notice() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    let outcome = edit(
        &worker,
        doc.id,
        3,
        "Plain Helvetica",
        para("Plain Helvetica text"),
    )
    .unwrap();
    assert_eq!(outcome.notices, []);
    let block = find(&worker, doc.id, 3, "Plain Helvetica text");
    assert_eq!(block_text(&block), "Plain Helvetica text");
    assert!(hits(&worker, doc.id, "paragraph for tier one").is_empty());
    worker.close(doc.id).unwrap();
}

/// A one-page copy of `three_pages.pdf` whose only text is `text` in a WinAnsi Helvetica with
/// explicit widths, so the page's own simple font can write any WinAnsi character.
fn simple_font_fixture(dir: &std::path::Path, text: &str) -> std::path::PathBuf {
    let path = dir.join("simple.pdf");
    let mut doc = Document::load(fixture("three_pages.pdf")).unwrap();
    let page = doc.get_pages()[&1];
    let mut widths = vec![Object::Integer(556); 95];
    widths[0] = Object::Integer(278);
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding", "FirstChar" => 32, "LastChar" => 126,
        "Widths" => widths,
    });
    let content = format!("BT /F1 12 Tf 72 700 Td ({text}) Tj ET");
    let stream = doc.add_object(lopdf::Stream::new(dictionary! {}, content.into_bytes()));
    let page = doc.get_dictionary_mut(page).unwrap();
    page.set(
        "Resources",
        dictionary! { "Font" => dictionary! { "F1" => font } },
    );
    page.set("Contents", vec![Object::Reference(stream)]);
    doc.save(&path).unwrap();
    path
}

fn misleading_to_unicode_fixture(dir: &std::path::Path) -> std::path::PathBuf {
    let path = simple_font_fixture(dir, "Hello World");
    let mut doc = Document::load(&path).unwrap();
    let page = doc.get_pages()[&1];
    let font = doc
        .get_dictionary(page)
        .unwrap()
        .get(b"Resources")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"Font")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"F1")
        .unwrap()
        .as_reference()
        .unwrap();
    // The editor uses WinAnsi to write X, while PDFium reads that code as Z.
    let cmap = b"/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
        /CIDSystemInfo <</Registry (Adobe) /Ordering (UCS) /Supplement 0>> def\n\
        /CMapName /Test-UCS def\n/CMapType 2 def\n\
        1 begincodespacerange\n<00> <FF>\nendcodespacerange\n\
        1 beginbfchar\n<58> <005A>\nendbfchar\n\
        endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n";
    let to_unicode = doc.add_object(lopdf::Stream::new(dictionary! {}, cmap.to_vec()));
    doc.get_dictionary_mut(font)
        .unwrap()
        .set("ToUnicode", to_unicode);
    doc.save(&path).unwrap();
    path
}

#[test]
fn failed_read_back_retries_without_original_font() {
    let worker = worker();
    let dir = tempfile::TempDir::new().unwrap();
    let doc = worker
        .open(misleading_to_unicode_fixture(dir.path()), None)
        .unwrap();
    let result = edit(&worker, doc.id, 0, "Hello World", para("Hello X World")).unwrap();
    assert_eq!(result.info.revision, doc.revision + 1);
    assert!(hits(&worker, doc.id, "Hello Z World").is_empty());
    assert_eq!(hits(&worker, doc.id, "Hello X World"), [0]);
    assert!(!worker.undo(doc.id).unwrap().can_undo);
    assert_eq!(hits(&worker, doc.id, "Hello World"), [0]);
    worker.redo(doc.id).unwrap();
    assert_eq!(hits(&worker, doc.id, "Hello X World"), [0]);
    worker.close(doc.id).unwrap();
}

#[test]
fn tier_one_simple_font_with_widths_writes_one_byte_codes() {
    let worker = worker();
    let dir = tempfile::TempDir::new().unwrap();
    let path = simple_font_fixture(dir.path(), "Hello World");
    let doc = worker.open(path, None).unwrap();
    let outcome = edit(&worker, doc.id, 0, "Hello World", para("Hello (new) World")).unwrap();
    assert_eq!(outcome.notices, []);
    let block = find(&worker, doc.id, 0, "Hello (new) World");
    assert_eq!(block_text(&block), "Hello (new) World");
    let saved = dir.path().join("saved.pdf");
    worker.save_as(doc.id, saved.clone()).unwrap();
    worker.close(doc.id).unwrap();

    // The page's own font wrote the text: no font was embedded.
    let saved = Document::load(saved).unwrap();
    let page = saved.page_iter().next().unwrap();
    let fonts = saved.get_page_fonts(page).unwrap();
    assert_eq!(fonts.len(), 1, "{:?}", fonts.keys().collect::<Vec<_>>());
    let content = String::from_utf8_lossy(&saved.get_page_content(page)).into_owned();
    assert!(content.contains("(Hello \\(new\\) World) Tj"), "{content}");
}

#[test]
fn longer_text_reflows_within_width() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    let before = find(&worker, doc.id, 0, "The quick brown fox");
    let text = format!("{} Then it rests.", block_text(&before));
    edit(&worker, doc.id, 0, "The quick brown fox", para(&text)).unwrap();
    let after = find(&worker, doc.id, 0, "Then it rests.");
    assert_eq!(block_text(&after), text);
    assert!(
        near(after.rect.x, before.rect.x, 1.0),
        "{before:?}\n{after:?}"
    );
    assert!(
        near(after.rect.w, before.rect.w, 1.0),
        "{before:?}\n{after:?}"
    );
    let growth = after.rect.h - before.rect.h;
    let lines = (growth / before.line_height_pt).round();
    assert!(lines >= 0.0, "{before:?}\n{after:?}");
    assert!(
        near(growth, lines * before.line_height_pt, 1.0),
        "{before:?}\n{after:?}"
    );
    worker.close(doc.id).unwrap();
}

#[test]
fn undo_and_redo_text_edit() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    edit(
        &worker,
        doc.id,
        0,
        "Quarterly Report",
        para("Quarterly Results"),
    )
    .unwrap();

    let undone = worker.undo(doc.id).unwrap();
    assert!(!undone.dirty && !undone.can_undo && undone.can_redo);
    let blocks = worker.text_blocks(doc.id, 0).unwrap();
    assert!(find_in(&blocks, "Quarterly Report").is_some());
    assert!(find_in(&blocks, "Quarterly Results").is_none());

    let redone = worker.redo(doc.id).unwrap();
    assert!(redone.dirty && redone.can_undo && !redone.can_redo);
    let blocks = worker.text_blocks(doc.id, 0).unwrap();
    assert!(find_in(&blocks, "Quarterly Results").is_some());
    assert!(find_in(&blocks, "Quarterly Report").is_none());
    worker.close(doc.id).unwrap();
}

#[test]
fn stale_revision_is_refused() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    edit(
        &worker,
        doc.id,
        0,
        "Quarterly Report",
        para("Quarterly Results"),
    )
    .unwrap();
    let before = worker.info(doc.id).unwrap();
    let block = find(&worker, doc.id, 0, "Centered caption");
    let result = worker.edit_text_block(
        doc.id,
        0,
        block.id,
        block.revision - 1,
        para("Other caption"),
    );
    assert!(matches!(result, Err(CoreError::Stale)), "{result:?}");
    let after = worker.info(doc.id).unwrap();
    assert_eq!(after.revision, before.revision);
    assert_eq!(
        (after.dirty, after.can_undo, after.can_redo),
        (before.dirty, before.can_undo, before.can_redo)
    );
    assert!(find_in(&worker.text_blocks(doc.id, 0).unwrap(), "Centered caption").is_some());
    worker.close(doc.id).unwrap();
}

#[test]
fn complex_block_is_refused() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    let table = find(&worker, doc.id, 0, "Rotated note");
    assert!(!table.editable);
    let result = worker.edit_text_block(doc.id, 0, table.id, table.revision, para("Plum"));
    assert!(
        matches!(&result, Err(CoreError::InvalidRequest(message)) if message == "this block can't be edited in place"),
        "{result:?}"
    );
    let missing = worker.edit_text_block(doc.id, 0, 999, doc.revision, para("Plum"));
    assert!(
        matches!(&missing, Err(CoreError::InvalidRequest(message)) if message == "no such text block"),
        "{missing:?}"
    );
    let info = worker.info(doc.id).unwrap();
    assert_eq!(info.revision, doc.revision);
    assert!(!info.dirty && !info.can_undo);
    worker.close(doc.id).unwrap();
}

#[test]
fn text_no_font_can_draw_is_refused_unchanged() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    // Latin and Cyrillic only (spec §3): neither the page nor the bundled fonts draw CJK.
    let result = edit(
        &worker,
        doc.id,
        0,
        "Quarterly Report",
        para("Quarterly 報告"),
    );
    assert!(
        matches!(&result, Err(CoreError::InvalidRequest(message)) if message.contains("cannot draw")),
        "{result:?}"
    );
    let info = worker.info(doc.id).unwrap();
    assert_eq!(info.revision, doc.revision);
    assert!(!info.dirty && !info.can_undo);
    assert_eq!(hits(&worker, doc.id, "Quarterly Report"), [0]);
    worker.close(doc.id).unwrap();
}

/// What the editor sends back for a block it did not change.
fn block_to_doc(block: &TextBlock) -> Value {
    let paragraphs: Vec<Value> = block
        .content
        .paragraphs
        .iter()
        .map(|paragraph| {
            let align = serde_json::to_value(paragraph.align).unwrap();
            let text: String = paragraph.runs.iter().map(|run| run.text.as_str()).collect();
            json!({
                "type": "paragraph",
                "attrs": { "textAlign": align },
                "content": [{ "type": "text", "text": text }]
            })
        })
        .collect();
    json!({ "type": "doc", "content": paragraphs })
}

#[test]
fn unchanged_content_is_a_no_op() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    let block = find(&worker, doc.id, 0, "Quarterly Report");
    let outcome = worker
        .edit_text_block(doc.id, 0, block.id, block.revision, block_to_doc(&block))
        .unwrap();
    assert_eq!(outcome.notices, []);
    assert_eq!(outcome.info.revision, doc.revision);
    assert!(!outcome.info.dirty && !outcome.info.can_undo);
    worker.close(doc.id).unwrap();
}

#[test]
fn empty_content_deletes_block_and_undo_restores() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    let outcome = edit(&worker, doc.id, 0, "Centered caption", para("")).unwrap();
    assert!(outcome.info.dirty && outcome.info.can_undo);
    let blocks = worker.text_blocks(doc.id, 0).unwrap();
    assert!(find_in(&blocks, "Centered").is_none());
    assert!(hits(&worker, doc.id, "Centered caption").is_empty());
    // The rest of the page is still there.
    assert!(find_in(&blocks, "Quarterly Report").is_some());

    worker.undo(doc.id).unwrap();
    assert!(find_in(&worker.text_blocks(doc.id, 0).unwrap(), "Centered caption").is_some());
    assert_eq!(hits(&worker, doc.id, "Centered caption"), [0]);
    worker.close(doc.id).unwrap();
}

#[test]
fn search_sees_new_text_not_old() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    edit(
        &worker,
        doc.id,
        0,
        "Quarterly Report",
        para("Quarterly Results"),
    )
    .unwrap();
    assert_eq!(hits(&worker, doc.id, "Results"), [0]);
    assert!(hits(&worker, doc.id, "Quarterly Report").is_empty());
    worker.close(doc.id).unwrap();
}

fn render(worker: &DocWorker, doc: DocId, page: u32) -> image::RgbaImage {
    let info = worker.info(doc).unwrap();
    let page_info = &info.pages[page as usize];
    let png = worker
        .render_tile(TileRequest {
            doc,
            page,
            scale: 2.0,
            x: 0,
            y: 0,
            w: (page_info.width_pt * 2.0).ceil() as u32,
            h: (page_info.height_pt * 2.0).ceil() as u32,
        })
        .unwrap();
    image::load_from_memory(&png).unwrap().to_rgba8()
}

fn union(a: RectPt, b: RectPt) -> RectPt {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    RectPt {
        x,
        y,
        w: (a.x + a.w).max(b.x + b.w) - x,
        h: (a.y + a.h).max(b.y + b.h) - y,
    }
}

#[test]
fn pixels_outside_edited_region_unchanged() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    let old = find(&worker, doc.id, 0, "The quick brown fox");
    let before = render(&worker, doc.id, 0);
    let text = block_text(&old).replace("lazy dog", "sleepy cat");
    edit(&worker, doc.id, 0, "The quick brown fox", para(&text)).unwrap();
    let new = find(&worker, doc.id, 0, "sleepy cat");
    let after = render(&worker, doc.id, 0);
    assert_eq!(before.dimensions(), after.dimensions());

    let region = union(old.rect, new.rect);
    let (left, top) = ((region.x - 2.0) * 2.0, (region.y - 2.0) * 2.0);
    let (right, bottom) = (
        (region.x + region.w + 2.0) * 2.0,
        (region.y + region.h + 2.0) * 2.0,
    );
    let mut changed_inside = 0;
    for (x, y, pixel) in before.enumerate_pixels() {
        let diff = pixel
            .0
            .iter()
            .zip(after.get_pixel(x, y).0)
            .map(|(a, b)| a.abs_diff(b))
            .max()
            .unwrap();
        let (fx, fy) = (x as f32, y as f32);
        let inside =
            fx >= left.floor() && fx < right.ceil() && fy >= top.floor() && fy < bottom.ceil();
        if inside {
            changed_inside += usize::from(diff > 2);
        } else {
            assert!(
                diff <= 2,
                "pixel ({x}, {y}) changed by {diff} outside {region:?}"
            );
        }
    }
    assert!(changed_inside > 0);
    worker.close(doc.id).unwrap();
}

/// `object` with references followed (skipping `/Parent`), for comparing two documents.
fn resolved(doc: &Document, object: &Object, depth: usize) -> String {
    if depth > 24 {
        return "…".into();
    }
    match object {
        Object::Reference(id) => match doc.get_object(*id) {
            Ok(target) => resolved(doc, target, depth + 1),
            Err(_) => "missing".into(),
        },
        Object::Array(items) => format!(
            "[{}]",
            items
                .iter()
                .map(|item| resolved(doc, item, depth + 1))
                .collect::<Vec<_>>()
                .join(" ")
        ),
        Object::Dictionary(dict) => {
            let mut entries: Vec<_> = dict
                .iter()
                .filter(|(key, _)| key.as_slice() != b"Parent")
                .map(|(key, value)| {
                    format!(
                        "/{} {}",
                        String::from_utf8_lossy(key),
                        resolved(doc, value, depth + 1)
                    )
                })
                .collect();
            entries.sort();
            format!("<<{}>>", entries.join(" "))
        }
        Object::Stream(stream) => {
            let content = stream
                .decompressed_content()
                .unwrap_or_else(|_| stream.content.clone());
            format!(
                "{} stream {:?}",
                resolved(doc, &Object::Dictionary(stream.dict.clone()), depth),
                content
            )
        }
        other => format!("{other:?}"),
    }
}

fn page_snapshot(doc: &Document, page: usize) -> (Vec<u8>, String) {
    let id = doc.page_iter().nth(page).unwrap();
    let dict = doc.get_dictionary(id).unwrap();
    let resources = dict
        .get(b"Resources")
        .map(|resources| resolved(doc, resources, 0))
        .unwrap_or_default();
    (doc.get_page_content(id), resources)
}

fn field_count(doc: &Document) -> Option<usize> {
    let catalog = doc.catalog().ok()?;
    let form = catalog.get_deref(b"AcroForm", doc).ok()?.as_dict().ok()?;
    Some(form.get_deref(b"Fields", doc).ok()?.as_array().ok()?.len())
}

#[test]
fn other_pages_and_forms_are_byte_identical() {
    let worker = worker();
    let (dir, path) = copy_to_temp("text_blocks.pdf", "text.pdf");
    let doc = worker.open(path.clone(), None).unwrap();
    edit(
        &worker,
        doc.id,
        0,
        "Quarterly Report",
        para("Quarterly Results"),
    )
    .unwrap();
    let saved = dir.path().join("saved.pdf");
    worker.save_as(doc.id, saved.clone()).unwrap();
    worker.close(doc.id).unwrap();

    let original = Document::load(&path).unwrap();
    let edited = Document::load(&saved).unwrap();
    let count = original.get_pages().len();
    assert_eq!(edited.get_pages().len(), count);
    assert_ne!(page_snapshot(&original, 0).0, page_snapshot(&edited, 0).0);
    for page in 1..count {
        assert!(
            page_snapshot(&original, page) == page_snapshot(&edited, page),
            "page {page} changed"
        );
    }
    assert_eq!(field_count(&original), field_count(&edited));
}

#[test]
fn original_file_untouched_until_save() {
    let worker = worker();
    let (dir, path) = copy_to_temp("text_blocks.pdf", "text.pdf");
    let bytes0 = std::fs::read(&path).unwrap();
    let doc = worker.open(path.clone(), None).unwrap();
    edit(
        &worker,
        doc.id,
        0,
        "Quarterly Report",
        para("Quarterly Results"),
    )
    .unwrap();
    worker.undo(doc.id).unwrap();
    worker.redo(doc.id).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), bytes0);
    worker.save_as(doc.id, dir.path().join("copy.pdf")).unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), bytes0);
    worker.close(doc.id).unwrap();

    let doc = worker.open(path.clone(), None).unwrap();
    edit(
        &worker,
        doc.id,
        0,
        "Quarterly Report",
        para("Quarterly Results"),
    )
    .unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), bytes0);
    let outcome = worker.save(doc.id).unwrap();
    assert_ne!(std::fs::read(&path).unwrap(), bytes0);
    assert_eq!(std::fs::read(outcome.backup.unwrap()).unwrap(), bytes0);
    worker.close(doc.id).unwrap();
}

#[test]
fn edit_on_rotated_cropped_page_stays_in_place() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    let before = find(&worker, doc.id, 1, "Rotated page text");
    assert!(before.editable, "{:?}", before.reasons);
    edit(
        &worker,
        doc.id,
        1,
        "Rotated page text",
        para("Rotated page"),
    )
    .unwrap();
    let blocks = worker.text_blocks(doc.id, 1).unwrap();
    let after = blocks
        .iter()
        .find(|block| block_text(block) == "Rotated page")
        .unwrap_or_else(|| panic!("{blocks:#?}"));
    assert!(after.editable, "{:?}", after.reasons);
    assert!(!after.reasons.contains(&pdf_core::ComplexReason::Rotated));
    assert!(
        near(after.rect.x, before.rect.x, 1.0),
        "{before:?}\n{after:?}"
    );
    assert!(
        near(after.rect.y, before.rect.y, 1.0),
        "{before:?}\n{after:?}"
    );
    worker.close(doc.id).unwrap();
}

/// Edits `latin_subset.pdf` to Cyrillic and saves it; returns the saved path.
fn cyrillic_subset_edit(worker: &DocWorker) -> (tempfile::TempDir, std::path::PathBuf) {
    let (dir, path) = copy_to_temp("latin_subset.pdf", "latin.pdf");
    let doc = worker.open(path, None).unwrap();
    let outcome = edit(worker, doc.id, 0, "Hello World", para("Привет, мир")).unwrap();
    assert_eq!(outcome.notices, []);
    let saved = dir.path().join("cyrillic.pdf");
    worker.save_as(doc.id, saved.clone()).unwrap();
    worker.close(doc.id).unwrap();
    (dir, saved)
}

#[test]
fn cyrillic_into_latin_subset_reads_back() {
    let worker = worker();
    let (_dir, saved) = cyrillic_subset_edit(&worker);
    let doc = worker.open(saved, None).unwrap();
    let block = find(&worker, doc.id, 0, "Привет");
    assert_eq!(block_text(&block), "Привет, мир");
    assert!(block.editable, "{:?}", block.reasons);
    assert!(hits(&worker, doc.id, "Hello World").is_empty());
    worker.close(doc.id).unwrap();
}

#[test]
fn subset_embedding_keeps_files_small() {
    let worker = worker();
    let (_dir, saved) = cyrillic_subset_edit(&worker);
    let original = std::fs::metadata(fixture("latin_subset.pdf"))
        .unwrap()
        .len();
    let size = std::fs::metadata(saved).unwrap().len();
    assert!(size < original + 60_000, "{size} vs {original}");
}

#[test]
fn saved_edit_is_searchable_after_reopen() {
    let worker = worker();
    let (dir, path) = copy_to_temp("text_blocks.pdf", "text.pdf");
    let doc = worker.open(path, None).unwrap();
    edit(
        &worker,
        doc.id,
        0,
        "Quarterly Report",
        para("Quarterly Results"),
    )
    .unwrap();
    let saved = dir.path().join("saved.pdf");
    worker.save_as(doc.id, saved.clone()).unwrap();
    worker.close(doc.id).unwrap();

    let reopened = worker.open(saved, None).unwrap();
    assert_eq!(hits(&worker, reopened.id, "Quarterly Results"), [0]);
    assert!(hits(&worker, reopened.id, "Quarterly Report").is_empty());
    let pages: HashSet<u32> = hits(&worker, reopened.id, "Centered caption")
        .into_iter()
        .collect();
    assert_eq!(pages, HashSet::from([0]));
    worker.close(reopened.id).unwrap();
}

#[test]
fn edit_can_overlap_the_next_block_without_losing_its_text() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    let before = find(&worker, doc.id, 0, "The quick brown fox");
    let below = find(&worker, doc.id, 0, "Съешь же ещё");
    let text = format!(
        "{}{} The replacement ends here.",
        block_text(&before),
        " The quick brown fox walks across the wide green field.".repeat(5),
    );
    let result = edit(&worker, doc.id, 0, "The quick brown fox", para(&text)).unwrap();
    assert_eq!(result.info.revision, doc.revision + 1);
    assert!(result.info.can_undo && result.info.dirty);
    assert_eq!(hits(&worker, doc.id, "Съешь же ещё"), [0]);
    assert!(before.rect.y + before.rect.h < below.rect.y);
    let ending = worker
        .search(doc.id, "The replacement ends here.".into())
        .unwrap();
    assert_eq!(ending.len(), 1);
    assert_eq!(ending[0].page, 0);
    assert!(ending[0].rects.iter().any(|rect| rect.y >= below.rect.y));
    worker.close(doc.id).unwrap();
}

#[test]
fn overlapping_identical_text_objects_can_be_committed() {
    let worker = worker();
    let dir = tempfile::TempDir::new().unwrap();
    let path = simple_font_fixture(dir.path(), "Hello World");
    let mut source = Document::load(&path).unwrap();
    let page = source.get_pages()[&1];
    // The first replacement run is 20 glyphs, each 556/1000 em at 12 pt. The second
    // starts at exactly the same position as the existing Duplicate object.
    source
        .change_page_content(
            page,
            b"BT /F1 12 Tf 72 700 Td (Hello World) Tj ET\n\
              BT /F1 12 Tf 205.44 700 Td (Duplicate) Tj ET\n"
                .to_vec(),
        )
        .unwrap();
    source.save(&path).unwrap();

    let doc = worker.open(path, None).unwrap();
    let before = find(&worker, doc.id, 0, "Hello World");
    assert_eq!(block_text(&before).trim(), "Hello World");
    assert_eq!(hits(&worker, doc.id, "Duplicate"), [0]);
    let replacement = json!({
        "type": "doc", "content": [{ "type": "paragraph", "content": [
            { "type": "text", "text": "ABCDEFGHIJKLMNOPQRST", "marks": [
                { "type": "textStyle", "attrs": { "color": "#ff0000" } }
            ] },
            { "type": "text", "text": "Duplicate" }
        ] }]
    });
    let result = worker
        .edit_text_block(doc.id, 0, before.id, before.revision, replacement)
        .unwrap();
    assert_eq!(result.info.revision, doc.revision + 1);
    assert_eq!(hits(&worker, doc.id, "ABCDEFGHIJKLMNOPQRST"), [0]);
    assert_eq!(hits(&worker, doc.id, "Duplicate"), [0]);
    worker.close(doc.id).unwrap();
}

#[test]
fn edit_that_exceeds_the_page_preserves_document_and_redo() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    edit(
        &worker,
        doc.id,
        0,
        "Quarterly Report",
        para("Quarterly Results"),
    )
    .unwrap();
    let before = worker.undo(doc.id).unwrap();
    assert!(before.can_redo);
    let before_pixels = render(&worker, doc.id, 0);

    let result = edit(
        &worker,
        doc.id,
        0,
        "Quarterly Report",
        para(&"The replacement would run off the page. ".repeat(150)),
    );
    assert!(
        matches!(&result, Err(CoreError::InvalidRequest(message)) if message == "the text does not fit on the page"),
        "{result:?}"
    );
    let after = worker.info(doc.id).unwrap();
    assert_eq!(after.revision, before.revision);
    assert_eq!(after.dirty, before.dirty);
    assert_eq!(after.can_undo, before.can_undo);
    assert_eq!(after.can_redo, before.can_redo);
    assert_eq!(render(&worker, doc.id, 0), before_pixels);
    assert_eq!(hits(&worker, doc.id, "Quarterly Report"), [0]);
    assert!(hits(&worker, doc.id, "The replacement").is_empty());

    worker.redo(doc.id).unwrap();
    assert_eq!(hits(&worker, doc.id, "Quarterly Results"), [0]);
    worker.close(doc.id).unwrap();
}

#[test]
fn typo_fix_uses_the_slot_preserving_path() {
    let worker = worker();
    let dir = tempfile::TempDir::new().unwrap();
    let path = simple_font_fixture(dir.path(), "Left column text");
    let original = Document::load(&path).unwrap();
    let (count, _) = contents_and_editor_sections(&original, 0);
    let doc = worker.open(path, None).unwrap();
    edit(
        &worker,
        doc.id,
        0,
        "Left column text",
        para("Left colunm text"),
    )
    .unwrap();
    assert_eq!(hits(&worker, doc.id, "Left colunm text"), [0]);
    let saved = dir.path().join("saved.pdf");
    worker.save_as(doc.id, saved.clone()).unwrap();
    assert_eq!(
        contents_and_editor_sections(&Document::load(saved).unwrap(), 0),
        (count, 0)
    );
    worker.close(doc.id).unwrap();
}

fn contents_and_editor_sections(doc: &Document, page: u32) -> (usize, usize) {
    let id = doc.get_pages()[&(page + 1)];
    let contents = doc.get_page_contents(id).len();
    let bytes = doc.get_page_content(id);
    let marks = String::from_utf8_lossy(&bytes)
        .matches("/PdfEditorBlock")
        .count();
    (contents, marks)
}

#[test]
fn reediting_own_block_replaces_its_section() {
    let worker = worker();
    let (dir, path) = copy_to_temp("text_blocks.pdf", "text.pdf");
    let doc = worker.open(path, None).unwrap();
    edit(
        &worker,
        doc.id,
        0,
        "Quarterly Report",
        para("Quarterly Results"),
    )
    .unwrap();
    edit(
        &worker,
        doc.id,
        0,
        "Centered caption",
        para("Revised caption text"),
    )
    .unwrap();
    let first = dir.path().join("first.pdf");
    worker.save_as(doc.id, first.clone()).unwrap();
    let (first_count, first_marks) =
        contents_and_editor_sections(&Document::load(first).unwrap(), 0);
    assert_eq!(first_marks, 2);

    edit(
        &worker,
        doc.id,
        0,
        "Quarterly Results",
        para("Quarterly financial results"),
    )
    .unwrap();
    assert_eq!(hits(&worker, doc.id, "Quarterly financial results"), [0]);
    assert_eq!(hits(&worker, doc.id, "Revised caption text"), [0]);
    let second = dir.path().join("second.pdf");
    worker.save_as(doc.id, second.clone()).unwrap();
    assert_eq!(
        contents_and_editor_sections(&Document::load(second).unwrap(), 0),
        (first_count, first_marks)
    );

    worker.undo(doc.id).unwrap();
    assert_eq!(hits(&worker, doc.id, "Quarterly Results"), [0]);
    assert_eq!(hits(&worker, doc.id, "Revised caption text"), [0]);
    worker.undo(doc.id).unwrap();
    assert_eq!(hits(&worker, doc.id, "Quarterly Results"), [0]);
    assert_eq!(hits(&worker, doc.id, "Centered caption"), [0]);
    assert!(!worker.undo(doc.id).unwrap().can_undo);
    assert_eq!(hits(&worker, doc.id, "Quarterly Report"), [0]);
    assert_eq!(hits(&worker, doc.id, "Centered caption"), [0]);
    worker.redo(doc.id).unwrap();
    worker.redo(doc.id).unwrap();
    worker.redo(doc.id).unwrap();
    assert_eq!(hits(&worker, doc.id, "Quarterly financial results"), [0]);
    assert_eq!(hits(&worker, doc.id, "Revised caption text"), [0]);
    worker.close(doc.id).unwrap();
}

/// `text` drawn twice: at (72, 700) and again `dx` pt to the right, as fake-bold does.
fn overprinted_fixture(dir: &std::path::Path, first: &str, second: &str, dx: f32) -> PathBuf {
    let path = simple_font_fixture(dir, first);
    let mut source = Document::load(&path).unwrap();
    let page = source.get_pages()[&1];
    let content = format!(
        "BT /F1 12 Tf 72 700 Td ({first}) Tj ET\nBT /F1 12 Tf {} 700 Td ({second}) Tj ET\n",
        72.0 + dx
    );
    source
        .change_page_content(page, content.into_bytes())
        .unwrap();
    source.save(&path).unwrap();
    path
}

/// Everything an edit attempt must leave alone when it is refused.
fn snapshot(worker: &DocWorker, doc: DocId) -> (DocInfo, u64, image::RgbaImage) {
    (
        worker.info(doc).unwrap(),
        worker.source_builds(doc).unwrap(),
        render(worker, doc, 0),
    )
}

fn assert_unchanged(worker: &DocWorker, doc: DocId, before: &(DocInfo, u64, image::RgbaImage)) {
    let (info, builds, pixels) = snapshot(worker, doc);
    assert_eq!(
        (info.revision, info.dirty, info.can_undo, info.can_redo),
        (
            before.0.revision,
            before.0.dirty,
            before.0.can_undo,
            before.0.can_redo
        )
    );
    assert_eq!(
        builds, before.1,
        "the source snapshot was rebuilt or dropped"
    );
    assert!(pixels == before.2, "the page renders differently");
}

#[test]
fn overprinted_duplicate_text_is_refused_unchanged() {
    let worker = worker();
    let dir = tempfile::TempDir::new().unwrap();
    // PDFium merges the two copies into one search hit; blanking only the show the block maps
    // to would leave the other copy visible under the new text.
    let path = overprinted_fixture(dir.path(), "Hello World", "Hello World", 1.0);
    let doc = worker.open(path, None).unwrap();
    assert_eq!(
        worker.search(doc.id, "Hello World".into()).unwrap().len(),
        1
    );
    let blocks = worker.text_blocks(doc.id, 0).unwrap();
    let block = find_in(&blocks, "Hello World").unwrap().clone();
    assert!(!block.editable, "{block:?}");
    assert!(
        block.reasons.contains(&ComplexReason::DuplicatedText),
        "{:?}",
        block.reasons
    );
    for block in blocks
        .iter()
        .filter(|block| block_text(block).contains("Hello"))
    {
        assert!(!block.editable, "{block:?}");
    }

    let before = snapshot(&worker, doc.id);
    let error = worker
        .edit_text_block(doc.id, 0, block.id, block.revision, para("Hello again"))
        .unwrap_err();
    match error {
        CoreError::InvalidRequest(message) => {
            assert!(message.contains("drawn more than once"), "{message}")
        }
        other => panic!("expected InvalidRequest, got {other:?}"),
    }
    assert_unchanged(&worker, doc.id, &before);
    assert_eq!(hits(&worker, doc.id, "Hello World"), [0]);
    assert!(hits(&worker, doc.id, "Hello again").is_empty());
    worker.close(doc.id).unwrap();
}

#[test]
fn same_text_outside_the_block_does_not_block_editing() {
    let worker = worker();
    let dir = tempfile::TempDir::new().unwrap();
    let path = simple_font_fixture(dir.path(), "Hello World");
    let mut source = Document::load(&path).unwrap();
    let page = source.get_pages()[&1];
    source
        .change_page_content(
            page,
            b"BT /F1 12 Tf 72 700 Td (Hello World) Tj ET\n\
              BT /F1 12 Tf 72 600 Td (Hello World) Tj ET\n"
                .to_vec(),
        )
        .unwrap();
    source.save(&path).unwrap();
    let doc = worker.open(path, None).unwrap();
    let blocks = worker.text_blocks(doc.id, 0).unwrap();
    let lower = blocks
        .iter()
        .filter(|block| block_text(block).trim() == "Hello World")
        .max_by(|a, b| a.rect.y.total_cmp(&b.rect.y))
        .unwrap()
        .clone();
    assert!(lower.editable, "{:?}", lower.reasons);
    worker
        .edit_text_block(doc.id, 0, lower.id, lower.revision, para("Hello again"))
        .unwrap();
    assert_eq!(hits(&worker, doc.id, "Hello again"), [0]);
    worker.close(doc.id).unwrap();
}

/// `Total` drawn on two adjacent lines of different sizes: `first` pt at y = 700 and `second`
/// pt one line below it.
fn mixed_size_lines_fixture(dir: &std::path::Path, first: f32, second: f32) -> PathBuf {
    let path = simple_font_fixture(dir, "Total");
    let mut source = Document::load(&path).unwrap();
    let page = source.get_pages()[&1];
    let content = format!(
        "BT /F1 {first} Tf 72 700 Td (Total) Tj ET\nBT /F1 {second} Tf 72 {} Td (Total) Tj ET\n",
        700.0 - first
    );
    source
        .change_page_content(page, content.into_bytes())
        .unwrap();
    source.save(&path).unwrap();
    path
}

#[test]
fn same_text_on_an_adjacent_line_of_another_size_stays_editable() {
    for (first, second) in [(16.0, 12.0), (12.0, 9.0), (12.0, 16.0), (9.0, 12.0)] {
        let worker = worker();
        let dir = tempfile::TempDir::new().unwrap();
        let doc = worker
            .open(mixed_size_lines_fixture(dir.path(), first, second), None)
            .unwrap();
        let blocks = worker.text_blocks(doc.id, 0).unwrap();
        let totals: Vec<_> = blocks
            .iter()
            .filter(|block| block_text(block).contains("Total"))
            .collect();
        assert!(!totals.is_empty(), "{first}/{second}: {blocks:?}");
        for block in totals {
            assert!(
                !block.reasons.contains(&ComplexReason::DuplicatedText),
                "{first}/{second}: {:?}",
                block.reasons
            );
            assert!(block.editable, "{first}/{second}: {:?}", block.reasons);
        }
        worker.close(doc.id).unwrap();
    }
}

#[test]
fn same_size_copy_one_point_away_is_still_duplicated() {
    for (dx, dy) in [(1.0, 0.0), (0.0, 1.0), (0.7, -0.7)] {
        let worker = worker();
        let dir = tempfile::TempDir::new().unwrap();
        let path = simple_font_fixture(dir.path(), "Hello World");
        let mut source = Document::load(&path).unwrap();
        let page = source.get_pages()[&1];
        let content = format!(
            "BT /F1 12 Tf 72 700 Td (Hello World) Tj ET\nBT /F1 12 Tf {} {} Td (Hello World) Tj ET\n",
            72.0 + dx,
            700.0 + dy
        );
        source
            .change_page_content(page, content.into_bytes())
            .unwrap();
        source.save(&path).unwrap();
        let doc = worker.open(path, None).unwrap();
        let blocks = worker.text_blocks(doc.id, 0).unwrap();
        for block in blocks
            .iter()
            .filter(|block| block_text(block).contains("Hello"))
        {
            assert!(!block.editable, "{dx},{dy}: {block:?}");
        }
        assert!(
            blocks
                .iter()
                .any(|block| block.reasons.contains(&ComplexReason::DuplicatedText)),
            "{dx},{dy}: {blocks:?}"
        );
        worker.close(doc.id).unwrap();
    }
}

/// A document whose `Hello World` block uses the page's own font, with one edit undone and
/// one still applied, so undo and redo are both available.
fn edited_simple_font_doc(worker: &DocWorker, dir: &std::path::Path) -> DocId {
    let doc = worker
        .open(simple_font_fixture(dir, "Hello World"), None)
        .unwrap();
    edit(worker, doc.id, 0, "Hello World", para("Hello Big World")).unwrap();
    edit(
        worker,
        doc.id,
        0,
        "Hello Big World",
        para("Hello Bigger World"),
    )
    .unwrap();
    let info = worker.undo(doc.id).unwrap();
    assert!(info.dirty && info.can_undo && info.can_redo);
    // Builds the snapshot for this revision, so a refused edit must reuse it.
    worker.text_blocks(doc.id, 0).unwrap();
    doc.id
}

#[test]
fn read_back_failure_after_font_retry_is_refused_unchanged() {
    let worker = worker();
    let dir = tempfile::TempDir::new().unwrap();
    let doc = edited_simple_font_doc(&worker, dir.path());
    let before = snapshot(&worker, doc);
    worker
        .set_text_edit_faults(
            doc,
            TextEditFaults {
                read_back_failures: u32::MAX,
                engine_error: false,
            },
        )
        .unwrap();
    let error = edit(&worker, doc, 0, "Hello Big World", para("Hello X World")).unwrap_err();
    assert!(matches!(error, CoreError::TextReadBack), "{error:?}");
    // The page's own font failed, then the substitute did: exactly one retry.
    assert_eq!(worker.text_edit_attempts(doc).unwrap(), 2);
    assert_unchanged(&worker, doc, &before);
    assert_eq!(hits(&worker, doc, "Hello Big World"), [0]);
    assert!(hits(&worker, doc, "Hello X World").is_empty());

    worker
        .set_text_edit_faults(doc, TextEditFaults::default())
        .unwrap();
    worker.redo(doc).unwrap();
    assert_eq!(hits(&worker, doc, "Hello Bigger World"), [0]);
    worker.close(doc).unwrap();
}

#[test]
fn one_read_back_failure_is_retried_with_a_substitute_font() {
    let worker = worker();
    let dir = tempfile::TempDir::new().unwrap();
    let doc = edited_simple_font_doc(&worker, dir.path());
    let revision = worker.info(doc).unwrap().revision;
    worker
        .set_text_edit_faults(
            doc,
            TextEditFaults {
                read_back_failures: 1,
                engine_error: false,
            },
        )
        .unwrap();
    let outcome = edit(&worker, doc, 0, "Hello Big World", para("Hello X World")).unwrap();
    assert_eq!(worker.text_edit_attempts(doc).unwrap(), 2);
    assert_eq!(outcome.info.revision, revision + 1);
    assert!(!outcome.info.can_redo);
    assert_eq!(hits(&worker, doc, "Hello X World"), [0]);
    worker.close(doc).unwrap();
}

#[test]
fn engine_error_during_verification_is_not_retried() {
    let worker = worker();
    let dir = tempfile::TempDir::new().unwrap();
    let doc = edited_simple_font_doc(&worker, dir.path());
    let before = snapshot(&worker, doc);
    worker
        .set_text_edit_faults(
            doc,
            TextEditFaults {
                read_back_failures: 0,
                engine_error: true,
            },
        )
        .unwrap();
    let error = edit(&worker, doc, 0, "Hello Big World", para("Hello X World")).unwrap_err();
    assert!(matches!(error, CoreError::Pdfium(_)), "{error:?}");
    assert_eq!(worker.text_edit_attempts(doc).unwrap(), 1);
    assert_unchanged(&worker, doc, &before);
    worker.close(doc).unwrap();
}

#[test]
fn combining_marks_round_trip_after_nfc_normalization() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    edit(
        &worker,
        doc.id,
        0,
        "The quick brown fox",
        para("и\u{0306}й ﬁx"),
    )
    .unwrap();
    let extracted = block_text(&find(&worker, doc.id, 0, "йй"));
    assert!(
        matches!(extracted.as_str(), "йй ﬁx" | "йй fix"),
        "{extracted:?}"
    );
    worker.close(doc.id).unwrap();
}

#[test]
fn one_point_type_can_be_committed() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    let content = json!({"type":"doc","content":[{"type":"paragraph","content":[{
        "type":"text", "text":"Tiny note",
        "marks":[{"type":"textStyle","attrs":{"fontSize":"1pt"}}]
    }]}]});
    edit(&worker, doc.id, 0, "Quarterly Report", content).unwrap();
    let block = find(&worker, doc.id, 0, "Tiny note");
    assert!(near(
        block.content.paragraphs[0].runs[0].style.size_pt,
        1.0,
        0.05
    ));
    worker.close(doc.id).unwrap();
}

// Page 2 of the fixture has no editable block, so the edit is on page 3.
#[test]
fn edit_keeps_other_pages_blocks() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    let snapshot = || {
        [0, 1, 2].map(|page| {
            worker
                .text_blocks(doc.id, page)
                .unwrap()
                .into_iter()
                .map(|block| (block.rect, block.content))
                .collect::<Vec<_>>()
        })
    };
    let before = snapshot();
    let block = worker
        .text_blocks(doc.id, 3)
        .unwrap()
        .into_iter()
        .find(|block| block.editable)
        .expect("page 3 has an editable block");
    worker
        .edit_text_block(
            doc.id,
            3,
            block.id,
            block.revision,
            para("Edited on page four"),
        )
        .unwrap();
    let edited = worker.text_blocks(doc.id, 3).unwrap();
    assert!(find_in(&edited, "Edited on page four").is_some());
    assert_eq!(before, snapshot());
    worker.close(doc.id).unwrap();
}

#[test]
fn edit_after_page_rotation_uses_new_revision() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    let before = find(&worker, doc.id, 0, "Quarterly Report");
    worker.rotate_pages(doc.id, vec![0], 1).unwrap();
    let stale = |block: &TextBlock| {
        worker.edit_text_block(
            doc.id,
            0,
            block.id,
            block.revision,
            para("Quarterly Results"),
        )
    };
    assert!(matches!(stale(&before), Err(CoreError::Stale)));
    // A quarter turn shows the upright text sideways: a complex block, never edited in place.
    let sideways = find(&worker, doc.id, 0, "Quarterly Report");
    assert!(sideways.revision > before.revision);
    assert!(!sideways.editable);
    assert!(sideways.reasons.contains(&pdf_core::ComplexReason::Rotated));
    // Turning on to a full turn makes the text upright again under yet another revision.
    worker.rotate_pages(doc.id, vec![0], 3).unwrap();
    assert!(matches!(stale(&sideways), Err(CoreError::Stale)));
    let fresh = find(&worker, doc.id, 0, "Quarterly Report");
    assert!(fresh.editable);
    stale(&fresh).unwrap();
    assert_eq!(hits(&worker, doc.id, "Quarterly Results"), [0]);
    worker.close(doc.id).unwrap();
}

#[test]
fn five_hundred_point_type_is_refused_for_exceeding_the_page() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    let before = worker.info(doc.id).unwrap();
    let content = json!({"type":"doc","content":[{"type":"paragraph","content":[{
        "type":"text", "text":"Quarterly Report",
        "marks":[{"type":"textStyle","attrs":{"fontSize":"500pt"}}]
    }]}]});
    let result = edit(&worker, doc.id, 0, "Quarterly Report", content);
    assert!(
        matches!(&result, Err(CoreError::InvalidRequest(message)) if message == "the text does not fit on the page"),
        "{result:?}"
    );
    let after = worker.info(doc.id).unwrap();
    assert_eq!(
        (after.revision, after.dirty, after.can_undo),
        (before.revision, before.dirty, before.can_undo)
    );
    let block = find(&worker, doc.id, 0, "Quarterly Report");
    assert!(block.content.paragraphs[0].runs[0].style.size_pt < 100.0);
    worker.close(doc.id).unwrap();
}
