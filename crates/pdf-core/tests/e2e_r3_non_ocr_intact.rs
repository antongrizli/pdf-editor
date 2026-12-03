mod common;

use std::fs;
use std::io::{Cursor, Read};

use common::{assert_same_outside, copy_to_temp, fixture, render_page, text_lines_fixture, worker};
use image::{DynamicImage, ImageFormat, Rgb, RgbImage};
use pdf_core::{
    ConversionFormat, CoreError, DocId, MarkupKind, MarkupSpec, NoteSpec, RectPt, TextBlock,
    TileRequest,
};
use serde_json::json;

const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

fn para(text: &str) -> serde_json::Value {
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
        .map(|p| p.runs.iter().map(|r| r.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn has_dark_pixels(rgba: &image::RgbaImage) -> bool {
    rgba.pixels()
        .any(|p| p.0[0] < 100 && p.0[1] < 100 && p.0[2] < 100)
}

#[test]
fn f15_t1_open_render_tile_and_thumbnail_native_and_rotated() {
    let w = worker();
    let doc = w.open(fixture("three_pages.pdf"), None).unwrap();
    assert_eq!(doc.pages.len(), 3);
    assert_eq!(
        (doc.pages[0].width_pt, doc.pages[0].height_pt),
        (612.0, 792.0)
    );
    assert_eq!(doc.pages[2].rotation_deg, 90);
    assert_eq!(
        (doc.pages[2].width_pt, doc.pages[2].height_pt),
        (792.0, 612.0)
    );

    let tile0 = w
        .render_tile(TileRequest {
            doc: doc.id,
            page: 0,
            scale: 1.0,
            x: 0,
            y: 0,
            w: 612,
            h: 792,
        })
        .unwrap();
    assert!(tile0.starts_with(PNG_MAGIC));
    let img0 = image::load_from_memory(&tile0).unwrap().to_rgba8();
    assert_eq!(img0.dimensions(), (612, 792));
    assert!(
        has_dark_pixels(&img0),
        "page 0 should contain rendered text"
    );

    let tile2 = w
        .render_tile(TileRequest {
            doc: doc.id,
            page: 2,
            scale: 1.0,
            x: 0,
            y: 0,
            w: 792,
            h: 612,
        })
        .unwrap();
    assert!(tile2.starts_with(PNG_MAGIC));
    let img2 = image::load_from_memory(&tile2).unwrap().to_rgba8();
    assert_eq!(img2.dimensions(), (792, 612));
    assert!(
        has_dark_pixels(&img2),
        "rotated page 2 should contain rendered text"
    );

    let thumb = w.render_thumbnail(doc.id, 0, 160).unwrap();
    assert!(thumb.starts_with(PNG_MAGIC));
    let thumb_img = image::load_from_memory(&thumb).unwrap().to_rgba8();
    assert_eq!(thumb_img.width().max(thumb_img.height()), 160);

    w.close(doc.id).unwrap();
}

#[test]
fn f15_t1_search_and_select_text_on_native_pdf() {
    let w = worker();
    let doc = w.open(fixture("three_pages.pdf"), None).unwrap();
    let hits = w.search(doc.id, "alpha".into()).unwrap();
    let pages: Vec<u32> = hits.iter().map(|h| h.page).collect();
    assert_eq!(pages, vec![0, 2]);
    assert!(hits.iter().all(|h| !h.rects.is_empty()));
    w.close(doc.id).unwrap();

    let dir = tempfile::tempdir().unwrap();
    let lines_doc = w
        .open(text_lines_fixture(dir.path(), 0, None), None)
        .unwrap();
    let sel = w
        .select_text(lines_doc.id, 0, (74.0, 88.0), (95.0, 88.0))
        .unwrap();
    assert_eq!(sel.text, "Hello");
    assert_eq!(sel.rects.len(), 1);
    w.close(lines_doc.id).unwrap();
}

#[test]
fn f15_t1_text_blocks_text_tables_and_edit_insert_undo_redo() {
    let w = worker();
    let (_dir, path) = copy_to_temp("text_blocks.pdf", "tb.pdf");
    let doc = w.open(path, None).unwrap();

    let blocks = w.text_blocks(doc.id, 0).unwrap();
    let report_block = blocks
        .iter()
        .find(|b| block_text(b).contains("Quarterly Report"))
        .expect("Quarterly Report block")
        .clone();
    assert!(report_block.editable);

    let tables = w.text_tables(doc.id, 0).unwrap();
    assert_eq!(tables.len(), 1);
    assert_eq!((tables[0].rows, tables[0].cols), (3, 3));

    let edited = w
        .edit_text_block(
            doc.id,
            0,
            report_block.id,
            report_block.revision,
            para("Quarterly Results"),
        )
        .unwrap();
    assert!(!w
        .search(doc.id, "Quarterly Results".into())
        .unwrap()
        .is_empty());
    assert!(w
        .search(doc.id, "Quarterly Report".into())
        .unwrap()
        .is_empty());

    let inserted = w
        .insert_text_block(
            doc.id,
            0,
            edited.info.revision,
            RectPt {
                x: 72.0,
                y: 720.0,
                w: 220.0,
                h: 24.0,
            },
            para("Inserted footer line"),
        )
        .unwrap();
    assert!(inserted.info.can_undo);
    assert!(!w
        .search(doc.id, "Inserted footer line".into())
        .unwrap()
        .is_empty());

    let u1 = w.undo(doc.id).unwrap();
    assert!(u1.can_redo);
    assert!(w
        .search(doc.id, "Inserted footer line".into())
        .unwrap()
        .is_empty());
    assert!(!w
        .search(doc.id, "Quarterly Results".into())
        .unwrap()
        .is_empty());

    w.undo(doc.id).unwrap();
    assert!(!w
        .search(doc.id, "Quarterly Report".into())
        .unwrap()
        .is_empty());

    w.redo(doc.id).unwrap();
    assert!(!w
        .search(doc.id, "Quarterly Results".into())
        .unwrap()
        .is_empty());

    w.redo(doc.id).unwrap();
    assert!(!w
        .search(doc.id, "Inserted footer line".into())
        .unwrap()
        .is_empty());

    w.close(doc.id).unwrap();
}

#[test]
fn f15_t1_notes_and_markup_annotations_with_pixel_isolation() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let doc = w
        .open(text_lines_fixture(dir.path(), 0, None), None)
        .unwrap();

    let sel = w
        .select_text(doc.id, 0, (74.0, 88.0), (95.0, 88.0))
        .unwrap();
    assert!(!sel.rects.is_empty());

    let scale = 2.0;
    let before = render_page(&w, doc.id, 0, scale);

    let marked = w
        .add_markup(
            doc.id,
            0,
            doc.revision,
            MarkupSpec {
                kind: MarkupKind::Highlight,
                color: [255, 235, 0],
                rects: sel.rects.clone(),
            },
        )
        .unwrap();
    let noted = w
        .add_note(
            doc.id,
            0,
            marked.info.revision,
            NoteSpec {
                point: (250.0, 250.0),
                contents: "Check this".into(),
                color: [255, 200, 0],
            },
        )
        .unwrap();

    let annots = w.list_annotations(doc.id, 0, noted.info.revision).unwrap();
    assert_eq!(annots.len(), 2);
    assert!(annots.iter().any(|a| a.subtype == "Highlight"));
    assert!(annots
        .iter()
        .any(|a| a.subtype == "Text" && a.contents == "Check this"));

    let mut regions = sel.rects;
    regions.extend(annots.iter().map(|a| a.rect));

    let after = render_page(&w, doc.id, 0, scale);
    assert_ne!(before, after);
    assert_same_outside(&before, &after, scale, &regions, 2.0);

    w.close(doc.id).unwrap();
}

#[test]
fn f15_t1_prepare_markdown_and_export_conversion_markdown_and_docx() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let doc = w
        .open(text_lines_fixture(dir.path(), 0, None), None)
        .unwrap();

    let md = w.prepare_markdown(doc.id, doc.revision, vec![0]).unwrap();
    assert!(md.contains("Hello world"), "md: {md:?}");
    assert!(md.contains("Second line"), "md: {md:?}");

    let md_path = dir.path().join("native.md");
    w.export_conversion(
        doc.id,
        doc.revision,
        vec![0],
        ConversionFormat::Markdown,
        md_path.clone(),
        None,
    )
    .unwrap();
    let written_md = fs::read_to_string(&md_path).unwrap();
    assert!(written_md.contains("Hello world"));
    assert!(written_md.contains("Second line"));

    let docx_path = dir.path().join("native.docx");
    w.export_conversion(
        doc.id,
        doc.revision,
        vec![0],
        ConversionFormat::Docx,
        docx_path.clone(),
        None,
    )
    .unwrap();

    let mut archive = zip::ZipArchive::new(fs::File::open(&docx_path).unwrap()).unwrap();
    assert!(archive.by_name("[Content_Types].xml").is_ok());
    assert!(archive.by_name("_rels/.rels").is_ok());
    let mut xml = String::new();
    archive
        .by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    assert!(xml.contains("Hello world"));
    assert!(xml.contains("Second line"));

    w.close(doc.id).unwrap();
}

#[test]
fn f15_t1_prepare_markdown_on_scanned_pdf_degrades_gracefully_without_ocr() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let doc = w.new_document(612.0, 792.0, 1).unwrap();

    let mut img = RgbImage::from_pixel(120, 80, Rgb([255, 255, 255]));
    for y in 20..28 {
        for x in 15..105 {
            img.put_pixel(x, y, Rgb([20, 20, 20]));
        }
    }
    let mut png_bytes = Vec::new();
    DynamicImage::ImageRgb8(img)
        .write_to(&mut Cursor::new(&mut png_bytes), ImageFormat::Png)
        .unwrap();

    let placed = w
        .place_image(
            doc.id,
            0,
            doc.revision,
            RectPt {
                x: 72.0,
                y: 72.0,
                w: 468.0,
                h: 312.0,
            },
            png_bytes,
        )
        .unwrap();

    let md = w
        .prepare_markdown(doc.id, placed.info.revision, vec![0])
        .unwrap();
    assert!(
        md.contains("![Image 1](pdf-editor-assets/image-1.png)"),
        "expected graceful image markdown fallback, got: {md:?}"
    );
    assert_eq!(w.info(doc.id).unwrap().revision, placed.info.revision);

    let md_path = dir.path().join("scanned.md");
    w.export_conversion(
        doc.id,
        placed.info.revision,
        vec![0],
        ConversionFormat::Markdown,
        md_path.clone(),
        None,
    )
    .unwrap();
    let exported_md = fs::read_to_string(&md_path).unwrap();
    let start = exported_md
        .find("![Image 1](")
        .expect("exported markdown should contain image link");
    let rest = &exported_md[start + "![Image 1](".len()..];
    let end = rest.find(')').expect("closing paren for image link");
    let asset_rel = &rest[..end];
    assert!(
        asset_rel.starts_with("pdf-editor-assets-") && asset_rel.ends_with("/image-1.png"),
        "unexpected asset path: {asset_rel:?}"
    );
    assert!(dir.path().join(asset_rel).exists());

    let saved_pdf = dir.path().join("scanned_saved.pdf");
    w.save_as(doc.id, saved_pdf.clone()).unwrap();
    w.close(doc.id).unwrap();

    let reopened = w.open(saved_pdf, None).unwrap();
    assert_eq!(reopened.pages.len(), 1);
    let tile = w
        .render_tile(TileRequest {
            doc: reopened.id,
            page: 0,
            scale: 1.0,
            x: 0,
            y: 0,
            w: 612,
            h: 792,
        })
        .unwrap();
    assert!(tile.starts_with(PNG_MAGIC));
    w.close(reopened.id).unwrap();
}

