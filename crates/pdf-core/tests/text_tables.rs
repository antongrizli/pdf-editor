mod common;

use common::{fixture, worker};
use pdf_core::TextBlock;
use serde_json::json;

fn text(block: &TextBlock) -> String {
    block
        .content
        .paragraphs
        .iter()
        .map(|p| p.runs.iter().map(|r| r.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn para(t: &str) -> serde_json::Value {
    json!({"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":t}]}]})
}

#[test]
fn table_columns_become_one_editable_block_per_cell() {
    let w = worker();
    let doc = w.open(fixture("text_blocks.pdf"), None).unwrap();
    let blocks = w.text_blocks(doc.id, 0).unwrap();
    for cell in ["Name", "Apple", "Pear", "Qty", "Price", "1.20"] {
        let block = blocks
            .iter()
            .find(|b| text(b).trim() == cell)
            .unwrap_or_else(|| {
                panic!(
                    "no block for {cell}: {:?}",
                    blocks.iter().map(text).collect::<Vec<_>>()
                )
            });
        assert!(block.editable, "{cell}: {block:?}");
    }
    assert!(!blocks
        .iter()
        .any(|b| text(b).contains("Apple") && text(b).contains("Pear")));
}

#[test]
fn text_tables_reports_rows_columns_and_cells_in_row_major_order() {
    let w = worker();
    let doc = w.open(fixture("text_blocks.pdf"), None).unwrap();
    let blocks = w.text_blocks(doc.id, 0).unwrap();
    let tables = w.text_tables(doc.id, 0).unwrap();
    assert_eq!(tables.len(), 1, "{tables:?}");
    let table = &tables[0];
    assert_eq!((table.rows, table.cols), (3, 3));
    let names: Vec<_> = table
        .cells
        .iter()
        .map(|c| {
            text(blocks.iter().find(|b| b.id == c.block).unwrap())
                .trim()
                .to_string()
        })
        .collect();
    assert_eq!(
        names,
        ["Name", "Qty", "Price", "Apple", "3", "1.20", "Pear", "5", "0.80"]
    );
    let positions: Vec<_> = table.cells.iter().map(|c| (c.row, c.col)).collect();
    assert_eq!(
        positions,
        [
            (0, 0),
            (0, 1),
            (0, 2),
            (1, 0),
            (1, 1),
            (1, 2),
            (2, 0),
            (2, 1),
            (2, 2)
        ]
    );
}

#[test]
fn a_cell_slot_reaches_the_next_column_but_not_into_it() {
    let w = worker();
    let doc = w.open(fixture("text_blocks.pdf"), None).unwrap();
    let blocks = w.text_blocks(doc.id, 0).unwrap();
    let table = &w.text_tables(doc.id, 0).unwrap()[0];
    let first = &table.cells[0];
    let second = &table.cells[1];
    let block = blocks.iter().find(|b| b.id == first.block).unwrap();
    assert!(
        first.rect.w > block.rect.w,
        "{:?} vs {:?}",
        first.rect,
        block.rect
    );
    assert!(
        first.rect.x + first.rect.w <= second.rect.x,
        "{:?} {:?}",
        first.rect,
        second.rect
    );
}

#[test]
fn editing_one_cell_leaves_the_others_alone() {
    let w = worker();
    let doc = w.open(fixture("text_blocks.pdf"), None).unwrap();
    let blocks = w.text_blocks(doc.id, 0).unwrap();
    let apple = blocks.iter().find(|b| text(b).trim() == "Apple").unwrap();
    w.edit_text_block(doc.id, 0, apple.id, apple.revision, para("Apricot"))
        .unwrap();
    assert_eq!(w.search(doc.id, "Apricot".into()).unwrap().len(), 1);
    assert!(w.search(doc.id, "Apple".into()).unwrap().is_empty());
    for kept in ["Pear", "Name", "1.20", "0.80"] {
        assert_eq!(w.search(doc.id, kept.into()).unwrap().len(), 1, "{kept}");
    }
}

#[test]
fn prose_in_two_columns_is_not_a_table() {
    let w = worker();
    let doc = w.open(fixture("text_blocks.pdf"), None).unwrap();
    let blocks = w.text_blocks(doc.id, 0).unwrap();
    let tables = w.text_tables(doc.id, 0).unwrap();
    let left = blocks
        .iter()
        .find(|b| text(b).contains("Left column"))
        .unwrap();
    let right = blocks
        .iter()
        .find(|b| text(b).contains("Right column"))
        .unwrap();
    for table in &tables {
        assert!(table
            .cells
            .iter()
            .all(|c| c.block != left.id && c.block != right.id));
    }
}
