mod common;

use common::{fixture, worker};
use pdf_core::CoreError;

#[test]
fn detects_fixture_text_in_the_same_coordinate_space_as_search() {
    let worker = worker();
    let doc = worker.open(fixture("three_pages.pdf"), None).unwrap();
    let blocks = worker.text_blocks(doc.id, 0).unwrap();
    assert_eq!(blocks.len(), 1);
    let block = &blocks[0];
    assert!(block.editable, "{:?}", block.reasons);
    assert_eq!(block.content.paragraphs[0].runs[0].text, "Page one alpha");
    assert_eq!(block.revision, doc.revision);
    let hit = &worker.search(doc.id, "Page one alpha".into()).unwrap()[0].rects[0];
    assert!((block.rect.x - hit.x).abs() <= 1.0, "{block:?} vs {hit:?}");
    assert!((block.rect.y - hit.y).abs() <= 1.0, "{block:?} vs {hit:?}");
    assert_eq!(worker.text_blocks(doc.id, 0).unwrap(), blocks);
    assert!(!worker.info(doc.id).unwrap().dirty);

    let rotated = worker.text_blocks(doc.id, 2).unwrap();
    assert_eq!(rotated.len(), 1);
    assert!(
        !rotated[0].editable,
        "Sideways text should be marked complex"
    );
    assert!(matches!(
        worker.text_blocks(doc.id, 3),
        Err(CoreError::PageOutOfRange { page: 3, count: 3 })
    ));
    worker.close(doc.id).unwrap();
}

#[test]
fn detecting_blocks_in_a_password_protected_document_does_not_modify_it() {
    let worker = worker();
    let doc = worker
        .open(fixture("encrypted.pdf"), Some("secret".into()))
        .unwrap();
    let blocks = worker.text_blocks(doc.id, 0).unwrap();
    assert!(blocks[0].editable, "{:?}", blocks[0].reasons);
    assert_eq!(
        blocks[0].content.paragraphs[0].runs[0].text,
        "Page one alpha"
    );
    let info = worker.info(doc.id).unwrap();
    assert_eq!(info.revision, doc.revision);
    assert!(!info.dirty && !info.can_undo);
    worker.close(doc.id).unwrap();
}

use pdf_core::{Align, ComplexReason, TextBlock};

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

fn find<'a>(blocks: &'a [TextBlock], needle: &str) -> &'a TextBlock {
    blocks
        .iter()
        .find(|block| block_text(block).contains(needle))
        .unwrap_or_else(|| {
            let texts: Vec<_> = blocks.iter().map(block_text).collect();
            panic!("no block contains {needle:?}: {texts:#?}")
        })
}

fn blocks_of(name: &str, password: Option<&str>, page: u32) -> Vec<TextBlock> {
    let worker = worker();
    let doc = worker
        .open(fixture(name), password.map(Into::into))
        .unwrap();
    let blocks = worker.text_blocks(doc.id, page).unwrap();
    worker.close(doc.id).unwrap();
    blocks
}

fn page0() -> Vec<TextBlock> {
    blocks_of("text_blocks.pdf", None, 0)
}

#[test]
fn heading_block() {
    let blocks = page0();
    let block = find(&blocks, "Quarterly Report");
    assert!(block.editable, "{block:?}");
    assert!(block.confidence >= 0.9, "{block:?}");
    let style = &block.content.paragraphs[0].runs[0].style;
    assert!(style.bold, "{style:?}");
    assert!((style.size_pt - 20.0).abs() <= 0.1, "{style:?}");
    // The rect is the ink box: bold 'Q' at 20 pt has a 1.16 pt left side bearing.
    assert!((block.rect.x - 72.0).abs() <= 1.5, "{block:?}");
    assert!(style.css_family.starts_with("\"Noto Sans\""), "{style:?}");
}

