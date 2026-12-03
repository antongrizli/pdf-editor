//! Text the in-place writer cannot map to one drawing instruction is still seen by PDFium, so
//! such a block can be replaced: its objects are removed and the new text is written as a text
//! box at the same place, as one undoable edit. If PDFium would lose anything else on the page
//! the replacement is refused.

mod common;

use common::{fixture, worker};
use pdf_core::{ComplexReason, CoreError, DocId, DocWorker, RectPt, TextBlock, TileRequest};
use serde_json::{json, Value};

/// Page 3 of `text_blocks.pdf` holds one block whose source spells a ligature and a decomposed
/// combining mark, so it is "source unmapped" but its text object is its own.
const PAGE: u32 = 2;
const OLD: &str = "final flow";

fn text(block: &TextBlock) -> String {
    block
        .content
        .paragraphs
        .iter()
        .map(|p| p.runs.iter().map(|r| r.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn para(t: &str) -> Value {
    json!({"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":t}]}]})
}

fn open_unmapped() -> (DocWorker, pdf_core::DocInfo, TextBlock) {
    let w = worker();
    let doc = w.open(fixture("text_blocks.pdf"), None).unwrap();
    let block = w.text_blocks(doc.id, PAGE).unwrap().remove(0);
    assert_eq!(block.reasons, [ComplexReason::SourceUnmapped], "{block:?}");
    assert!(!block.editable && text(&block).contains(OLD));
    (w, doc, block)
}

fn render(w: &DocWorker, doc: DocId, page: u32) -> image::RgbaImage {
    let info = w.info(doc).unwrap();
    let size = &info.pages[page as usize];
    let png = w
        .render_tile(TileRequest {
            doc,
            page,
            scale: 2.0,
            x: 0,
            y: 0,
            w: (size.width_pt * 2.0).ceil() as u32,
            h: (size.height_pt * 2.0).ceil() as u32,
        })
        .unwrap();
    image::load_from_memory(&png).unwrap().to_rgba8()
}

fn found(w: &DocWorker, doc: DocId, needle: &str) -> usize {
    w.search(doc, needle.into()).unwrap().len()
}

#[test]
fn an_unmapped_block_can_be_replaced_with_new_text() {
    let (w, doc, block) = open_unmapped();
    let out = w
        .replace_unmapped_block(doc.id, PAGE, block.id, block.revision, para("Edited block"))
        .unwrap();
    assert!(out.info.dirty && out.info.can_undo);
    assert_eq!(found(&w, doc.id, "Edited block"), 1);
    assert_eq!(found(&w, doc.id, "flow"), 0, "the old text is gone");
    // The new text sits where the old block was.
    let hit = w.search(doc.id, "Edited block".into()).unwrap()[0].rects[0];
    assert!(
        (hit.x - block.rect.x).abs() < 3.0,
        "{hit:?} vs {:?}",
        block.rect
    );
    assert!(
        (hit.y - block.rect.y).abs() < 6.0,
        "{hit:?} vs {:?}",
        block.rect
    );
    // The other pages are untouched.
    assert_eq!(found(&w, doc.id, "Quarterly Report"), 1);
}

#[test]
fn the_replacement_is_one_undo_step() {
    let (w, doc, block) = open_unmapped();
    w.replace_unmapped_block(doc.id, PAGE, block.id, block.revision, para("Edited block"))
        .unwrap();
    let after = w.undo(doc.id).unwrap();
    assert!(!after.can_undo, "one edit, one undo step");
    assert_eq!(found(&w, doc.id, "flow"), 1);
    assert_eq!(found(&w, doc.id, "Edited block"), 0);
    let redone = w.redo(doc.id).unwrap();
    assert!(redone.can_undo);
    assert_eq!(found(&w, doc.id, "Edited block"), 1);
}

