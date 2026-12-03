mod common;

use common::{copy_to_temp, fixture, worker};
use lopdf::content::Content;
use lopdf::{dictionary, Document, Object, Stream};
use pdf_core::{CoreError, DocId, DocWorker};

const OLD: &str = "Page one alpha";
const NEW: &str = "Page neo alpha";

fn pages_with(worker: &DocWorker, doc: DocId, text: &str) -> Vec<u32> {
    worker
        .search(doc, text.into())
        .unwrap()
        .into_iter()
        .map(|hit| hit.page)
        .collect()
}

#[test]
fn encrypted_show_replacement_is_allowed() {
    let worker = worker();
    let doc = worker
        .open(fixture("encrypted.pdf"), Some("secret".into()))
        .unwrap();
    worker
        .replace_text_show(doc.id, 0, doc.revision, OLD.into(), NEW.into())
        .unwrap();
    assert_eq!(pages_with(&worker, doc.id, NEW), [0]);
    assert!(pages_with(&worker, doc.id, OLD).is_empty());
}

#[test]
fn rewrite_is_searchable_and_goes_through_save_and_undo() {
    let worker = worker();
    let (_dir, path) = copy_to_temp("three_pages.pdf", "edit.pdf");
    let original = std::fs::read(&path).unwrap();
    let doc = worker.open(path.clone(), None).unwrap();

    let changed = worker
        .replace_text_show(doc.id, 0, 0, OLD.into(), NEW.into())
        .unwrap();
    assert!(changed.dirty && changed.can_undo && !changed.can_redo);
    assert_eq!(changed.revision, 1);
    assert_eq!(pages_with(&worker, doc.id, NEW), [0]);
    assert!(pages_with(&worker, doc.id, OLD).is_empty());
    assert_eq!(std::fs::read(&path).unwrap(), original);

    let undone = worker.undo(doc.id).unwrap();
    assert!(!undone.dirty && undone.can_redo);
    assert_eq!(pages_with(&worker, doc.id, OLD), [0]);
    assert!(pages_with(&worker, doc.id, NEW).is_empty());
    worker.redo(doc.id).unwrap();
    let saved = worker.save(doc.id).unwrap();
    assert_eq!(std::fs::read(saved.backup.unwrap()).unwrap(), original);
    worker.close(doc.id).unwrap();

    let reopened = worker.open(path, None).unwrap();
    assert_eq!(pages_with(&worker, reopened.id, NEW), [0]);
    assert!(pages_with(&worker, reopened.id, OLD).is_empty());
    worker.close(reopened.id).unwrap();
}

#[test]
fn a_refused_rewrite_preserves_the_current_revision_and_history() {
    let worker = worker();
    let doc = worker.open(fixture("three_pages.pdf"), None).unwrap();
    for (revision, old, new) in [
        (1, OLD, NEW),
        (0, OLD, "Other glyphs"),
        (0, "Missing text", NEW),
    ] {
        let result = worker.replace_text_show(doc.id, 0, revision, old.into(), new.into());
        if revision == 0 {
            assert!(
                matches!(result, Err(CoreError::InvalidRequest(_))),
                "{result:?}"
            );
        } else {
            // A request made against another revision is stale, not malformed.
            assert!(matches!(result, Err(CoreError::Stale)), "{result:?}");
        }
        let unchanged = worker.info(doc.id).unwrap();
        assert_eq!(unchanged.revision, 0);
        assert!(!unchanged.dirty && !unchanged.can_undo && !unchanged.can_redo);
        assert_eq!(pages_with(&worker, doc.id, OLD), [0]);
    }
    worker.close(doc.id).unwrap();
}