#[test]
fn f15_t2_malformed_and_missing_files_fail_cleanly_and_keep_worker_healthy() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();

    assert!(matches!(
        w.open(fixture("not_a_pdf.pdf"), None),
        Err(CoreError::InvalidPdf(_))
    ));
    assert!(matches!(
        w.open(fixture("truncated.pdf"), None),
        Err(CoreError::InvalidPdf(_))
    ));
    assert!(matches!(
        w.open(dir.path().join("does_not_exist.pdf"), None),
        Err(CoreError::Io(_))
    ));

    let doc = w.open(fixture("three_pages.pdf"), None).unwrap();
    let tile = w
        .render_tile(TileRequest {
            doc: doc.id,
            page: 0,
            scale: 1.0,
            x: 0,
            y: 0,
            w: 200,
            h: 200,
        })
        .unwrap();
    assert!(tile.starts_with(PNG_MAGIC));
    assert_eq!(w.search(doc.id, "alpha".into()).unwrap().len(), 2);
    w.close(doc.id).unwrap();
}

#[test]
fn f15_t2_encrypted_and_owner_only_pdfs_error_and_recover() {
    let w = worker();

    assert!(matches!(
        w.open(fixture("encrypted.pdf"), None),
        Err(CoreError::PasswordRequired)
    ));
    assert!(matches!(
        w.open(fixture("encrypted.pdf"), Some("wrong".into())),
        Err(CoreError::WrongPassword)
    ));

    let enc = w
        .open(fixture("encrypted.pdf"), Some("secret".into()))
        .unwrap();
    assert!(enc.encrypted);
    assert!(!w.text_blocks(enc.id, 0).unwrap().is_empty());
    assert!(!w.search(enc.id, "alpha".into()).unwrap().is_empty());
    w.close(enc.id).unwrap();

    let owner = w.open(fixture("owner_only.pdf"), None).unwrap();
    assert!(owner.encrypted);
    assert_eq!(owner.pages.len(), 3);
    w.close(owner.id).unwrap();
}