#[test]
fn empty_content_deletes_the_block() {
    let (w, doc, block) = open_unmapped();
    let empty = json!({"type":"doc","content":[{"type":"paragraph"}]});
    let out = w
        .replace_unmapped_block(doc.id, PAGE, block.id, block.revision, empty)
        .unwrap();
    assert!(out.info.can_undo);
    assert_eq!(found(&w, doc.id, "flow"), 0);
    assert!(w.text_blocks(doc.id, PAGE).unwrap().is_empty());
}

#[test]
fn nothing_outside_the_replaced_block_changes() {
    let (w, doc, block) = open_unmapped();
    let before = render(&w, doc.id, PAGE);
    w.replace_unmapped_block(doc.id, PAGE, block.id, block.revision, para("Edited block"))
        .unwrap();
    let after = render(&w, doc.id, PAGE);
    assert_eq!(before.dimensions(), after.dimensions());
    let hit = w.search(doc.id, "Edited block".into()).unwrap()[0].rects[0];
    let region = RectPt {
        x: block.rect.x.min(hit.x),
        y: block.rect.y.min(hit.y),
        w: block.rect.w.max(hit.w) + 8.0,
        h: block.rect.h.max(hit.h) + 12.0,
    };
    let (left, top) = ((region.x - 6.0) * 2.0, (region.y - 6.0) * 2.0);
    let (right, bottom) = (
        (region.x + region.w + 6.0) * 2.0,
        (region.y + region.h + 6.0) * 2.0,
    );
    let mut inside = 0;
    for (x, y, pixel) in before.enumerate_pixels() {
        let diff = pixel
            .0
            .iter()
            .zip(after.get_pixel(x, y).0)
            .map(|(a, b)| a.abs_diff(b))
            .max()
            .unwrap();
        let (fx, fy) = (x as f32, y as f32);
        if fx >= left && fx < right && fy >= top && fy < bottom {
            inside += usize::from(diff > 2);
        } else {
            assert!(
                diff <= 2,
                "pixel ({x}, {y}) changed by {diff} outside {region:?}"
            );
        }
    }
    assert!(inside > 0);
}

#[test]
fn only_blocks_that_are_merely_unmapped_can_be_replaced() {
    let w = worker();
    let doc = w.open(fixture("text_blocks.pdf"), None).unwrap();
    let blocks = w.text_blocks(doc.id, 0).unwrap();
    // An editable block does not need the fallback.
    let editable = blocks
        .iter()
        .find(|b| text(b).contains("Quarterly"))
        .unwrap();
    let result = w.replace_unmapped_block(doc.id, 0, editable.id, editable.revision, para("x"));
    assert!(
        matches!(&result, Err(CoreError::InvalidRequest(m)) if m.contains("edited in place")),
        "{result:?}"
    );
    // Rotated text has another reason and is not offered this fallback.
    let rotated = blocks
        .iter()
        .find(|b| text(b).contains("Rotated note"))
        .unwrap();
    let result = w.replace_unmapped_block(doc.id, 0, rotated.id, rotated.revision, para("x"));
    assert!(
        matches!(result, Err(CoreError::InvalidRequest(_))),
        "{result:?}"
    );
    assert!(!w.info(doc.id).unwrap().dirty);
}

#[test]
fn a_stale_revision_or_missing_block_is_refused_and_changes_nothing() {
    let (w, doc, block) = open_unmapped();
    assert!(matches!(
        w.replace_unmapped_block(doc.id, PAGE, block.id, block.revision + 1, para("x")),
        Err(CoreError::Stale)
    ));
    assert!(matches!(
        w.replace_unmapped_block(doc.id, PAGE, 999, block.revision, para("x")),
        Err(CoreError::InvalidRequest(_))
    ));
    let info = w.info(doc.id).unwrap();
    assert!(!info.dirty && !info.can_undo);
    assert_eq!(found(&w, doc.id, "flow"), 1);
}