#[test]
fn editing_a_page_with_a_shared_contents_array_leaves_the_other_page_intact() {
    let worker = worker();
    let (dir, path) = copy_to_temp("three_pages.pdf", "shared.pdf");
    let mut fixture = Document::load(&path).unwrap();
    let pages = fixture.get_pages();
    let first = pages[&1];
    let second = pages[&2];
    let font = fixture.add_object(
        dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" },
    );
    let prefix = fixture.add_object(Stream::new(
        dictionary! {},
        b"% First stream\nq BT /F1 18 Tf 72 520 Td\n".to_vec(),
    ));
    let target = fixture.add_object(Stream::new(
        dictionary! {},
        b"[(Page ) 0 (one alpha)] TJ\nET Q\n".to_vec(),
    ));
    let shared = fixture.add_object(vec![Object::Reference(prefix), Object::Reference(target)]);
    for page in [first, second] {
        let dictionary = fixture.get_dictionary_mut(page).unwrap();
        dictionary.set(
            "Resources",
            dictionary! { "Font" => dictionary! { "F1" => font } },
        );
        dictionary.set("Contents", shared);
    }
    fixture.save(&path).unwrap();

    let doc = worker.open(path, None).unwrap();
    assert_eq!(pages_with(&worker, doc.id, OLD), [0, 1]);
    worker
        .replace_text_show(doc.id, 0, 0, OLD.into(), NEW.into())
        .unwrap();
    assert_eq!(pages_with(&worker, doc.id, NEW), [0]);
    assert_eq!(pages_with(&worker, doc.id, OLD), [1]);

    let saved = dir.path().join("output.pdf");
    worker.save_as(doc.id, saved.clone()).unwrap();
    worker.close(doc.id).unwrap();
    let saved = Document::load(saved).unwrap();
    let pages = saved.get_pages();
    let first = saved.get_page_content(pages[&1]);
    let second = saved.get_page_content(pages[&2]);
    let adjustment = |bytes: &[u8]| {
        let content = Content::decode_strict(bytes).unwrap();
        let show = content
            .operations
            .iter()
            .find(|op| op.operator == "TJ")
            .unwrap();
        let array = show.operands[0].as_array().unwrap();
        array[1].as_i64().unwrap()
    };
    assert_eq!(adjustment(&first), 0);
    assert_eq!(adjustment(&second), 0);
    assert!(second
        .windows(b"one alpha".len())
        .any(|bytes| bytes == b"one alpha"));
}

#[test]
fn a_narrower_replacement_preserves_the_position_of_the_next_text_show() {
    let worker = worker();
    let (dir, path) = copy_to_temp("three_pages.pdf", "with-widths.pdf");
    let mut source = Document::load(&path).unwrap();
    let page = source.get_pages()[&1];
    let mut widths = vec![Object::Integer(0); 224];
    for (code, width) in [
        (b'M', 833),
        (b'a', 556),
        (b'n', 556),
        (b'e', 556),
        (b'i', 222),
        (b'm', 833),
        (b' ', 278),
        (b's', 500),
        (b'u', 556),
        (b'f', 278),
        (b'x', 500),
    ] {
        widths[(code - 32) as usize] = Object::Integer(width);
    }
    let font = source.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        "Encoding" => "WinAnsiEncoding", "FirstChar" => 32, "LastChar" => 255, "Widths" => widths,
    });
    let target = source.add_object(Stream::new(
        dictionary! {},
        b"BT /F1 18 Tf 72 520 Td (Mane) Tj ( suffix) Tj ET".to_vec(),
    ));
    let page_dict = source.get_dictionary_mut(page).unwrap();
    page_dict.set(
        "Resources",
        dictionary! { "Font" => dictionary! { "F1" => font } },
    );
    page_dict.set("Contents", target);
    source.save(&path).unwrap();

    let doc = worker.open(path, None).unwrap();
    let original = worker.search(doc.id, "suffix".into()).unwrap()[0]
        .rects
        .clone();
    worker
        .replace_text_show(doc.id, 0, 0, "Mane".into(), "iame".into())
        .unwrap();
    assert_eq!(pages_with(&worker, doc.id, "iame"), [0]);
    let edited = worker.search(doc.id, "suffix".into()).unwrap()[0]
        .rects
        .clone();
    assert_eq!(original.len(), edited.len());
    assert!(
        (original[0].x - edited[0].x).abs() < 0.01,
        "{original:?} vs {edited:?}"
    );

    let output = dir.path().join("narrower.pdf");
    worker.save_as(doc.id, output.clone()).unwrap();
    worker.close(doc.id).unwrap();
    let output = Document::load(output).unwrap();
    let page_content = output
        .get_and_decode_page_content(output.get_pages()[&1])
        .unwrap();
    let adjusted = page_content
        .operations
        .iter()
        .find(|op| op.operator == "TJ")
        .unwrap();
    assert_eq!(
        adjusted.operands[0].as_array().unwrap()[1]
            .as_float()
            .unwrap(),
        -334.0
    );
}