#[test]
fn f15_t2_unknown_doc_and_page_out_of_range_keep_doc_and_worker_healthy() {
    let w = worker();
    let unknown = DocId(999_999);

    assert!(matches!(
        w.info(unknown),
        Err(CoreError::UnknownDoc(999_999))
    ));
    assert!(matches!(
        w.render_tile(TileRequest {
            doc: unknown,
            page: 0,
            scale: 1.0,
            x: 0,
            y: 0,
            w: 100,
            h: 100,
        }),
        Err(CoreError::UnknownDoc(999_999))
    ));
    assert!(matches!(
        w.search(unknown, "alpha".into()),
        Err(CoreError::UnknownDoc(999_999))
    ));
    assert!(matches!(
        w.text_blocks(unknown, 0),
        Err(CoreError::UnknownDoc(999_999))
    ));

    let doc = w.open(fixture("three_pages.pdf"), None).unwrap();
    assert!(matches!(
        w.render_tile(TileRequest {
            doc: doc.id,
            page: 99,
            scale: 1.0,
            x: 0,
            y: 0,
            w: 100,
            h: 100,
        }),
        Err(CoreError::PageOutOfRange { page: 99, count: 3 })
    ));
    assert!(matches!(
        w.render_thumbnail(doc.id, 99, 128),
        Err(CoreError::PageOutOfRange { page: 99, count: 3 })
    ));
    assert!(matches!(
        w.text_blocks(doc.id, 99),
        Err(CoreError::PageOutOfRange { page: 99, count: 3 })
    ));
    assert!(matches!(
        w.text_tables(doc.id, 99),
        Err(CoreError::PageOutOfRange { page: 99, count: 3 })
    ));
    assert!(matches!(
        w.select_text(doc.id, 99, (10.0, 10.0), (50.0, 20.0)),
        Err(CoreError::PageOutOfRange { page: 99, count: 3 })
    ));

    assert!(w.render_thumbnail(doc.id, 0, 128).is_ok());
    assert!(!w.text_blocks(doc.id, 0).unwrap().is_empty());
    assert_eq!(w.search(doc.id, "alpha".into()).unwrap().len(), 2);
    w.close(doc.id).unwrap();
}