#[test]
fn split_objects_paragraph_is_one_block() {
    let blocks = page0();
    let block = find(&blocks, "The quick brown fox");
    assert_eq!(
        block_text(block),
        "The quick brown fox jumps over the lazy dog and keeps running across the wide \
         green field until the sun sets."
    );
    assert_eq!(block.content.paragraphs.len(), 1);
    assert_eq!(block.content.paragraphs[0].align, Align::Left);
    assert!((block.line_height_pt - 14.0).abs() <= 0.5, "{block:?}");
    assert!(block.editable, "{block:?}");
}

#[test]
fn cyrillic_block_text_and_style() {
    let blocks = page0();
    let block = find(&blocks, "Съешь");
    assert_eq!(
        block_text(block),
        "Съешь же ещё этих мягких французских булок, да выпей чаю."
    );
    assert!(block.editable, "{block:?}");
    let style = &block.content.paragraphs[0].runs[0].style;
    assert!((style.size_pt - 12.0).abs() <= 0.1, "{style:?}");
}

#[test]
fn centered_caption() {
    let blocks = page0();
    let block = find(&blocks, "Centered caption");
    assert_eq!(
        block.content.paragraphs[0].align,
        Align::Center,
        "{block:?}"
    );
    assert!(
        block.content.paragraphs[0].runs[0].style.italic,
        "{block:?}"
    );
    assert!(block.editable, "{block:?}");
}

#[test]
fn two_columns_are_two_editable_blocks() {
    let blocks = page0();
    let left = find(&blocks, "Left column text");
    let right = find(&blocks, "Right column text");
    assert_ne!(left.id, right.id);
    assert!(!block_text(left).contains("Right"), "{left:?}");
    assert!(left.editable && right.editable, "{left:?} {right:?}");
}

#[test]
fn table_cells_are_separate_editable_blocks() {
    let blocks = page0();
    for needle in ["Name", "Qty", "Price"] {
        let block = find(&blocks, needle);
        assert!(block.editable, "{block:?}");
        assert!(
            !block.reasons.contains(&ComplexReason::TableLike),
            "{block:?}"
        );
    }
    assert_ne!(find(&blocks, "Name").id, find(&blocks, "Apple").id);
}

#[test]
fn rotated_invisible_covered_are_complex() {
    let blocks = page0();
    for (needle, reason) in [
        ("Rotated note", ComplexReason::Rotated),
        ("hidden ocr", ComplexReason::InvisibleText),
        ("Covered words", ComplexReason::Covered),
    ] {
        let block = find(&blocks, needle);
        assert!(block.reasons.contains(&reason), "{needle}: {block:?}");
    }
}

#[test]
fn column_gap_inside_one_object_is_complex() {
    let blocks = page0();
    let block = find(&blocks, "Alpha");
    assert!(
        block.reasons.contains(&ComplexReason::ColumnGaps),
        "{block:?}"
    );
    for needle in ["Quarterly Report", "The quick brown fox", "Съешь"] {
        let block = find(&blocks, needle);
        assert!(
            !block.reasons.contains(&ComplexReason::ColumnGaps),
            "{block:?}"
        );
    }
}

#[test]
fn rotated_cropped_page_block_matches_search_rect() {
    let worker = worker();
    let doc = worker.open(fixture("text_blocks.pdf"), None).unwrap();
    let blocks = worker.text_blocks(doc.id, 1).unwrap();
    let hits = worker.search(doc.id, "Rotated page text".into()).unwrap();
    worker.close(doc.id).unwrap();
    let block = find(&blocks, "Rotated page text");
    assert!(block.editable, "{block:?}");
    let hit = hits.iter().find(|hit| hit.page == 1).expect("search hit");
    let rect = block.rect;
    let other = hit.rects[0];
    for (a, b) in [
        (rect.x, other.x),
        (rect.y, other.y),
        (rect.x + rect.w, other.x + other.w),
        (rect.y + rect.h, other.y + other.h),
    ] {
        assert!((a - b).abs() <= 1.0, "{rect:?} vs {other:?}");
    }
}

