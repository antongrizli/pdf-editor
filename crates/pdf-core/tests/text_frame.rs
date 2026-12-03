mod common;

use common::{fixture, worker};
use pdf_core::{CoreError, DocId, DocWorker, RectPt, TextBlock};
use serde_json::{json, Value};

fn block_text(block: &TextBlock) -> String {
    block
        .content
        .paragraphs
        .iter()
        .map(|p| p.runs.iter().map(|r| r.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn find(worker: &DocWorker, doc: DocId, page: u32, needle: &str) -> TextBlock {
    worker
        .text_blocks(doc, page)
        .unwrap()
        .into_iter()
        .find(|b| block_text(b).contains(needle))
        .unwrap_or_else(|| panic!("no block containing {needle:?}"))
}

fn same_content(block: &TextBlock) -> Value {
    let paragraphs: Vec<Value> = block
        .content
        .paragraphs
        .iter()
        .map(|p| {
            let align = serde_json::to_value(p.align).unwrap();
            let text: String = p.runs.iter().map(|r| r.text.as_str()).collect();
            json!({"type":"paragraph","attrs":{"textAlign":align},"content":[{"type":"text","text":text}]})
        })
        .collect();
    json!({"type":"doc","content":paragraphs})
}

const FOX: &str = "The quick brown fox";

fn open_fox() -> (DocWorker, pdf_core::DocInfo, TextBlock) {
    let w = worker();
    let doc = w.open(fixture("text_blocks.pdf"), None).unwrap();
    let block = find(&w, doc.id, 0, FOX);
    (w, doc, block)
}

#[test]
fn narrower_frame_rewraps_and_grows_taller() {
    let (w, doc, block) = open_fox();
    let frame = RectPt {
        w: block.rect.w * 0.7,
        ..block.rect
    };
    let preview = w
        .preview_text_layout_framed(
            doc.id,
            0,
            block.id,
            block.revision,
            same_content(&block),
            frame,
        )
        .unwrap();
    assert!(preview.rect.w <= frame.w + 0.5, "{:?}", preview.rect);
    assert!(preview.rect.h > block.rect.h);
    w.edit_text_block_framed(
        doc.id,
        0,
        block.id,
        block.revision,
        same_content(&block),
        frame,
    )
    .unwrap();
    let after = find(&w, doc.id, 0, FOX);
    assert!(after.rect.w <= frame.w + 1.0, "{:?}", after.rect);
    assert_eq!(block_text(&after), block_text(&block));
}

#[test]
fn moved_frame_removes_original_text() {
    let (w, doc, block) = open_fox();
    let frame = RectPt {
        x: block.rect.x + 200.0,
        ..block.rect
    };
    w.edit_text_block_framed(
        doc.id,
        0,
        block.id,
        block.revision,
        same_content(&block),
        frame,
    )
    .unwrap();
    let after = find(&w, doc.id, 0, FOX);
    assert!((after.rect.x - frame.x).abs() < 2.0, "{:?}", after.rect);
    assert!((after.rect.y - frame.y).abs() < 2.0, "{:?}", after.rect);
    // Nothing is left at the old place.
    let hits = w.search(doc.id, FOX.into()).unwrap();
    assert_eq!(hits.len(), 1);
}

#[test]
fn pure_move_is_one_undo_step() {
    let (w, doc, block) = open_fox();
    let frame = RectPt {
        x: block.rect.x + 200.0,
        ..block.rect
    };
    let out = w
        .edit_text_block_framed(
            doc.id,
            0,
            block.id,
            block.revision,
            same_content(&block),
            frame,
        )
        .unwrap();
    assert!(out.info.dirty && out.info.can_undo);
    w.undo(doc.id).unwrap();
    let back = find(&w, doc.id, 0, FOX);
    assert!((back.rect.x - block.rect.x).abs() < 0.5);
    assert!((back.rect.y - block.rect.y).abs() < 0.5);
}

#[test]
fn identical_frame_and_content_is_a_no_op() {
    let (w, doc, block) = open_fox();
    let out = w
        .edit_text_block_framed(
            doc.id,
            0,
            block.id,
            block.revision,
            same_content(&block),
            block.rect,
        )
        .unwrap();
    assert_eq!(out.info.revision, doc.revision);
    assert!(!out.info.dirty && !out.info.can_undo);
}

#[test]
fn short_frame_sets_overflows_frame() {
    let (w, doc, block) = open_fox();
    let frame = RectPt {
        h: block.line_height_pt,
        ..block.rect
    };
    let preview = w
        .preview_text_layout_framed(
            doc.id,
            0,
            block.id,
            block.revision,
            same_content(&block),
            frame,
        )
        .unwrap();
    assert!(preview.overflows_frame);
    assert!(preview.rect.h > frame.h);
    w.edit_text_block_framed(
        doc.id,
        0,
        block.id,
        block.revision,
        same_content(&block),
        frame,
    )
    .unwrap();
    assert_eq!(block_text(&find(&w, doc.id, 0, FOX)), block_text(&block));
}

#[test]
fn unframed_preview_never_overflows_frame() {
    let (w, doc, block) = open_fox();
    let preview = w
        .preview_text_layout(doc.id, 0, block.id, block.revision, same_content(&block))
        .unwrap();
    assert!(!preview.overflows_frame);
}

#[test]
fn frame_on_rotated_page_round_trips() {
    let w = worker();
    let doc = w.open(fixture("text_blocks.pdf"), None).unwrap();
    let block = find(&w, doc.id, 1, "Rotated page text");
    let frame = RectPt {
        x: block.rect.x + 20.0,
        y: block.rect.y + 20.0,
        ..block.rect
    };
    w.edit_text_block_framed(
        doc.id,
        1,
        block.id,
        block.revision,
        same_content(&block),
        frame,
    )
    .unwrap();
    let after = find(&w, doc.id, 1, "Rotated page text");
    assert!(
        (after.rect.x - frame.x).abs() < 2.0,
        "{:?} vs {frame:?}",
        after.rect
    );
    assert!(
        (after.rect.y - frame.y).abs() < 2.0,
        "{:?} vs {frame:?}",
        after.rect
    );
}

#[test]
fn frame_outside_page_is_clamped() {
    let (w, doc, block) = open_fox();
    let info = w.info(doc.id).unwrap();
    let page = &info.pages[0];
    let frame = RectPt {
        x: page.width_pt + 50.0,
        ..block.rect
    };
    let preview = w
        .preview_text_layout_framed(
            doc.id,
            0,
            block.id,
            block.revision,
            same_content(&block),
            frame,
        )
        .unwrap();
    assert!(
        preview.rect.x + preview.rect.w <= page.width_pt + 0.5,
        "{:?}",
        preview.rect
    );
    assert!(preview.rect.x >= 0.0);
}

#[test]
fn stale_revision_is_refused_with_frame() {
    let (w, doc, block) = open_fox();
    let result = w.edit_text_block_framed(
        doc.id,
        0,
        block.id,
        block.revision + 1,
        same_content(&block),
        block.rect,
    );
    assert!(matches!(result, Err(CoreError::Stale)));
}

#[test]
fn pure_move_keeps_line_breaks_and_does_not_report_overflow() {
    let w = worker();
    let doc = w.open(fixture("text_blocks.pdf"), None).unwrap();
    let blocks: Vec<_> = w
        .text_blocks(doc.id, 0)
        .unwrap()
        .into_iter()
        .filter(|b| b.editable)
        .collect();
    assert!(blocks.len() >= 5);
    for block in blocks {
        let frame = RectPt {
            x: block.rect.x + 5.0,
            y: block.rect.y + 5.0,
            ..block.rect
        };
        let moved = w
            .preview_text_layout_framed(
                doc.id,
                0,
                block.id,
                block.revision,
                same_content(&block),
                frame,
            )
            .unwrap();
        let name = block_text(&block);
        assert!(
            !moved.overflows_frame,
            "{name}: reported overflow after a pure move"
        );
        // One extra line would add a whole line height; a line box is only a little taller
        // than the ink it holds.
        assert!(
            moved.rect.h < block.rect.h + 0.9 * block.line_height_pt,
            "{name}: gained a line, {:?} vs the original {:?}",
            moved.rect,
            block.rect
        );
    }
}

#[test]
fn frame_at_the_top_left_page_corner_still_commits() {
    let (w, doc, block) = open_fox();
    let frame = RectPt {
        x: 0.0,
        y: 0.0,
        ..block.rect
    };
    let preview = w
        .preview_text_layout_framed(
            doc.id,
            0,
            block.id,
            block.revision,
            same_content(&block),
            frame,
        )
        .unwrap();
    assert!(!preview.exceeds_page, "{:?}", preview.rect);
    w.edit_text_block_framed(
        doc.id,
        0,
        block.id,
        block.revision,
        same_content(&block),
        frame,
    )
    .unwrap();
}

#[test]
fn drawn_box_reports_overflow_when_text_outgrows_it() {
    let w = worker();
    let doc = w.new_document(595.28, 841.89, 1).unwrap();
    let text = |t: &str| json!({"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":t}]}]});
    let small = RectPt {
        x: 72.0,
        y: 72.0,
        w: 200.0,
        h: 14.4,
    };
    let long = "word ".repeat(40);
    let over = w
        .preview_text_box(doc.id, 0, 0, small, text(&long))
        .unwrap();
    assert!(over.overflows_frame);
    let fits = w
        .preview_text_box(doc.id, 0, 0, small, text("Short"))
        .unwrap();
    assert!(!fits.overflows_frame);
}