fn positioned_fixture(path: &std::path::Path, streams: &[&[u8]], rotation: i64) {
    positioned_fixture_with_font(
        path,
        streams,
        rotation,
        dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
        },
    );
}

fn positioned_fixture_with_font(
    path: &std::path::Path,
    streams: &[&[u8]],
    rotation: i64,
    font: lopdf::Dictionary,
) {
    let mut source = Document::load(path).unwrap();
    let page = source.get_pages()[&1];
    let font = source.add_object(font);
    let contents: Vec<_> = streams
        .iter()
        .map(|bytes| {
            Object::Reference(source.add_object(Stream::new(dictionary! {}, bytes.to_vec())))
        })
        .collect();
    let page = source.get_dictionary_mut(page).unwrap();
    page.set(
        "Resources",
        dictionary! { "Font" => dictionary! { "F1" => font } },
    );
    page.set("Contents", contents);
    page.set("Rotate", rotation);
    page.set(
        "CropBox",
        vec![36.into(), 36.into(), 570.into(), 750.into()],
    );
    source.save(path).unwrap();
}

fn block_text(block: &pdf_core::TextBlock) -> String {
    block
        .content
        .paragraphs
        .iter()
        .map(|paragraph| paragraph.runs.iter().map(|run| run.text.as_str()).collect())
        .collect::<Vec<String>>()
        .join("\n")
}

const STYLED_OLD: &str = "one alpha Page far";
const STYLED_NEW: &str = "neo ahlpa ePag far";

fn styled_fixture(path: &std::path::Path, share_contents: bool) {
    positioned_fixture_with_font(
        path,
        &[
            b"% first stream\nBT /F1 18 Tf 72 520 Td (one) Tj 1 0 0 rg 36 0 Td [(al) 0 (pha)] TJ",
            b"% second stream\n0 0 1 rg 59 0 Td (Page) Tj 0 0 0 rg 49 0 Td (far) Tj ET",
        ],
        0,
        dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier" },
    );
    if share_contents {
        let mut source = Document::load(path).unwrap();
        let pages = source.get_pages();
        let first = source.get_dictionary(pages[&1]).unwrap();
        let resources = first.get(b"Resources").unwrap().clone();
        let contents = first.get(b"Contents").unwrap().clone();
        let shared = source.add_object(contents);
        for page in [pages[&1], pages[&2]] {
            let page = source.get_dictionary_mut(page).unwrap();
            page.set("Resources", resources.clone());
            page.set("Contents", shared);
        }
        source.save(path).unwrap();
    }
}