/// PDFium drops an inline image when it rewrites a page, so a page with one is not rewritten.
#[test]
fn a_page_pdfium_would_damage_is_left_alone() {
    use lopdf::{dictionary, Document, Object, Stream};
    let (_dir, path) = common::copy_to_temp("three_pages.pdf", "inline.pdf");
    let mut source = Document::load(&path).unwrap();
    let page = source.get_pages()[&1];
    let font = source.add_object(
        dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" },
    );
    let contents = source.add_object(Stream::new(
        dictionary! {},
        b"q 10 0 0 10 300 300 cm BI /W 1 /H 1 /BPC 8 /CS /G ID \x40 EI Q BT /F1 18 Tf 72 520 Td (Page one alpha) Tj ET".to_vec(),
    ));
    let dict = source.get_dictionary_mut(page).unwrap();
    dict.set(
        "Resources",
        dictionary! { "Font" => dictionary! { "F1" => font } },
    );
    dict.set("Contents", Object::Reference(contents));
    source.save(&path).unwrap();

    let w = worker();
    let doc = w.open(path, None).unwrap();
    let block = w.text_blocks(doc.id, 0).unwrap().remove(0);
    assert_eq!(block.reasons, [ComplexReason::SourceUnmapped]);
    let before = render(&w, doc.id, 0);
    let result = w.replace_unmapped_block(doc.id, 0, block.id, block.revision, para("Edited"));
    assert!(
        matches!(&result, Err(CoreError::InvalidRequest(m)) if m.contains("left as it is")),
        "{result:?}"
    );
    let info = w.info(doc.id).unwrap();
    assert!(!info.dirty && !info.can_undo);
    assert_eq!(found(&w, doc.id, "Page one alpha"), 1);
    assert_eq!(
        render(&w, doc.id, 0).as_raw(),
        before.as_raw(),
        "the page is unchanged"
    );
}

#[test]
fn a_longer_single_line_replacement_stays_on_one_line() {
    let (w, doc, block) = open_unmapped();
    let long = "Edited block with a much longer sentence than the sixty four points it replaces";
    w.replace_unmapped_block(doc.id, PAGE, block.id, block.revision, para(long))
        .unwrap();
    let hits = w.search(doc.id, long.into()).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(
        hits[0].rects.len(),
        1,
        "wrapped onto several lines: {:?}",
        hits[0].rects
    );
    assert!(
        hits[0].rects[0].w > block.rect.w * 2.0,
        "{:?} vs {:?}",
        hits[0].rects[0],
        block.rect
    );
}

#[test]
fn an_unmapped_block_reports_the_box_its_replacement_would_use() {
    let (w, doc, block) = open_unmapped();
    let replace = block
        .replace_rect
        .expect("unmapped blocks carry a replacement box");
    assert_eq!(
        (replace.x, replace.y, replace.h),
        (block.rect.x, block.rect.y, block.rect.h)
    );
    assert!(
        replace.w > block.rect.w,
        "a single line may use the room to its right: {replace:?} vs {:?}",
        block.rect
    );
    let editable = w
        .text_blocks(doc.id, 0)
        .unwrap()
        .into_iter()
        .find(|b| text(b).contains("Quarterly"))
        .unwrap();
    assert!(
        editable.replace_rect.is_none(),
        "only unmapped blocks can be replaced"
    );
}

#[test]
fn a_replacement_can_be_moved_and_resized() {
    let (w, doc, block) = open_unmapped();
    let replace = block.replace_rect.unwrap();
    let frame = RectPt {
        x: replace.x + 60.0,
        y: replace.y + 80.0,
        w: 140.0,
        h: replace.h,
    };
    w.replace_unmapped_block_framed(
        doc.id,
        PAGE,
        block.id,
        block.revision,
        para("Moved block"),
        frame,
    )
    .unwrap();
    let hit = w.search(doc.id, "Moved block".into()).unwrap()[0].rects[0];
    assert!((hit.x - frame.x).abs() < 3.0, "{hit:?} vs {frame:?}");
    assert!((hit.y - frame.y).abs() < 6.0, "{hit:?} vs {frame:?}");
    assert_eq!(found(&w, doc.id, "flow"), 0, "the original text is gone");
}

