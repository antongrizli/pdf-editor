//! A table drawn with grid lines: the lines, not the text positions, say where the cells are.
//! Neighbouring cells sit close enough that their text would otherwise merge into one long line.

mod common;

use common::worker;
use pdf_core::{DocWorker, RectPt, TextBlock};
use serde_json::json;

#[derive(Clone, Copy, Debug)]
enum Borders {
    /// One stroked line per grid line (`m l S`).
    Lines,
    /// One stroked rectangle per cell (`re S`).
    CellRects,
    /// Thin filled rectangles (`re f`).
    ThinFills,
}

/// Column edges and row edges in PDF user space (y grows upwards). The first row is a tall header.
const COLS: [f32; 4] = [72.0, 112.0, 152.0, 192.0];
const ROWS: [f32; 4] = [720.0, 680.0, 656.0, 632.0];
const PAGE_H: f32 = 792.0;

/// (column, row, lines of text from the top of the cell); right aligned like numbers.
fn cells() -> Vec<(usize, usize, Vec<&'static str>)> {
    vec![
        (0, 0, vec!["Code", "type"]),
        (1, 0, vec!["11"]),
        (2, 0, vec!["12"]),
        (0, 1, vec!["7.25"]),
        (1, 1, vec!["80.5"]),
        (2, 1, vec!["31"]),
        (0, 2, vec!["Hi"]),
        (1, 2, vec!["90.5"]),
        (2, 2, vec!["28"]),
    ]
}

fn table_pdf(name: &str, borders: Borders) -> (tempfile::TempDir, std::path::PathBuf) {
    use lopdf::{dictionary, Document, Object, Stream};
    let mut content = String::from("0 G 0 g 0.5 w\n");
    match borders {
        Borders::Lines => {
            for x in COLS {
                content += &format!("{x} {} m {x} {} l S\n", ROWS[0], ROWS[3]);
            }
            for y in ROWS {
                content += &format!("{} {y} m {} {y} l S\n", COLS[0], COLS[3]);
            }
        }
        Borders::CellRects => {
            for c in 0..3 {
                for r in 0..3 {
                    content += &format!(
                        "{} {} {} {} re S\n",
                        COLS[c],
                        ROWS[r + 1],
                        COLS[c + 1] - COLS[c],
                        ROWS[r] - ROWS[r + 1]
                    );
                }
            }
        }
        Borders::ThinFills => {
            for x in COLS {
                content += &format!("{} {} 0.5 {} re f\n", x - 0.25, ROWS[3], ROWS[0] - ROWS[3]);
            }
            for y in ROWS {
                content += &format!("{} {} {} 0.5 re f\n", COLS[0], y - 0.25, COLS[3] - COLS[0]);
            }
        }
    }
    for (c, r, lines) in cells() {
        for (i, text) in lines.iter().enumerate() {
            let width = 5.6 * text.chars().count() as f32;
            let x = COLS[c + 1] - 3.0 - width;
            let y = ROWS[r] - 14.0 - 13.0 * i as f32;
            content += &format!("BT /F1 11 Tf {x} {y} Td ({text}) Tj ET\n");
        }
    }
    let (dir, path) = common::copy_to_temp("three_pages.pdf", name);
    let mut source = Document::load(&path).unwrap();
    let page = source.get_pages()[&1];
    let font = source.add_object(
        dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" },
    );
    let contents = source.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    let dict = source.get_dictionary_mut(page).unwrap();
    dict.set(
        "Resources",
        dictionary! { "Font" => dictionary! { "F1" => font } },
    );
    dict.set("Contents", Object::Reference(contents));
    source.save(&path).unwrap();
    (dir, path)
}

fn text(block: &TextBlock) -> String {
    block
        .content
        .paragraphs
        .iter()
        .map(|p| p.runs.iter().map(|r| r.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join(" ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn open(borders: Borders) -> (tempfile::TempDir, DocWorker, pdf_core::DocInfo) {
    let (dir, path) = table_pdf("ruled.pdf", borders);
    let w = worker();
    let doc = w.open(path, None).unwrap();
    (dir, w, doc)
}

const ALL: [Borders; 3] = [Borders::Lines, Borders::CellRects, Borders::ThinFills];

#[test]
fn every_ruled_cell_is_its_own_editable_block() {
    for borders in ALL {
        let (_dir, w, doc) = open(borders);
        let blocks = w.text_blocks(doc.id, 0).unwrap();
        let mut texts: Vec<String> = blocks.iter().map(text).collect();
        texts.sort();
        let mut expected: Vec<String> = cells()
            .iter()
            .map(|(_, _, lines)| lines.join(" "))
            .collect();
        expected.sort();
        assert_eq!(texts, expected, "{borders:?}");
        assert!(blocks.iter().all(|b| b.editable), "{borders:?}: {blocks:?}");
    }
}

#[test]
fn a_multi_line_cell_stays_one_block() {
    for borders in ALL {
        let (_dir, w, doc) = open(borders);
        let blocks = w.text_blocks(doc.id, 0).unwrap();
        let header = blocks
            .iter()
            .find(|b| text(b) == "Code type")
            .unwrap_or_else(|| panic!("{borders:?}"));
        assert!(header.rect.h > 14.0, "two lines tall: {:?}", header.rect);
    }
}

#[test]
fn editing_one_cell_leaves_the_others_alone() {
    for borders in ALL {
        let (_dir, w, doc) = open(borders);
        let target = w
            .text_blocks(doc.id, 0)
            .unwrap()
            .into_iter()
            .find(|b| text(b) == "80.5")
            .unwrap();
        let content = json!({"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"81.5"}]}]});
        w.edit_text_block(doc.id, 0, target.id, target.revision, content)
            .unwrap();
        assert_eq!(
            w.search(doc.id, "81.5".into()).unwrap().len(),
            1,
            "{borders:?}"
        );
        assert!(w.search(doc.id, "80.5".into()).unwrap().is_empty());
        for kept in ["7.25", "90.5", "Hi", "28", "31"] {
            assert_eq!(
                w.search(doc.id, kept.into()).unwrap().len(),
                1,
                "{borders:?} {kept}"
            );
        }
    }
}

#[test]
fn the_table_reports_the_ruled_cell_as_each_cells_room() {
    for borders in ALL {
        let (_dir, w, doc) = open(borders);
        let blocks = w.text_blocks(doc.id, 0).unwrap();
        let tables = w.text_tables(doc.id, 0).unwrap();
        assert_eq!(tables.len(), 1, "{borders:?}: {tables:?}");
        assert_eq!((tables[0].rows, tables[0].cols), (3, 3), "{borders:?}");
        let id = blocks.iter().find(|b| text(b) == "7.25").unwrap().id;
        let cell = tables[0].cells.iter().find(|c| c.block == id).unwrap();
        let expected = RectPt {
            x: COLS[0],
            y: PAGE_H - ROWS[1],
            w: COLS[1] - COLS[0],
            h: ROWS[1] - ROWS[2],
        };
        for (got, want) in [
            (cell.rect.x, expected.x),
            (cell.rect.y, expected.y),
            (cell.rect.w, expected.w),
            (cell.rect.h, expected.h),
        ] {
            assert!(
                (got - want).abs() < 1.0,
                "{borders:?}: {:?} vs {expected:?}",
                cell.rect
            );
        }
        let positions: Vec<_> = tables[0].cells.iter().map(|c| (c.row, c.col)).collect();
        let mut sorted = positions.clone();
        sorted.sort();
        assert_eq!(positions, sorted, "row-major order");
    }
}