#[test]
fn a_styled_block_rewrites_distinct_shows_in_shared_streams() {
    let worker = worker();
    let (dir, path) = copy_to_temp("three_pages.pdf", "styled.pdf");
    styled_fixture(&path, true);
    let doc = worker.open(path.clone(), None).unwrap();
    let original = worker.text_blocks(doc.id, 0).unwrap();
    assert_eq!(original.len(), 1);
    assert_eq!(block_text(&original[0]), STYLED_OLD);
    let original_runs = &original[0].content.paragraphs[0].runs;
    assert_eq!(original_runs.len(), 4);

    let edit = worker
        .replace_text_block(doc.id, 0, doc.revision, original[0].id, STYLED_NEW.into())
        .unwrap();
    assert_eq!(edit.revision, doc.revision + 1);
    assert!(edit.dirty && edit.can_undo && !edit.can_redo);
    let updated = worker.text_blocks(doc.id, 0).unwrap();
    assert_eq!(block_text(&updated[0]), STYLED_NEW);
    let updated_runs = &updated[0].content.paragraphs[0].runs;
    assert_eq!(updated_runs.len(), original_runs.len());
    for (old, new) in original_runs.iter().zip(updated_runs) {
        assert_eq!(new.style, old.style);
    }
    assert_eq!(
        block_text(&worker.text_blocks(doc.id, 1).unwrap()[0]),
        STYLED_OLD
    );
    assert_eq!(pages_with(&worker, doc.id, "ahlpa"), [0]);

    worker.undo(doc.id).unwrap();
    assert_eq!(
        block_text(&worker.text_blocks(doc.id, 0).unwrap()[0]),
        STYLED_OLD
    );
    worker.redo(doc.id).unwrap();
    let output = dir.path().join("styled-output.pdf");
    worker.save_as(doc.id, output.clone()).unwrap();
    worker.close(doc.id).unwrap();
    let reopened = worker.open(output.clone(), None).unwrap();
    assert_eq!(pages_with(&worker, reopened.id, "ahlpa"), [0]);
    assert_eq!(pages_with(&worker, reopened.id, "one alpha"), [1]);
    worker.close(reopened.id).unwrap();

    let source = Document::load(path).unwrap();
    let saved = Document::load(output).unwrap();
    let stream_id = |document: &Document, page| document.get_pages()[&page];
    assert_eq!(
        source.get_page_content(stream_id(&source, 2)),
        saved.get_page_content(stream_id(&saved, 2))
    );
    let content = saved.get_page_content(stream_id(&saved, 1));
    let untouched = b"0 0 0 rg 49 0 Td (far) Tj ET";
    assert!(content
        .windows(untouched.len())
        .any(|part| part == untouched));
    let instructions = Content::decode_strict(&content).unwrap();
    let show = instructions
        .operations
        .iter()
        .find(|op| op.operator == "TJ")
        .unwrap();
    let slots = show.operands[0].as_array().unwrap();
    assert_eq!(slots[0].as_str().unwrap(), b"ah");
    assert_eq!(slots[1].as_i64().unwrap(), 0);
    assert_eq!(slots[2].as_str().unwrap(), b"lpa");
}

#[test]
fn refusal_in_a_later_show_preserves_both_history_directions() {
    let worker = worker();
    let (_dir, path) = copy_to_temp("three_pages.pdf", "styled-refusal.pdf");
    styled_fixture(&path, false);
    let doc = worker.open(path, None).unwrap();
    let mut revision = doc.revision;
    for text in [STYLED_NEW, STYLED_OLD] {
        let block = &worker.text_blocks(doc.id, 0).unwrap()[0];
        revision = worker
            .replace_text_block(doc.id, 0, revision, block.id, text.into())
            .unwrap()
            .revision;
    }
    let before = worker.undo(doc.id).unwrap();
    assert!(before.dirty && before.can_undo && before.can_redo);
    let block = &worker.text_blocks(doc.id, 0).unwrap()[0];
    // The first show ("neo" -> "one") is writable; a later show then needs a glyph that
    // the Courier StandardEncoding cannot draw, so the whole edit must be refused.
    // (Same-length Latin swaps such as "Page" -> "zzzz" are legitimate edits now that
    // Widths-less standard fonts get their Core-14 AFM advances.)
    for replacement in ["one ahlpa eP\u{416}g far", "one ahlpa ePag f\u{416}r"] {
        let result =
            worker.replace_text_block(doc.id, 0, before.revision, block.id, replacement.into());
        assert!(
            matches!(&result, Err(CoreError::InvalidRequest(message)) if message.contains("existing font")),
            "{result:?}"
        );
        let after = worker.info(doc.id).unwrap();
        assert_eq!(after.revision, before.revision);
        assert!(after.dirty && after.can_undo && after.can_redo);
        assert_eq!(
            block_text(&worker.text_blocks(doc.id, 0).unwrap()[0]),
            STYLED_NEW
        );
    }
    worker.redo(doc.id).unwrap();
    assert_eq!(
        block_text(&worker.text_blocks(doc.id, 0).unwrap()[0]),
        STYLED_OLD
    );
    worker.close(doc.id).unwrap();
}

