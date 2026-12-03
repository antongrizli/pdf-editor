//! Editing a list or a table cell must change nothing outside the edited area.

mod common;

use common::{fixture, worker};
use pdf_core::{DocId, DocWorker, RectPt, TextBlock, TileRequest};
use serde_json::{json, Value};

fn text(block: &TextBlock) -> String {
    block
        .content
        .paragraphs
        .iter()
        .map(|p| p.runs.iter().map(|r| r.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn render(worker: &DocWorker, doc: DocId) -> image::RgbaImage {
    let info = worker.info(doc).unwrap();
    let page = &info.pages[0];
    let png = worker
        .render_tile(TileRequest {
            doc,
            page: 0,
            scale: 2.0,
            x: 0,
            y: 0,
            w: (page.width_pt * 2.0).ceil() as u32,
            h: (page.height_pt * 2.0).ceil() as u32,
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

/// Every pixel outside `region` (plus a 2 pt margin) is unchanged; something inside changed.
fn assert_changes_only_inside(before: &image::RgbaImage, after: &image::RgbaImage, region: RectPt) {
    assert_eq!(before.dimensions(), after.dimensions());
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
    assert!(changed_inside > 0, "the edit changed nothing");
}

fn para(t: &str) -> Value {
    json!({"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":t}]}]})
}

fn cell(blocks: &[TextBlock], name: &str) -> TextBlock {
    blocks
        .iter()
        .find(|b| text(b).trim() == name)
        .unwrap()
        .clone()
}

#[test]
fn editing_a_table_cell_changes_nothing_outside_it() {
    let w = worker();
    let doc = w.open(fixture("text_blocks.pdf"), None).unwrap();
    let apple = cell(&w.text_blocks(doc.id, 0).unwrap(), "Apple");
    let before = render(&w, doc.id);
    w.edit_text_block(doc.id, 0, apple.id, apple.revision, para("Apricot"))
        .unwrap();
    let new = cell(&w.text_blocks(doc.id, 0).unwrap(), "Apricot");
    assert_changes_only_inside(&before, &render(&w, doc.id), union(apple.rect, new.rect));
}

#[test]
fn a_long_cell_entry_wraps_inside_its_column_and_changes_nothing_outside() {
    let w = worker();
    let doc = w.open(fixture("text_blocks.pdf"), None).unwrap();
    let blocks = w.text_blocks(doc.id, 0).unwrap();
    let pear = cell(&blocks, "Pear");
    let table = &w.text_tables(doc.id, 0).unwrap()[0];
    let slot = table
        .cells
        .iter()
        .find(|c| c.block == pear.id)
        .unwrap()
        .rect;
    let before = render(&w, doc.id);
    let long = "Pear from the orchard behind the farm";
    let preview = w
        .preview_text_layout_framed(doc.id, 0, pear.id, pear.revision, para(long), slot)
        .unwrap();
    assert!(
        preview.rect.w <= slot.w + 0.5,
        "{:?} vs {slot:?}",
        preview.rect
    );
    assert!(
        preview.rect.h > pear.rect.h,
        "a long entry takes more lines"
    );
    w.edit_text_block_framed(doc.id, 0, pear.id, pear.revision, para(long), slot)
        .unwrap();
    let after = render(&w, doc.id);
    let grown = RectPt {
        h: preview.rect.h.max(pear.rect.h),
        ..slot
    };
    assert_changes_only_inside(&before, &after, union(pear.rect, grown));
}

#[test]
fn editing_a_nested_list_changes_nothing_outside_it() {
    let w = worker();
    let doc = w.open(fixture("text_blocks.pdf"), None).unwrap();
    let blocks = w.text_blocks(doc.id, 0).unwrap();
    let old = blocks
        .iter()
        .find(|b| text(b).contains("Centered caption"))
        .unwrap()
        .clone();
    let item = |t: &str, nested: Option<Value>| {
        let mut children = vec![json!({"type":"paragraph","content":[{"type":"text","text":t}]})];
        children.extend(nested);
        json!({"type":"listItem","content":children})
    };
    let inner = json!({"type":"orderedList","content":[item("Child", None)]});
    let content = json!({"type":"doc","content":[{"type":"bulletList","content":[item("Parent", Some(inner))]}]});
    let before = render(&w, doc.id);
    w.edit_text_block(doc.id, 0, old.id, old.revision, content)
        .unwrap();
    let hits = w.search(doc.id, "Child".into()).unwrap();
    let child = hits[0].rects[0];
    let region = union(
        old.rect,
        RectPt {
            h: child.y + child.h - old.rect.y + 6.0,
            ..old.rect
        },
    );
    assert_changes_only_inside(&before, &render(&w, doc.id), region);
}