#[test]
fn f15_t2_stale_revision_refuses_edits_and_exports_without_mutation() {
    let w = worker();
    let (dir, path) = copy_to_temp("text_blocks.pdf", "stale.pdf");
    let doc = w.open(path, None).unwrap();
    let blocks = w.text_blocks(doc.id, 0).unwrap();
    let block = blocks
        .iter()
        .find(|b| block_text(b).contains("Quarterly Report"))
        .unwrap();
    let stale_rev = doc.revision + 1;

    assert!(matches!(
        w.edit_text_block(doc.id, 0, block.id, stale_rev, para("Changed")),
        Err(CoreError::Stale)
    ));
    assert!(matches!(
        w.insert_text_block(
            doc.id,
            0,
            stale_rev,
            RectPt {
                x: 72.0,
                y: 720.0,
                w: 150.0,
                h: 24.0,
            },
            para("Inserted"),
        ),
        Err(CoreError::Stale)
    ));
    assert!(matches!(
        w.add_note(
            doc.id,
            0,
            stale_rev,
            NoteSpec {
                point: (100.0, 100.0),
                contents: "Note".into(),
                color: [255, 220, 0],
            },
        ),
        Err(CoreError::Stale)
    ));
    assert!(matches!(
        w.add_markup(
            doc.id,
            0,
            stale_rev,
            MarkupSpec {
                kind: MarkupKind::Highlight,
                color: [255, 235, 0],
                rects: vec![block.rect],
            },
        ),
        Err(CoreError::Stale)
    ));
    assert!(matches!(
        w.prepare_markdown(doc.id, stale_rev, vec![0]),
        Err(CoreError::Stale)
    ));

    let md_dest = dir.path().join("stale.md");
    assert!(matches!(
        w.export_conversion(
            doc.id,
            stale_rev,
            vec![0],
            ConversionFormat::Markdown,
            md_dest.clone(),
            None,
        ),
        Err(CoreError::Stale)
    ));
    assert!(!md_dest.exists());

    let info = w.info(doc.id).unwrap();
    assert_eq!(info.revision, doc.revision);
    assert!(!info.dirty);
    assert!(!info.can_undo);
    w.close(doc.id).unwrap();
}