#[test]
fn widths_less_courier_same_length_swap_uses_standard_metrics() {
    // Without built-in AFM advances this used to be refused for missing Widths.
    let worker = worker();
    let (_dir, path) = copy_to_temp("three_pages.pdf", "styled-courier.pdf");
    styled_fixture(&path, false);
    let doc = worker.open(path, None).unwrap();
    let block = &worker.text_blocks(doc.id, 0).unwrap()[0];
    worker
        .replace_text_block(
            doc.id,
            0,
            doc.revision,
            block.id,
            "one alpha zzzz far".into(),
        )
        .unwrap();
    assert_eq!(
        block_text(&worker.text_blocks(doc.id, 0).unwrap()[0]),
        "one alpha zzzz far"
    );
    worker.close(doc.id).unwrap();
}

#[test]
fn selected_block_rewrite_preserves_wrapped_and_paragraph_separators() {
    let worker = worker();
    let (_dir, path) = copy_to_temp("three_pages.pdf", "styled-lines.pdf");
    for (stream, old, new) in [
        (
            b"BT /F1 18 Tf 72 520 Td (one) Tj 0 -24 Td (Page one alpha) Tj ET".as_slice(),
            "one\nPage one alpha",
            "neo\nPage neo alpha",
        ),
        (
            b"BT /F1 18 Tf 72 520 Td (Page one alpha) Tj 0 -24 Td (one) Tj ET".as_slice(),
            "Page one alpha one",
            "Page neo alpha neo",
        ),
    ] {
        positioned_fixture(&path, &[stream], 0);
        let doc = worker.open(path.clone(), None).unwrap();
        let blocks = worker.text_blocks(doc.id, 0).unwrap();
        assert_eq!(blocks.len(), 1);
        assert_eq!(block_text(&blocks[0]), old);
        worker
            .replace_text_block(doc.id, 0, doc.revision, blocks[0].id, new.into())
            .unwrap();
        assert_eq!(block_text(&worker.text_blocks(doc.id, 0).unwrap()[0]), new);
        worker.close(doc.id).unwrap();
    }
}

#[test]
fn selected_block_can_patch_only_one_occurrence_of_a_repeated_stream() {
    let worker = worker();
    let (_dir, path) = copy_to_temp("three_pages.pdf", "repeated-stream.pdf");
    let repeat = b"BT /F1 18 Tf 0 0 Td (one) Tj ET";
    positioned_fixture_with_font(
        &path,
        &[
            b"q 1 0 0 1 72 520 cm",
            repeat,
            b"Q q 1 0 0 1 108 520 cm 1 0 0 rg",
            repeat,
            b"Q",
        ],
        0,
        dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier" },
    );
    let mut source = Document::load(&path).unwrap();
    let page = source.get_pages()[&1];
    let dictionary = source.get_dictionary_mut(page).unwrap();
    let contents = dictionary
        .get_mut(b"Contents")
        .unwrap()
        .as_array_mut()
        .unwrap();
    contents[3] = contents[1].clone();
    source.save(&path).unwrap();

    let doc = worker.open(path, None).unwrap();
    let blocks = worker.text_blocks(doc.id, 0).unwrap();
    assert_eq!(blocks.len(), 1);
    assert_eq!(block_text(&blocks[0]), "one one");
    worker
        .replace_text_block(doc.id, 0, doc.revision, blocks[0].id, "neo one".into())
        .unwrap();
    assert_eq!(
        block_text(&worker.text_blocks(doc.id, 0).unwrap()[0]),
        "neo one"
    );
    worker.close(doc.id).unwrap();
}