#[test]
fn a_replacement_frame_off_the_page_is_kept_on_it() {
    let (w, doc, block) = open_unmapped();
    let size = w.info(doc.id).unwrap().pages[PAGE as usize].clone();
    let frame = RectPt {
        x: size.width_pt + 100.0,
        y: -50.0,
        w: 120.0,
        h: 12.0,
    };
    w.replace_unmapped_block_framed(
        doc.id,
        PAGE,
        block.id,
        block.revision,
        para("Kept inside"),
        frame,
    )
    .unwrap();
    let hit = w.search(doc.id, "Kept inside".into()).unwrap()[0].rects[0];
    assert!(
        hit.x >= 0.0 && hit.x + hit.w <= size.width_pt + 0.5,
        "{hit:?}"
    );
    assert!(hit.y >= -0.5, "{hit:?}");
}

#[test]
fn replaces_invisible_ocr_as_visible_searchable_text_and_undoes_it() {
    let w = worker();
    let doc = w.open(fixture("text_blocks.pdf"), None).unwrap();
    let block = w
        .text_blocks(doc.id, 0)
        .unwrap()
        .into_iter()
        .find(|block| text(block).contains("hidden ocr"))
        .unwrap();
    assert!(block.replace_rect.is_some(), "{block:?}");
    let before = render(&w, doc.id, 0);
    let next = w
        .replace_unmapped_block(doc.id, 0, block.id, block.revision, para("Corrected OCR"))
        .unwrap();
    assert!(next.info.can_undo);
    assert_eq!(found(&w, doc.id, "hidden ocr"), 0);
    assert_eq!(found(&w, doc.id, "Corrected OCR"), 1);
    assert_ne!(render(&w, doc.id, 0), before);
    assert!(!w.undo(doc.id).unwrap().can_undo);
    assert_eq!(render(&w, doc.id, 0), before);
}

#[test]
fn clearing_ocr_covers_only_the_original_scan_region() {
    use lopdf::{dictionary, Document, Object, Stream};
    let mut pdf = Document::with_version("1.7");
    let pages = pdf.new_object_id();
    let font = pdf.add_object(
        dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" },
    );
    let scan = pdf.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => 4, "Height" => 4,
            "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8,
        },
        vec![90; 16],
    ));
    let contents = pdf.add_object(Stream::new(dictionary! {},
        b"q 200 0 0 200 0 0 cm /Scan Do Q\nBT /F 18 Tf 1 g 3 Tr 1 0 0 1 30 130 Tm (Scanned word) Tj ET\n".to_vec()));
    let page = pdf.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 200.into(), 200.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F" => font }, "XObject" => dictionary! { "Scan" => scan } },
        "Contents" => contents,
    });
    pdf.set_object(
        pages,
        dictionary! { "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1 },
    );
    let root = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    pdf.trailer.set("Root", root);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ocr.pdf");
    pdf.save(&path).unwrap();

    let w = worker();
    let doc = w.open(path, None).unwrap();
    let block = w.text_blocks(doc.id, 0).unwrap().remove(0);
    assert_eq!(block.reasons, [ComplexReason::InvisibleText]);
    assert_eq!(block.scan_patch, Some(block.rect));
    assert_eq!(block.content.paragraphs[0].runs[0].style.color, "#000000");
    let before = render(&w, doc.id, 0);
    w.replace_unmapped_block(
        doc.id,
        0,
        block.id,
        block.revision,
        json!({"type":"doc","content":[{"type":"paragraph"}]}),
    )
    .unwrap();
    let after = render(&w, doc.id, 0);
    let r = block.rect;
    let center = ((r.x * 2.0 + r.w) as u32, (r.y * 2.0 + r.h) as u32);
    assert_eq!(before.get_pixel(center.0, center.1).0[..3], [90; 3]);
    // The patch takes the colour of the scan around the text, not white.
    assert_eq!(after.get_pixel(center.0, center.1).0[..3], [90; 3]);
    for (x, y, pixel) in before.enumerate_pixels() {
        let (xpt, ypt) = (x as f32 / 2.0, y as f32 / 2.0);
        if xpt < r.x - 1.0 || ypt < r.y - 1.0 || xpt > r.x + r.w + 1.0 || ypt > r.y + r.h + 1.0 {
            assert_eq!(
                after.get_pixel(x, y),
                pixel,
                "outside the OCR box at {x}, {y}"
            );
        }
    }
    assert_eq!(found(&w, doc.id, "Scanned word"), 0);
    w.undo(doc.id).unwrap();
    assert_eq!(render(&w, doc.id, 0), before);
}