#[test]
fn f15_t2_prepare_markdown_on_blank_doc_and_invalid_export_extension() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let doc = w.new_document(612.0, 792.0, 1).unwrap();

    let md = w.prepare_markdown(doc.id, doc.revision, vec![0]).unwrap();
    assert_eq!(md, "");

    let txt_dest = dir.path().join("invalid.txt");
    assert!(matches!(
        w.export_conversion(
            doc.id,
            doc.revision,
            vec![0],
            ConversionFormat::Markdown,
            txt_dest.clone(),
            None,
        ),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(!txt_dest.exists());

    let docx_dest = dir.path().join("invalid.docx");
    assert!(matches!(
        w.export_conversion(
            doc.id,
            doc.revision,
            vec![0],
            ConversionFormat::Docx,
            docx_dest.clone(),
            Some("# edited markdown".into()),
        ),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(!docx_dest.exists());

    w.close(doc.id).unwrap();
}

#[test]
fn f15_t2_save_as_roundtrip_preserves_edits_and_annotations_after_errors() {
    let w = worker();
    assert!(matches!(
        w.open(fixture("not_a_pdf.pdf"), None),
        Err(CoreError::InvalidPdf(_))
    ));

    let (dir, path) = copy_to_temp("three_pages.pdf", "recover.pdf");
    let doc = w.open(path, None).unwrap();

    assert!(matches!(
        w.text_blocks(doc.id, 99),
        Err(CoreError::PageOutOfRange { page: 99, count: 3 })
    ));
    assert!(matches!(
        w.add_note(
            doc.id,
            0,
            doc.revision + 1,
            NoteSpec {
                point: (120.0, 120.0),
                contents: "Stale note".into(),
                color: [255, 200, 0],
            },
        ),
        Err(CoreError::Stale)
    ));

    let inserted = w
        .insert_text_block(
            doc.id,
            0,
            doc.revision,
            RectPt {
                x: 72.0,
                y: 620.0,
                w: 220.0,
                h: 24.0,
            },
            para("Saved after recovery"),
        )
        .unwrap();
    let noted = w
        .add_note(
            doc.id,
            0,
            inserted.info.revision,
            NoteSpec {
                point: (240.0, 240.0),
                contents: "Recovered note".into(),
                color: [255, 200, 0],
            },
        )
        .unwrap();
    assert!(noted.info.dirty);

    let saved_path = dir.path().join("recovered_out.pdf");
    let outcome = w.save_as(doc.id, saved_path.clone()).unwrap();
    assert_eq!(outcome.path, saved_path);
    w.close(doc.id).unwrap();

    let reopened = w.open(saved_path, None).unwrap();
    let hits = w
        .search(reopened.id, "Saved after recovery".into())
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].page, 0);

    let annots = w
        .list_annotations(reopened.id, 0, reopened.revision)
        .unwrap();
    assert!(annots
        .iter()
        .any(|a| a.subtype == "Text" && a.contents == "Recovered note"));
    w.close(reopened.id).unwrap();
}