#[test]
fn selected_block_rewrite_distinguishes_repeated_text_by_position_across_streams() {
    let worker = worker();
    let (_dir, path) = copy_to_temp("three_pages.pdf", "repeat.pdf");
    positioned_fixture(
        &path,
        &[
            b"q 2 0 0 2 30 40 cm BT /F1 9 Tf 12 TL 35 230 Td (Page one alpha) Tj",
            b"T* T* T* /Span << /Lang (en) >> BDC [(Page ) 0 (one alpha)] TJ EMC ET Q",
        ],
        0,
    );
    let doc = worker.open(path, None).unwrap();
    let blocks = worker.text_blocks(doc.id, 0).unwrap();
    assert_eq!(blocks.len(), 2);
    assert!(blocks[0].rect.y < blocks[1].rect.y);
    assert!(blocks
        .iter()
        .all(|block| block.editable && block_text(block) == OLD));
    assert!(worker
        .replace_text_show(doc.id, 0, doc.revision, OLD.into(), NEW.into())
        .is_err());
    let edit = worker
        .replace_text_block(doc.id, 0, doc.revision, blocks[1].id, NEW.into())
        .unwrap();
    let updated = worker.text_blocks(doc.id, 0).unwrap();
    assert_eq!(block_text(&updated[0]), OLD);
    assert_eq!(block_text(&updated[1]), NEW);
    assert_eq!(blocks[0].rect, updated[0].rect);
    assert_eq!(pages_with(&worker, doc.id, OLD), [0]);
    assert_eq!(pages_with(&worker, doc.id, NEW), [0]);
    assert!(worker
        .replace_text_block(doc.id, 0, doc.revision, blocks[0].id, NEW.into())
        .is_err());
    assert_eq!(worker.info(doc.id).unwrap().revision, edit.revision);
    worker.undo(doc.id).unwrap();
    assert_eq!(pages_with(&worker, doc.id, OLD), [0, 0]);
    worker.close(doc.id).unwrap();
}

#[test]
fn selected_block_rewrite_maps_upright_text_on_a_rotated_cropped_page() {
    let worker = worker();
    let (_dir, path) = copy_to_temp("three_pages.pdf", "rotated-crop.pdf");
    positioned_fixture(
        &path,
        &[b"BT /F1 18 Tf 0 1 -1 0 130 230 Tm (Page one alpha) Tj ET"],
        90,
    );
    let doc = worker.open(path, None).unwrap();
    let blocks = worker.text_blocks(doc.id, 0).unwrap();
    assert_eq!(blocks.len(), 1);
    assert!(blocks[0].editable, "{:?}", blocks[0].reasons);
    worker
        .replace_text_block(doc.id, 0, doc.revision, blocks[0].id, NEW.into())
        .unwrap();
    assert_eq!(pages_with(&worker, doc.id, NEW), [0]);
    worker.close(doc.id).unwrap();
}