#[test]
fn sideways_text_is_complex() {
    let blocks = blocks_of("text_blocks.pdf", None, 1);
    let block = find(&blocks, "Sideways");
    assert_eq!(block.reasons, [ComplexReason::Rotated]);
    assert!(!block.editable, "{block:?}");
}

#[test]
fn ligature_and_combining_text_extracted() {
    let blocks = blocks_of("text_blocks.pdf", None, 2);
    let text: String = blocks.iter().map(block_text).collect();
    assert!(text.contains('й'), "{text:?}");
    assert!(!text.contains('\u{0306}'), "{text:?}");
    assert!(
        text.contains("\u{fb01}nal") || text.contains("final"),
        "{text:?}"
    );
    // The source spells this block with a ligature glyph and a decomposed combining mark, so
    // the text the user sees is not the text the run holds character for character. Such
    // blocks are not offered for editing until the writer can re-lay them out.
    assert!(
        blocks.iter().all(|block| !block.editable
            && block.confidence == 0.0
            && block.reasons.contains(&ComplexReason::SourceUnmapped)),
        "{blocks:?}"
    );
}

#[test]
fn helvetica_block_uses_the_css_fallback_stack() {
    let blocks = blocks_of("text_blocks.pdf", None, 3);
    let block = find(&blocks, "Plain Helvetica paragraph for tier one.");
    assert!(block.editable, "{block:?}");
    assert_eq!(
        block.content.paragraphs[0].runs[0].style.css_family,
        "\"Helvetica\", \"Liberation Sans\", \"Noto Sans\", sans-serif"
    );
}

#[test]
fn latin_subset_fixture_is_editable() {
    let blocks = blocks_of("latin_subset.pdf", None, 0);
    let block = find(&blocks, "Hello World");
    assert!(block.editable, "{block:?}");
}

#[test]
fn ids_are_stable_for_a_revision() {
    let first = page0();
    let second = page0();
    assert_eq!(first, second);
    for (index, block) in first.iter().enumerate() {
        assert_eq!(block.id, index as u32);
    }
}

#[test]
fn encrypted_doc_blocks() {
    let plain: Vec<_> = page0().iter().map(block_text).collect();
    let encrypted: Vec<_> = blocks_of("text_encrypted.pdf", Some("secret"), 0)
        .iter()
        .map(block_text)
        .collect();
    assert_eq!(encrypted, plain);
}

#[test]
fn fixture_blocks_map_to_source() {
    let blocks = page0();
    for needle in [
        "Quarterly Report",
        "The quick brown fox",
        "Съешь",
        "Centered caption",
        "Left column text",
        "Right column text",
    ] {
        let block = find(&blocks, needle);
        assert!(block.editable, "{needle}: {block:?}");
        assert!(
            !block.reasons.contains(&ComplexReason::SourceUnmapped),
            "{needle}: {block:?}"
        );
    }
    for block in blocks_of("text_blocks.pdf", None, 3) {
        assert!(block.editable, "{block:?}");
    }
}

fn lopdf_page(
    name: &str,
    font: impl FnOnce(&mut lopdf::Document) -> lopdf::Dictionary,
    content: &[u8],
) -> (tempfile::TempDir, std::path::PathBuf) {
    use lopdf::{dictionary, Document, Object, Stream};
    let (dir, path) = common::copy_to_temp("three_pages.pdf", name);
    let mut source = Document::load(&path).unwrap();
    let page = source.get_pages()[&1];
    let font = font(&mut source);
    let font = source.add_object(font);
    let contents = source.add_object(Stream::new(dictionary! {}, content.to_vec()));
    let page = source.get_dictionary_mut(page).unwrap();
    page.set(
        "Resources",
        dictionary! { "Font" => dictionary! { "F1" => font } },
    );
    page.set("Contents", Object::Reference(contents));
    source.save(&path).unwrap();
    (dir, path)
}

fn helvetica(_: &mut lopdf::Document) -> lopdf::Dictionary {
    lopdf::dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" }
}