/// A 40x40 scan of yellowed paper with a dark smudge where the OCR box will sit; the OCR text is
/// invisible and sits over the smudge.
fn tinted_scan_pdf(dir: &std::path::Path, paper: [u8; 3]) -> std::path::PathBuf {
    use lopdf::{dictionary, Document, Object, Stream};
    let mut pixels = Vec::new();
    for y in 0..40u32 {
        for x in 0..40u32 {
            // Page is 200 pt wide, so one image pixel is 5 pt; the text sits at 30..80 x 60..75 pt.
            let smudge = (6..16).contains(&x) && (25..28).contains(&y);
            pixels.extend(if smudge { [40, 40, 40] } else { paper });
        }
    }
    let mut pdf = Document::with_version("1.7");
    let pages = pdf.new_object_id();
    let font = pdf.add_object(
        dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" },
    );
    let scan = pdf.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => 40, "Height" => 40,
            "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8,
        },
        pixels,
    ));
    let contents = pdf.add_object(Stream::new(dictionary! {},
        b"q 200 0 0 200 0 0 cm /Scan Do Q\nBT /F 14 Tf 1 g 3 Tr 1 0 0 1 32 129 Tm (Scanned word) Tj ET\n".to_vec()));
    let page = pdf.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 200.into(), 200.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F" => font }, "XObject" => dictionary! { "Scan" => scan } },
        "Contents" => contents,
    });
    pdf.set_object(
        pages,
        dictionary! { "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1 },
    );
    let root = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    pdf.trailer.set("Root", root);
    let path = dir.join("tinted.pdf");
    pdf.save(&path).unwrap();
    path
}

#[test]
fn clearing_ocr_on_tinted_paper_leaves_no_white_box() {
    for paper in [[235, 215, 120], [200, 200, 205], [250, 250, 250]] {
        let dir = tempfile::tempdir().unwrap();
        let w = worker();
        let doc = w.open(tinted_scan_pdf(dir.path(), paper), None).unwrap();
        let block = w.text_blocks(doc.id, 0).unwrap().remove(0);
        assert!(block.scan_patch.is_some(), "{block:?}");
        w.replace_unmapped_block(
            doc.id,
            0,
            block.id,
            block.revision,
            json!({"type":"doc","content":[{"type":"paragraph"}]}),
        )
        .unwrap();
        let after = render(&w, doc.id, 0);
        let r = block.rect;
        // Every pixel of the patched box (even the one over the smudge) is the paper colour.
        let mut checked = 0;
        for (x, y, pixel) in after.enumerate_pixels() {
            let (xpt, ypt) = (x as f32 / 2.0, y as f32 / 2.0);
            if xpt > r.x + 1.0 && xpt < r.x + r.w - 1.0 && ypt > r.y + 1.0 && ypt < r.y + r.h - 1.0
            {
                checked += 1;
                for (got, want) in pixel.0[..3].iter().zip(paper) {
                    assert!(got.abs_diff(want) <= 3, "{paper:?} at {x},{y}: {pixel:?}");
                }
            }
        }
        assert!(checked > 20);
        w.close(doc.id).unwrap();
    }
}