#[test]
fn unresolved_or_opaque_source_locations_leave_history_untouched() {
    let worker = worker();
    let (_dir, path) = copy_to_temp("three_pages.pdf", "unsafe.pdf");
    for stream in [
        b"BT /F1 18 Tf 72 520 Td /Span << /ActualText (Page one alpha) >> BDC (Page one alpha) Tj EMC ET".as_slice(),
        b"q 0 0 520 680 re W n BT /F1 18 Tf 72 520 Td (Page one alpha) Tj ET Q",
        b"BT /F1 18 Tf 72 520 Td (Page one alpha) Tj (another run) Tj ET",
        b"q BI /W 1 /H 1 /BPC 8 /CS /G ID \x40 EI Q BT /F1 18 Tf 72 520 Td (Page one alpha) Tj ET",
    ] {
        positioned_fixture(&path, &[stream], 0);
        let doc = worker.open(path.clone(), None).unwrap();
        let blocks = worker.text_blocks(doc.id, 0).unwrap();
        assert!(!blocks.is_empty());
        let result = worker.replace_text_block(doc.id, 0, doc.revision, blocks[0].id, NEW.into());
        assert!(matches!(result, Err(CoreError::InvalidRequest(_))), "{result:?}");
        let unchanged = worker.info(doc.id).unwrap();
        assert_eq!(unchanged.revision, doc.revision);
        assert!(!unchanged.dirty && !unchanged.can_undo);
        worker.close(doc.id).unwrap();
    }
}

#[test]
fn selected_block_can_follow_a_width_based_advance_with_spacing() {
    let worker = worker();
    let (_dir, path) = copy_to_temp("three_pages.pdf", "implicit-position.pdf");
    positioned_fixture_with_font(
        &path,
        &[
            b"BT /F1 14 Tf 90 Tz 0.5 Tc 1.25 Tw 72 520 Td [(Page one alpha) -4000] TJ (Page one alpha) Tj ET",
        ],
        0,
        dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Courier",
            "Encoding" => "WinAnsiEncoding", "FirstChar" => 32, "LastChar" => 126,
            "Widths" => vec![Object::Integer(600); 95],
        },
    );
    let doc = worker.open(path, None).unwrap();
    let blocks = worker.text_blocks(doc.id, 0).unwrap();
    assert_eq!(blocks.len(), 2, "{blocks:?}");
    assert!(blocks[0].rect.x < blocks[1].rect.x);
    worker
        .replace_text_block(doc.id, 0, doc.revision, blocks[1].id, NEW.into())
        .unwrap();
    let updated = worker.text_blocks(doc.id, 0).unwrap();
    assert_eq!(block_text(&updated[0]).trim_end(), OLD);
    assert_eq!(block_text(&updated[1]), NEW);
    worker.close(doc.id).unwrap();
}

#[test]
fn the_legacy_block_rewrite_refuses_overprinted_text() {
    // PDFium merges the two copies into one run, and the anchored rewrite would patch only the
    // copy the block maps to, leaving the other visible as a ghost.
    let worker = worker();
    let (_dir, path) = copy_to_temp("three_pages.pdf", "overprinted.pdf");
    positioned_fixture(
        &path,
        &[b"BT /F1 12 Tf 72 700 Td (Hello World) Tj ET\nBT /F1 12 Tf 73 700 Td (Hello World) Tj ET"],
        0,
    );
    let doc = worker.open(path, None).unwrap();
    let blocks = worker.text_blocks(doc.id, 0).unwrap();
    let block = blocks
        .iter()
        .find(|block| block_text(block).contains("Hello World"))
        .unwrap();
    let result = worker.replace_text_block(doc.id, 0, doc.revision, block.id, "Hello Earth".into());
    assert!(
        matches!(&result, Err(CoreError::InvalidRequest(message)) if message.contains("drawn more than once")),
        "{result:?}"
    );
    // Two equal shows make the unique-text selection ambiguous.
    let result = worker.replace_text_show(
        doc.id,
        0,
        doc.revision,
        "Hello World".into(),
        "Hello Earth".into(),
    );
    assert!(
        matches!(result, Err(CoreError::InvalidRequest(_))),
        "{result:?}"
    );
    let info = worker.info(doc.id).unwrap();
    assert_eq!(
        (info.revision, info.dirty, info.can_undo),
        (doc.revision, false, false)
    );
    assert_eq!(pages_with(&worker, doc.id, "Hello World"), [0]);
    assert!(pages_with(&worker, doc.id, "Hello Earth").is_empty());
    worker.close(doc.id).unwrap();
}