fn type3(source: &mut lopdf::Document) -> lopdf::Dictionary {
    use lopdf::{dictionary, Object, Stream};
    let mut square = || {
        source.add_object(Stream::new(
            dictionary! {},
            b"1000 0 0 0 1000 1000 d1 0 0 900 900 re f".to_vec(),
        ))
    };
    let (a, b) = (square(), square());
    dictionary! {
        "Type" => "Font", "Subtype" => "Type3",
        "FontBBox" => vec![0.into(), 0.into(), 1000.into(), 1000.into()],
        "FontMatrix" => vec![0.001.into(), 0.into(), 0.into(), 0.001.into(), 0.into(), 0.into()],
        "CharProcs" => dictionary! { "A" => a, "B" => b },
        "Encoding" => dictionary! {
            "Type" => "Encoding",
            "Differences" => vec![65.into(), Object::Name(b"A".to_vec()), Object::Name(b"B".to_vec())],
        },
        "FirstChar" => 65, "LastChar" => 66,
        "Widths" => vec![1000.into(), 1000.into()],
        "Resources" => dictionary! {},
    }
}

#[test]
fn type3_block_is_not_editable() {
    let (_dir, path) = lopdf_page("type3.pdf", type3, b"BT /F1 12 Tf 72 520 Td (ABBA) Tj ET");
    let blocks = blocks_at(&path, 0);
    assert_eq!(blocks.len(), 1, "{blocks:?}");
    let block = &blocks[0];
    assert!(
        block.reasons.contains(&ComplexReason::Type3Font),
        "{block:?}"
    );
    assert!(!block.editable && block.confidence == 0.0, "{block:?}");
}

fn blocks_at(path: &std::path::Path, page: u32) -> Vec<TextBlock> {
    let worker = worker();
    let doc = worker.open(path.to_path_buf(), None).unwrap();
    let blocks = worker.text_blocks(doc.id, page).unwrap();
    worker.close(doc.id).unwrap();
    blocks
}

#[test]
fn block_after_inline_image_is_source_unmapped() {
    let (_dir, path) = lopdf_page(
        "inline-image.pdf",
        helvetica,
        b"q 10 0 0 10 300 300 cm BI /W 1 /H 1 /BPC 8 /CS /G ID \x40 EI Q BT /F1 18 Tf 72 520 Td (Page one alpha) Tj ET",
    );
    let blocks = blocks_at(&path, 0);
    let block = find(&blocks, "Page one alpha");
    assert!(
        block.reasons == [ComplexReason::SourceUnmapped],
        "{block:?}"
    );
    assert!(!block.editable && block.confidence == 0.0, "{block:?}");

    let (_dir, path) = lopdf_page(
        "plain.pdf",
        helvetica,
        b"BT /F1 18 Tf 72 520 Td (Page one alpha) Tj ET",
    );
    let blocks = blocks_at(&path, 0);
    assert!(find(&blocks, "Page one alpha").editable, "{blocks:?}");
}

#[test]
fn source_cache_rebuilds_only_after_a_revision_change() {
    let worker = worker();
    let doc = worker.open(fixture("three_pages.pdf"), None).unwrap();
    assert_eq!(worker.source_builds(doc.id).unwrap(), 0);
    let first = worker.text_blocks(doc.id, 0).unwrap();
    worker.text_blocks(doc.id, 1).unwrap();
    assert_eq!(worker.text_blocks(doc.id, 0).unwrap(), first);
    assert_eq!(worker.source_builds(doc.id).unwrap(), 1);
    worker.rotate_pages(doc.id, vec![2], 1).unwrap();
    worker.text_blocks(doc.id, 0).unwrap();
    worker.text_blocks(doc.id, 0).unwrap();
    assert_eq!(worker.source_builds(doc.id).unwrap(), 2);
    worker.undo(doc.id).unwrap();
    worker.text_blocks(doc.id, 0).unwrap();
    assert_eq!(worker.source_builds(doc.id).unwrap(), 3);
    worker.close(doc.id).unwrap();
}
