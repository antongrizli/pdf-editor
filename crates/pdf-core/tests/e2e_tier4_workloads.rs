#![allow(clippy::type_complexity)]
mod e2e_common;

use std::io::Read;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

use image::{Rgb, RgbImage, RgbaImage};
use lopdf::{dictionary, Document, Object, Stream};
use ocr::{OcrEngine, OcrError, ProcessEngine};
use pdf_core::{
    ComplexReason, ConversionFormat, CoreError, DocInfo, DocWorker, MarkupKind, MarkupSpec,
    NoteSpec, OcrPageResult, TextBlock, TileRequest,
};
use tempfile::TempDir;

const TINTED_PAPER: [u8; 3] = [229, 215, 184];

fn tile(
    doc: pdf_core::DocId,
    page: u32,
    scale: f32,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
) -> TileRequest {
    TileRequest {
        doc,
        page,
        scale,
        x,
        y,
        w,
        h,
    }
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

fn assert_page_revisions_isolated(before: &DocInfo, after: &DocInfo, edited: &[u32]) {
    let after_revs =
        e2e_common::page_revisions(after).expect("DocInfo::pageRevisions must be present");
    let before_revs =
        e2e_common::page_revisions(before).expect("DocInfo::pageRevisions must be present");
    assert_eq!(after_revs.len(), after.pages.len());
    assert_eq!(before_revs.len(), after_revs.len());
    for (idx, &after_rev) in after_revs.iter().enumerate() {
        if edited.contains(&(idx as u32)) {
            assert!(
                after_rev > before_revs[idx],
                "edited page {idx} revision did not bump: {} -> {after_rev}",
                before_revs[idx]
            );
        } else {
            assert_eq!(
                after_rev, before_revs[idx],
                "unaffected page {idx} revision changed: {} -> {after_rev}",
                before_revs[idx]
            );
        }
    }
}

fn assert_page_revisions_structural(before: &DocInfo, after: &DocInfo) {
    let after_revs =
        e2e_common::page_revisions(after).expect("DocInfo::pageRevisions must be present");
    assert_eq!(after_revs.len(), after.pages.len());
    assert!(after.revision > before.revision);
    assert!(after_revs.iter().all(|&r| r == after.revision));
}

// ============================================================================
// S1: Multi-page scanned invoice OCR + searchable commit + save/reopen + edit
// ============================================================================

#[test]
fn t4_s1_multipage_scanned_invoice_ocr_searchable_save_and_scan_line_edit() {
    let w = e2e_common::worker();
    let (_dir, _init_path, doc) =
        e2e_common::make_scanned_pdf(&w, 4, 612.0, 792.0, 1275, 1650, TINTED_PAPER);

    let avail = ocr::probe_vision_availability();
    assert_eq!(avail.platform_supported, cfg!(target_os = "macos"));

    let ocr_list = w.ocr_pages(doc.id, doc.revision).unwrap();
    assert_eq!(ocr_list.pages.len(), 4);
    assert!(ocr_list.pages.iter().all(|p| p.eligible));

    let before_1x: Vec<RgbaImage> = (0..4)
        .map(|p| e2e_common::render_full_page(&w, doc.id, p, 1.0))
        .collect();
    let before_2x: Vec<RgbaImage> = (0..4)
        .map(|p| e2e_common::render_full_page(&w, doc.id, p, 2.0))
        .collect();

    // Parallel raster fetch + LTR multilingual invoice OCR payload across 4 pages.
    let mut results = std::thread::scope(|s| {
        let handles: Vec<_> = (0..4u32)
            .map(|p| {
                let wc = w.clone();
                let id = doc.id;
                let src = ocr_list.source;
                s.spawn(move || {
                    let raster = wc.ocr_raster(id, src, p).unwrap();
                    assert!(raster.pixels.width() > 0 && raster.pixels.height() > 0);
                    OcrPageResult {
                        page: p,
                        lines: vec![
                            e2e_common::ocr_line("Invoice 0417", 0.14, 0.19),
                            e2e_common::ocr_line("Рахунок 0417", 0.24, 0.29),
                            e2e_common::ocr_line("Total 1200", 0.49, 0.54),
                        ],
                    }
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .collect::<Vec<_>>()
    });
    results.sort_by_key(|r| r.page);

    let searchable = w
        .commit_searchable(
            doc.id,
            ocr_list.source,
            results,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();

    for p in 0..4u32 {
        assert_eq!(
            e2e_common::render_full_page(&w, searchable.id, p, 1.0),
            before_1x[p as usize]
        );
        assert_eq!(
            e2e_common::render_full_page(&w, searchable.id, p, 2.0),
            before_2x[p as usize]
        );
    }

    let ocr_after = w.ocr_pages(searchable.id, searchable.revision).unwrap();
    let edit_after = w
        .scan_edit_pages(searchable.id, searchable.revision)
        .unwrap();
    assert!(ocr_after.pages.iter().all(|p| !p.eligible));
    assert!(edit_after.pages.iter().all(|p| p.eligible));

    let dir2 = TempDir::new().unwrap();
    let mid_path = dir2.path().join("invoice_searchable.pdf");
    w.save_as(searchable.id, mid_path.clone()).unwrap();
    w.close(searchable.id).unwrap();

    let reopened = w.open(mid_path, None).unwrap();
    let hits = w.search(reopened.id, "Рахунок 0417".into()).unwrap();
    assert_eq!(hits.len(), 4);

    // Edit "Total 1200" -> "Total 1450" on page 0 via scan-line edit.
    let edit_src = w
        .scan_edit_pages(reopened.id, reopened.revision)
        .unwrap()
        .source;
    let total_line = e2e_common::ocr_line("Total 1200", 0.49, 0.54);
    let target = w
        .prepare_scan_lines(
            reopened.id,
            edit_src,
            0,
            vec![total_line],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap()
        .remove(0);
    assert_eq!(target.info().paper, Some(TINTED_PAPER));

    let before_edit_2x = e2e_common::render_full_page(&w, reopened.id, 0, 2.0);
    let patch_rect = target.info().rect;
    let font_pt = (target.info().size_pt * 0.85).clamp(6.0, 11.0);
    let committed = w
        .commit_scan_line(
            reopened.id,
            target,
            e2e_common::para_doc_styled("Total 1450", "Noto Sans", font_pt),
            None,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap()
        .info;
    assert_page_revisions_isolated(&reopened, &committed, &[0]);

    let after_edit_2x = e2e_common::render_full_page(&w, committed.id, 0, 2.0);
    e2e_common::assert_same_outside(&before_edit_2x, &after_edit_2x, 2.0, &[patch_rect], 2.0);
    assert_eq!(
        w.search(committed.id, "Total 1450".into()).unwrap().len(),
        1
    );
    assert_eq!(
        w.search(committed.id, "Total 1200".into()).unwrap().len(),
        3
    );

    w.undo(committed.id).unwrap();
    assert_eq!(
        w.search(committed.id, "Total 1200".into()).unwrap().len(),
        4
    );
    w.redo(committed.id).unwrap();
    assert_eq!(
        w.search(committed.id, "Total 1450".into()).unwrap().len(),
        1
    );

    let final_path = dir2.path().join("invoice_final.pdf");
    w.save_as(committed.id, final_path.clone()).unwrap();
    w.close(committed.id).unwrap();

    let final_doc = w.open(final_path, None).unwrap();
    assert_eq!(
        w.search(final_doc.id, "Total 1450".into()).unwrap().len(),
        1
    );
    assert_eq!(
        w.search(final_doc.id, "Рахунок 0417".into()).unwrap().len(),
        4
    );
    w.close(final_doc.id).unwrap();
}

// ============================================================================
// S2: Multi-page native report editing + multi-zoom + move_pages + undo/redo
// ============================================================================

#[test]
fn t4_s2_native_report_table_edit_multizoom_move_pages_and_undo_redo() {
    let w = e2e_common::worker();
    let (dir, path) = e2e_common::copy_to_temp("text_blocks.pdf", "report.pdf");
    let doc = w.open(path, None).unwrap();

    let blocks_p0 = w.text_blocks(doc.id, 0).unwrap();
    let tables_p0 = w.text_tables(doc.id, 0).unwrap();
    assert_eq!(tables_p0.len(), 1);
    assert_eq!((tables_p0[0].rows, tables_p0[0].cols), (3, 3));
    assert_eq!(w.source_builds(doc.id).unwrap(), 1);

    let report_blk = blocks_p0
        .iter()
        .find(|b| block_text(b).contains("Quarterly Report"))
        .unwrap();
    let edited = w
        .edit_text_block(
            doc.id,
            0,
            report_blk.id,
            report_blk.revision,
            e2e_common::para_doc("Annual Summary"),
        )
        .unwrap()
        .info;
    assert_page_revisions_isolated(&doc, &edited, &[0]);

    let footer_edited = w
        .insert_text_block(
            edited.id,
            1,
            edited.revision,
            e2e_common::rect(72.0, 480.0, 260.0, 24.0),
            e2e_common::para_doc("Page One Footer S2"),
        )
        .unwrap()
        .info;
    assert_page_revisions_isolated(&edited, &footer_edited, &[1]);

    // Multi-zoom tile renders (0.75x, 1.5x, 8.0x clipped) + 160px thumbnails across pages.
    for p in 0..footer_edited.pages.len() as u32 {
        let info_p = &footer_edited.pages[p as usize];
        for scale in [0.75_f32, 1.5_f32] {
            let tw = (info_p.width_pt * scale).ceil().min(512.0) as u32;
            let th = (info_p.height_pt * scale).ceil().min(512.0) as u32;
            let png = w
                .render_tile(tile(footer_edited.id, p, scale, 0, 0, tw, th))
                .unwrap();
            assert_eq!(e2e_common::png_dims(&png), (tw, th));
        }
        let clipped_8x = w
            .render_tile(tile(footer_edited.id, p, 8.0, 200, 200, 512, 512))
            .unwrap();
        assert_eq!(e2e_common::png_dims(&clipped_8x), (512, 512));
        let thumb = w.render_thumbnail(footer_edited.id, p, 160).unwrap();
        let (thumb_w, thumb_h) = e2e_common::png_dims(&thumb);
        assert_eq!(thumb_w.max(thumb_h), 160);
    }

    // Reorder page 0 -> index 2, verify structural revision bump & search hit page tracking.
    let moved = w.move_pages(footer_edited.id, vec![0], 2).unwrap();
    assert_page_revisions_structural(&footer_edited, &moved);
    let hits_moved = w.search(moved.id, "Annual Summary".into()).unwrap();
    assert_eq!(hits_moved.len(), 1);
    assert_eq!(hits_moved[0].page, 2);

    let undone = w.undo(moved.id).unwrap();
    assert_page_revisions_structural(&moved, &undone);
    assert_eq!(
        w.search(undone.id, "Annual Summary".into()).unwrap()[0].page,
        0
    );

    let redone = w.redo(undone.id).unwrap();
    assert_page_revisions_structural(&undone, &redone);
    assert_eq!(
        w.search(redone.id, "Annual Summary".into()).unwrap()[0].page,
        2
    );
    let pre_save_thumb = e2e_common::decode_png(&w.render_thumbnail(redone.id, 2, 160).unwrap());

    let out = dir.path().join("report_final.pdf");
    w.save_as(redone.id, out.clone()).unwrap();
    w.close(redone.id).unwrap();

    let reopened = w.open(out, None).unwrap();
    assert_eq!(
        w.search(reopened.id, "Annual Summary".into()).unwrap()[0].page,
        2
    );
    assert_eq!(
        w.search(reopened.id, "Page One Footer S2".into()).unwrap()[0].page,
        0
    );
    let reopened_thumb = e2e_common::decode_png(&w.render_thumbnail(reopened.id, 2, 160).unwrap());
    assert!(e2e_common::max_channel_diff(&pre_save_thumb, &reopened_thumb) <= 2);
    w.close(reopened.id).unwrap();
}

// ============================================================================
// S3: Rapid zoom/pan tile burst + concurrent search + annotation + save
// ============================================================================

#[test]
fn t4_s3_rapid_zoom_pan_burst_concurrent_search_annotation_and_save() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let pdf = e2e_common::make_lopdf_mixed_pdf(dir.path(), "burst10.pdf", 10, true);
    let doc = w.open(pdf, None).unwrap();
    let gen = Arc::new(AtomicU64::new(1));

    std::thread::scope(|s| {
        let mut prefetch_handles = Vec::new();
        for (i, scale) in [0.5_f32, 1.0, 2.0, 4.0, 1.0, 2.0].iter().enumerate() {
            let wc = w.clone();
            let id = doc.id;
            let gen_c = Arc::clone(&gen);
            let p = (i as u32) % 10;
            let sc = *scale;
            prefetch_handles.push(s.spawn(move || {
                wc.render_tile_raw_with_priority(
                    tile(id, p, sc, 0, 0, 256, 256),
                    DocWorker::PRIORITY_PREFETCH,
                    Some((gen_c, 1)),
                )
            }));
        }

        // Mid-burst viewport generation bump cancels stale prefetch work cleanly.
        std::thread::sleep(Duration::from_millis(2));
        gen.store(2, Ordering::Release);

        let search_handle = s.spawn(|| w.search(doc.id, "marker_7".into()).unwrap());
        let info_handle = s.spawn(|| w.info(doc.id).unwrap());

        let mut vis_handles = Vec::new();
        for p in [0_u32, 3, 7, 9] {
            let wc = w.clone();
            let id = doc.id;
            let gen_c = Arc::clone(&gen);
            let thumb_gen = Arc::clone(&gen);
            vis_handles.push(s.spawn(move || {
                let raw = wc
                    .render_tile_raw_with_priority(
                        tile(id, p, 2.0, 64, 64, 512, 512),
                        DocWorker::PRIORITY_VISIBLE,
                        Some((gen_c, 2)),
                    )
                    .unwrap();
                assert_eq!((raw.width, raw.height), (512, 512));
                let thumb = wc
                    .render_thumbnail_raw_with_priority(
                        id,
                        p,
                        140,
                        DocWorker::PRIORITY_THUMBNAIL,
                        Some((thumb_gen, 2)),
                    )
                    .unwrap();
                assert_eq!(thumb.width.max(thumb.height), 140);
            }));
        }

        for h in prefetch_handles {
            match h.join().unwrap() {
                Ok(raw) => assert_eq!((raw.width, raw.height), (256, 256)),
                Err(CoreError::Cancelled) => {}
                Err(other) => panic!("unexpected prefetch error: {other:?}"),
            }
        }
        for h in vis_handles {
            h.join().unwrap();
        }
        let hits = search_handle.join().unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].page, 7);
        assert_eq!(info_handle.join().unwrap().pages.len(), 10);
    });

    // Annotate page 3 with highlight + sticky note and verify isolated page_revisions.
    let marked = w
        .add_markup(
            doc.id,
            3,
            doc.revision,
            MarkupSpec {
                kind: MarkupKind::Highlight,
                color: [255, 235, 0],
                rects: vec![e2e_common::rect(72.0, 80.0, 180.0, 24.0)],
            },
        )
        .unwrap()
        .info;
    assert_page_revisions_isolated(&doc, &marked, &[3]);

    let noted = w
        .add_note(
            marked.id,
            3,
            marked.revision,
            NoteSpec {
                point: (140.0, 140.0),
                contents: "Burst S3 Note".into(),
                color: [255, 210, 60],
            },
        )
        .unwrap()
        .info;
    assert_page_revisions_isolated(&marked, &noted, &[3]);

    let p3_rendered = e2e_common::render_full_page(&w, noted.id, 3, 1.0);
    let out = dir.path().join("burst10_saved.pdf");
    w.save_as(noted.id, out.clone()).unwrap();
    w.close(noted.id).unwrap();

    let reopened = w.open(out, None).unwrap();
    let annots = w
        .list_annotations(reopened.id, 3, reopened.revision)
        .unwrap();
    assert!(annots.iter().any(|a| a.subtype == "Highlight"));
    assert!(annots
        .iter()
        .any(|a| a.subtype == "Text" && a.contents == "Burst S3 Note"));
    let p3_reopened = e2e_common::render_full_page(&w, reopened.id, 3, 1.0);
    assert!(e2e_common::max_channel_diff(&p3_rendered, &p3_reopened) <= 2);
    w.close(reopened.id).unwrap();
}

// ============================================================================
// S4: Degraded non-Vision session end-to-end (scan view, native edit, export)
// ============================================================================

#[test]
fn t4_s4_degraded_non_vision_session_end_to_end() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();

    // Probe Vision capability read-only (never triggers OCR model load).
    let avail = ocr::probe_vision_availability();
    assert_eq!(avail.platform_supported, cfg!(target_os = "macos"));

    // 1. Mixed document: view scanned page 1, export Markdown/DOCX without Vision OCR.
    let mixed_path = e2e_common::mixed_document_pdf(&w, dir.path(), "s4_mixed.pdf");
    let mixed = w.open(mixed_path, None).unwrap();
    let scan_tile = w
        .render_tile(tile(mixed.id, 1, 1.0, 0, 0, 612, 792))
        .unwrap();
    assert_eq!(e2e_common::png_dims(&scan_tile), (612, 792));
    assert!(e2e_common::dark_pixel_count(&scan_tile) > 100);
    let scan_thumb = w.render_thumbnail(mixed.id, 1, 160).unwrap();
    assert!(e2e_common::is_png_bytes(&scan_thumb));

    let md = w
        .prepare_markdown(mixed.id, mixed.revision, vec![0, 1, 2])
        .unwrap();
    assert!(md.contains("Mixed page zero native text"));
    assert!(md.contains("![Image 1](pdf-editor-assets/image-1.png)"));
    assert!(md.contains("Mixed page two rotated text"));

    let md_dest = dir.path().join("s4_mixed.md");
    w.export_conversion(
        mixed.id,
        mixed.revision,
        vec![0, 1, 2],
        ConversionFormat::Markdown,
        md_dest.clone(),
        None,
    )
    .unwrap();
    assert!(std::fs::read_to_string(&md_dest)
        .unwrap()
        .contains("Mixed page zero native text"));

    let docx_dest = dir.path().join("s4_mixed.docx");
    w.export_conversion(
        mixed.id,
        mixed.revision,
        vec![0, 1, 2],
        ConversionFormat::Docx,
        docx_dest.clone(),
        None,
    )
    .unwrap();
    let mut zip = zip::ZipArchive::new(std::fs::File::open(&docx_dest).unwrap()).unwrap();
    let mut doc_xml = String::new();
    zip.by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut doc_xml)
        .unwrap();
    assert!(doc_xml.contains("Mixed page zero native text"));
    w.close(mixed.id).unwrap();

    // 2. Native text/table editing, insert, note, rotate & save/reopen without Vision.
    let (_tb_dir, tb_path) = e2e_common::copy_to_temp("text_blocks.pdf", "s4_native.pdf");
    let native = w.open(tb_path, None).unwrap();
    let blocks = w.text_blocks(native.id, 0).unwrap();
    let tables = w.text_tables(native.id, 0).unwrap();
    assert_eq!(tables.len(), 1);
    let title = blocks
        .iter()
        .find(|b| block_text(b).contains("Quarterly Report"))
        .unwrap();
    let after_edit = w
        .edit_text_block(
            native.id,
            0,
            title.id,
            title.revision,
            e2e_common::para_doc("Offline Report S4"),
        )
        .unwrap()
        .info;
    assert_page_revisions_isolated(&native, &after_edit, &[0]);

    let after_insert = w
        .insert_text_block(
            after_edit.id,
            1,
            after_edit.revision,
            e2e_common::rect(72.0, 460.0, 250.0, 24.0),
            e2e_common::para_doc("Non-Vision Inserted Text"),
        )
        .unwrap()
        .info;
    let after_note = w
        .add_note(
            after_insert.id,
            0,
            after_insert.revision,
            NoteSpec {
                point: (100.0, 200.0),
                contents: "Non-Vision Note".into(),
                color: [255, 230, 90],
            },
        )
        .unwrap()
        .info;
    let after_rot = w.rotate_pages(after_note.id, vec![2], 1).unwrap();
    assert_page_revisions_isolated(&after_note, &after_rot, &[2]);

    let saved_native = dir.path().join("s4_native_saved.pdf");
    w.save_as(after_rot.id, saved_native.clone()).unwrap();
    w.close(after_rot.id).unwrap();

    let reopened = w.open(saved_native, None).unwrap();
    assert_eq!(
        w.search(reopened.id, "Offline Report S4".into())
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        w.search(reopened.id, "Non-Vision Inserted Text".into())
            .unwrap()
            .len(),
        1
    );
    assert_eq!(reopened.pages[2].rotation_deg, 90);
    let annots = w
        .list_annotations(reopened.id, 0, reopened.revision)
        .unwrap();
    assert!(annots.iter().any(|a| a.contents == "Non-Vision Note"));
    w.close(reopened.id).unwrap();
}

// ============================================================================
// S5: Complex mixed PDF (native + scan + Form XObject + 3 Tr hidden + blank)
// ============================================================================

#[test]
fn t4_s5_complex_mixed_pdf_form_xobject_hidden_text_blank_pipeline() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();

    let mut pdf = Document::with_version("1.7");
    let parent = pdf.new_object_id();
    let image = pdf.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => 2,
            "Height" => 2,
            "ColorSpace" => "DeviceGray",
            "BitsPerComponent" => 8,
        },
        vec![220, 200, 210, 230],
    ));
    let font = pdf.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let form = pdf.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
            "Resources" => dictionary! { "XObject" => dictionary! { "Im" => image } },
        },
        b"100 0 0 100 0 0 cm /Im Do".to_vec(),
    ));
    let resources = pdf.add_object(dictionary! {
        "XObject" => dictionary! { "Im" => image, "Fm" => form },
        "Font" => dictionary! { "F" => font },
    });

    let page_specs: [(&str, Option<i64>, Option<[i64; 4]>); 5] = [
        ("BT /F 14 Tf 72 700 Td (Native Header S5) Tj ET", None, None),
        ("612 0 0 792 0 0 cm /Im Do", None, None),
        ("6 0 0 7 0 0 cm /Fm Do", Some(90), Some([20, 30, 580, 690])),
        (
            "q 612 0 0 792 0 0 cm /Im Do Q BT /F 12 Tf 72 700 Td 3 Tr (PreExisting Hidden) Tj ET",
            None,
            None,
        ),
        ("", None, None),
    ];

    let mut kids = Vec::with_capacity(5);
    for (ops, rot, crop) in page_specs {
        let stream = pdf.add_object(Stream::new(dictionary! {}, ops.as_bytes().to_vec()));
        let mut page = dictionary! {
            "Type" => "Page",
            "Parent" => parent,
            "Resources" => resources,
            "Contents" => stream,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        };
        if let Some(r) = rot {
            page.set("Rotate", r);
        }
        if let Some(c) = crop {
            page.set(
                "CropBox",
                vec![c[0].into(), c[1].into(), c[2].into(), c[3].into()],
            );
        }
        kids.push(Object::Reference(pdf.add_object(page)));
    }
    pdf.set_object(
        parent,
        dictionary! { "Type" => "Pages", "Count" => 5, "Kids" => kids },
    );
    let root = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => parent });
    pdf.trailer.set("Root", root);
    let path = dir.path().join("s5_complex.pdf");
    pdf.save(&path).unwrap();

    let doc = w.open(path, None).unwrap();
    let ocr_list = w.ocr_pages(doc.id, doc.revision).unwrap();
    let edit_list = w.scan_edit_pages(doc.id, doc.revision).unwrap();
    let expected = [false, true, true, false, false];
    assert_eq!(
        ocr_list
            .pages
            .iter()
            .map(|p| p.eligible)
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(
        edit_list
            .pages
            .iter()
            .map(|p| p.eligible)
            .collect::<Vec<_>>(),
        expected
    );

    // Raster & commit searchable OCR on eligible scan pages (1 and 2).
    let r1 = w.ocr_raster(doc.id, ocr_list.source, 1).unwrap();
    let r2 = w.ocr_raster(doc.id, ocr_list.source, 2).unwrap();
    assert!(r1.pixels.width() > 0 && r2.pixels.width() > 0);
    assert!(
        r2.pixels.width() > r2.pixels.height(),
        "rotated Form XObject page 2 should be landscape"
    );

    let committed = w
        .commit_searchable(
            doc.id,
            ocr_list.source,
            vec![
                OcrPageResult {
                    page: 1,
                    lines: vec![e2e_common::ocr_line("OCR Page One S5", 0.25, 0.30)],
                },
                OcrPageResult {
                    page: 2,
                    lines: vec![e2e_common::ocr_line("OCR Form Page Two S5", 0.25, 0.30)],
                },
            ],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();

    assert_eq!(
        w.search(committed.id, "Native Header S5".into()).unwrap()[0].page,
        0
    );
    assert_eq!(
        w.search(committed.id, "OCR Page One S5".into()).unwrap()[0].page,
        1
    );
    assert_eq!(
        w.search(committed.id, "OCR Form Page Two S5".into())
            .unwrap()[0]
            .page,
        2
    );
    assert_eq!(
        w.search(committed.id, "PreExisting Hidden".into()).unwrap()[0].page,
        3
    );

    let p3_blocks = w.text_blocks(committed.id, 3).unwrap();
    assert!(p3_blocks
        .iter()
        .any(|b| b.reasons.contains(&ComplexReason::InvisibleText)));
    assert!(w.text_blocks(committed.id, 4).unwrap().is_empty());

    w.close(committed.id).unwrap();
}

// ============================================================================
// S6: High-density scan editing (tinted + patterned + overlap + retry + LaMa)
// ============================================================================

#[cfg(unix)]
#[test]
fn t4_s6_high_density_scan_edit_tinted_patterned_overlap_retry_and_lama() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let (helper, model, started, proceed) =
        e2e_common::make_gated_inpaint_helper(dir.path(), "s6_lama");

    let mut doc = w.new_document(240.0, 300.0, 2).unwrap();
    // Page 0: 12 dark bars on uniform tinted paper.
    let mut p0_bars = Vec::new();
    let mut p0_lines = Vec::new();
    for i in 0..10u32 {
        let y_top = 0.04 + (i as f32) * 0.07;
        let y_bot = y_top + 0.03;
        let row = (((y_top + y_bot) * 0.5) * 600.0) as u32;
        p0_bars.push(row.saturating_sub(4));
        p0_lines.push(e2e_common::ocr_line(
            &format!("DenseLine {i:02}"),
            y_top,
            y_bot,
        ));
    }
    // Two separable lines near bottom (matching overlapping_scan_lines_doc geometry).
    p0_bars.push(470);
    p0_bars.push(510);
    p0_lines.push(e2e_common::ocr_line("Sep A", 0.77, 0.82));
    p0_lines.push(e2e_common::ocr_line("Sep B", 0.817, 0.867));

    let p0_png = e2e_common::make_scan_png(480, 600, TINTED_PAPER, false, &p0_bars);
    doc = w
        .place_image(
            doc.id,
            0,
            doc.revision,
            e2e_common::rect(0.0, 0.0, 240.0, 300.0),
            p0_png,
        )
        .unwrap()
        .info;

    // Page 1: patterned paper with 2 dark bars.
    let p1_png = e2e_common::make_scan_png(480, 600, [0, 0, 0], true, &[171, 351]);
    doc = w
        .place_image(
            doc.id,
            1,
            doc.revision,
            e2e_common::rect(0.0, 0.0, 240.0, 300.0),
            p1_png,
        )
        .unwrap()
        .info;
    let p1_lines = vec![
        e2e_common::ocr_line("Patterned 01", 0.27, 0.32),
        e2e_common::ocr_line("Patterned 02", 0.57, 0.62),
    ];

    let edit_src = w.scan_edit_pages(doc.id, doc.revision).unwrap().source;
    let p0_targets = w
        .prepare_scan_lines(
            doc.id,
            edit_src,
            0,
            p0_lines,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert_eq!(p0_targets.len(), 12);
    for t in &p0_targets {
        assert_eq!(t.info().reason, None);
        assert_eq!(t.info().paper, Some(TINTED_PAPER));
    }
    assert!(
        p0_targets[10].info().rect.y + p0_targets[10].info().rect.h <= p0_targets[11].info().rect.y
    );

    let p1_targets = w
        .prepare_scan_lines(
            doc.id,
            edit_src,
            1,
            p1_lines,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert_eq!(p1_targets.len(), 2);
    assert!(p1_targets.iter().all(|t| t.info().reconstruct_background));

    // Contrast retry simulation on p0 line 0, then commit_scan_line.
    let crop = w.scan_line_crop(doc.id, p0_targets[0].clone()).unwrap();
    let contrast = RgbImage::from_fn(crop.width(), crop.height(), |x, y| {
        let [r, g, b] = crop.get_pixel(x, y).0;
        let luma = (3 * u32::from(r) + 6 * u32::from(g) + u32::from(b)) / 10;
        if luma < 140 {
            Rgb([255, 255, 255])
        } else {
            Rgb([0, 0, 0])
        }
    });
    assert!(contrast.pixels().any(|p| p.0 == [255, 255, 255]));
    assert!(contrast.pixels().any(|p| p.0 == [0, 0, 0]));

    let p0_before_2x = e2e_common::render_full_page(&w, doc.id, 0, 2.0);
    let p0_patch = p0_targets[0].info().rect;
    let p0_font = (p0_targets[0].info().size_pt * 0.85).clamp(6.0, 11.0);
    let p0_box = p0_targets[0].info().frame;
    let after_p0 = w
        .commit_scan_line(
            doc.id,
            p0_targets[0].clone(),
            e2e_common::para_doc_styled("Dense Replaced 00", "Noto Sans", p0_font),
            Some(p0_box),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap()
        .info;
    let p0_after_2x = e2e_common::render_full_page(&w, after_p0.id, 0, 2.0);
    e2e_common::assert_same_outside(&p0_before_2x, &p0_after_2x, 2.0, &[p0_patch], 2.0);

    // Re-prepare p1 after p0 commit bumped revision, then run gated LaMa reconstruct concurrently with PRIORITY_VISIBLE tiles.
    let edit_src2 = w
        .scan_edit_pages(after_p0.id, after_p0.revision)
        .unwrap()
        .source;
    let p1_target = w
        .prepare_scan_lines(
            after_p0.id,
            edit_src2,
            1,
            vec![e2e_common::ocr_line("Patterned 01", 0.27, 0.32)],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap()
        .remove(0);

    let recon_done = Arc::new(AtomicBool::new(false));
    let recon_png = std::thread::scope(|s| {
        let wc = w.clone();
        let id = after_p0.id;
        let t_c = p1_target.clone();
        let done_c = Arc::clone(&recon_done);
        let handle = s.spawn(move || {
            let png = wc
                .reconstruct_scan_line(id, t_c, helper, model, Arc::new(AtomicBool::new(false)))
                .unwrap();
            done_c.store(true, Ordering::SeqCst);
            png
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        while !started.exists() {
            assert!(Instant::now() < deadline, "gated LaMa helper never started");
            std::thread::sleep(Duration::from_millis(5));
        }

        for page in [0_u32, 1] {
            let raw = w
                .render_tile_raw_with_priority(
                    tile(after_p0.id, page, 1.0, 0, 0, 240, 300),
                    DocWorker::PRIORITY_VISIBLE,
                    None,
                )
                .unwrap();
            assert_eq!((raw.width, raw.height), (240, 300));
        }
        assert!(!recon_done.load(Ordering::SeqCst));
        std::fs::write(&proceed, b"go").unwrap();
        handle.join().unwrap()
    });
    assert!(e2e_common::is_png_bytes(&recon_png));

    let p1_font = (p1_target.info().size_pt * 0.85).clamp(6.0, 11.0);
    let after_p1 = w
        .commit_scan_line(
            after_p0.id,
            p1_target,
            e2e_common::para_doc_styled("Patterned Replaced", "Noto Sans", p1_font),
            None,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap()
        .info;
    assert_eq!(
        w.search(after_p1.id, "Patterned Replaced".into())
            .unwrap()
            .len(),
        1
    );

    w.undo(after_p1.id).unwrap();
    assert!(w
        .search(after_p1.id, "Patterned Replaced".into())
        .unwrap()
        .is_empty());
    w.redo(after_p1.id).unwrap();
    assert_eq!(
        w.search(after_p1.id, "Patterned Replaced".into())
            .unwrap()
            .len(),
        1
    );

    let saved = dir.path().join("s6_saved.pdf");
    w.save_as(after_p1.id, saved.clone()).unwrap();
    w.close(after_p1.id).unwrap();
    let reopened = w.open(saved, None).unwrap();
    assert_eq!(
        w.search(reopened.id, "Dense Replaced 00".into())
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        w.search(reopened.id, "Patterned Replaced".into())
            .unwrap()
            .len(),
        1
    );
    w.close(reopened.id).unwrap();
}

// ============================================================================
// S7: Large 80-page doc tile nav, thumbnail scroll, single-page edit & search
// ============================================================================

#[test]
fn t4_s7_large_80_page_document_navigation_edit_invalidation_and_search() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let path = e2e_common::make_lopdf_mixed_pdf(dir.path(), "doc80.pdf", 80, false);
    let doc = w.open(path, None).unwrap();
    assert_eq!(doc.pages.len(), 80);
    assert_eq!(
        e2e_common::page_revisions(&doc),
        Some(vec![doc.revision; 80])
    );

    // Virtualized thumbnail windows (0..10, 35..45, 70..80) + visible tiles on 0, 42, 79.
    for range in [0..10u32, 35..45u32, 70..80u32] {
        for p in range {
            let th = w
                .render_thumbnail_raw_with_priority(
                    doc.id,
                    p,
                    120,
                    DocWorker::PRIORITY_THUMBNAIL,
                    None,
                )
                .unwrap();
            assert_eq!(th.width.max(th.height), 120);
        }
    }
    let p0_before = e2e_common::render_full_page(&w, doc.id, 0, 1.0);
    let p42_before = e2e_common::render_full_page(&w, doc.id, 42, 1.0);
    let p79_before = e2e_common::render_full_page(&w, doc.id, 79, 1.0);

    let edited = w
        .insert_text_block(
            doc.id,
            42,
            doc.revision,
            e2e_common::rect(72.0, 200.0, 320.0, 36.0),
            e2e_common::para_doc("Page42 Updated Marker"),
        )
        .unwrap()
        .info;
    assert_page_revisions_isolated(&doc, &edited, &[42]);

    assert_eq!(
        e2e_common::render_full_page(&w, edited.id, 0, 1.0),
        p0_before
    );
    assert_ne!(
        e2e_common::render_full_page(&w, edited.id, 42, 1.0),
        p42_before
    );
    assert_eq!(
        e2e_common::render_full_page(&w, edited.id, 79, 1.0),
        p79_before
    );

    let h42 = w.search(edited.id, "Page42 Updated Marker".into()).unwrap();
    assert_eq!(h42.len(), 1);
    assert_eq!(h42[0].page, 42);
    let h79 = w.search(edited.id, "marker_79".into()).unwrap();
    assert_eq!(h79.len(), 1);
    assert_eq!(h79[0].page, 79);

    let saved = dir.path().join("doc80_saved.pdf");
    w.save_as(edited.id, saved.clone()).unwrap();
    w.close(edited.id).unwrap();

    let reopened = w.open(saved, None).unwrap();
    assert_eq!(reopened.pages.len(), 80);
    assert_eq!(
        w.search(reopened.id, "Page42 Updated Marker".into())
            .unwrap()[0]
            .page,
        42
    );
    assert_eq!(
        w.search(reopened.id, "marker_79".into()).unwrap()[0].page,
        79
    );
    w.close(reopened.id).unwrap();
}

// ============================================================================
// S8: Adversarial error recovery keeping DocWorker & OCR engine healthy
// ============================================================================

#[test]
fn t4_s8_adversarial_error_recovery_keeps_worker_healthy() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();

    // 1. Corrupt & missing files.
    assert!(matches!(
        w.open(e2e_common::fixture("not_a_pdf.pdf"), None),
        Err(CoreError::InvalidPdf(_))
    ));
    assert!(matches!(
        w.open(e2e_common::fixture("truncated.pdf"), None),
        Err(CoreError::InvalidPdf(_))
    ));
    assert!(matches!(
        w.open(dir.path().join("missing_file.pdf"), None),
        Err(CoreError::Io(_))
    ));

    // 2. Password-protected & owner-only PDFs.
    assert!(matches!(
        w.open(e2e_common::fixture("encrypted.pdf"), None),
        Err(CoreError::PasswordRequired)
    ));
    assert!(matches!(
        w.open(e2e_common::fixture("encrypted.pdf"), Some("wrong".into())),
        Err(CoreError::WrongPassword)
    ));
    let owner = w.open(e2e_common::fixture("owner_only.pdf"), None).unwrap();
    assert!(!w.text_blocks(owner.id, 0).unwrap().is_empty());
    assert_eq!(
        w.ocr_pages(owner.id, owner.revision).unwrap().pages.len(),
        owner.pages.len()
    );
    w.close(owner.id).unwrap();

    // 3. Invalid image bytes & 0-px image rejection on ProcessEngine.
    let blank = w.new_document(612.0, 792.0, 1).unwrap();
    assert!(matches!(
        w.place_image(
            blank.id,
            0,
            blank.revision,
            e2e_common::rect(0.0, 0.0, 100.0, 100.0),
            b"not-an-image".to_vec(),
        ),
        Err(CoreError::InvalidRequest(_))
    ));
    w.close(blank.id).unwrap();

    let proc_engine = ProcessEngine::new();
    let zero_res = proc_engine.recognize(&RgbImage::new(0, 0), &[]);
    assert!(matches!(
        zero_res,
        Err(OcrError::InvalidImageSize {
            width: 0,
            height: 0
        } | OcrError::UnsupportedPlatform
            | OcrError::Vision(_))
    ));

    // 4. UnknownDoc, PageOutOfRange, Stale revision, and failing mock inpaint helper.
    let missing_id = pdf_core::DocId(999_999);
    assert!(matches!(
        w.info(missing_id),
        Err(CoreError::UnknownDoc(999_999))
    ));

    let (_tb_dir, tb_path) = e2e_common::copy_to_temp("text_blocks.pdf", "s8_tb.pdf");
    let tb_doc = w.open(tb_path, None).unwrap();
    assert!(matches!(
        w.render_tile(tile(tb_doc.id, 99, 1.0, 0, 0, 100, 100)),
        Err(CoreError::PageOutOfRange { page: 99, .. })
    ));
    assert!(matches!(
        w.text_blocks(tb_doc.id, 99),
        Err(CoreError::PageOutOfRange { page: 99, .. })
    ));
    assert!(matches!(
        w.prepare_markdown(tb_doc.id, tb_doc.revision + 5, vec![0]),
        Err(CoreError::Stale)
    ));
    let blk = w.text_blocks(tb_doc.id, 0).unwrap().remove(0);
    assert!(matches!(
        w.edit_text_block(
            tb_doc.id,
            0,
            blk.id,
            tb_doc.revision + 5,
            e2e_common::para_doc("Stale"),
        ),
        Err(CoreError::Stale)
    ));
    w.close(tb_doc.id).unwrap();

    #[cfg(unix)]
    {
        let (fail_h, model) =
            e2e_common::synthetic_failing_inpaint_helper(dir.path(), "s8_fail.sh", 1, 512);
        let (scan_doc, lines) = e2e_common::tinted_multiline_scan(&w, [238, 226, 180], true);
        let edit_src = w
            .scan_edit_pages(scan_doc.id, scan_doc.revision)
            .unwrap()
            .source;
        let target = w
            .prepare_scan_lines(
                scan_doc.id,
                edit_src,
                0,
                vec![lines[0].clone()],
                Arc::new(AtomicBool::new(false)),
            )
            .unwrap()
            .remove(0);
        assert!(matches!(
            w.reconstruct_scan_line(
                scan_doc.id,
                target,
                fail_h,
                model,
                Arc::new(AtomicBool::new(false)),
            ),
            Err(CoreError::InvalidRequest(_))
        ));
        w.close(scan_doc.id).unwrap();
    }

    // 5. Final end-to-end healthy workflow on three_pages.pdf.
    let (_three_dir, three_path) = e2e_common::copy_to_temp("three_pages.pdf", "s8_ok.pdf");
    let healthy = w.open(three_path, None).unwrap();
    let tile_png = w
        .render_tile(tile(healthy.id, 0, 1.0, 0, 0, 256, 256))
        .unwrap();
    assert_eq!(e2e_common::png_dims(&tile_png), (256, 256));
    let thumb_png = w.render_thumbnail(healthy.id, 0, 128).unwrap();
    assert_eq!(e2e_common::png_dims(&thumb_png), (99, 128));

    let inserted = w
        .insert_text_block(
            healthy.id,
            0,
            healthy.revision,
            e2e_common::rect(72.0, 620.0, 240.0, 28.0),
            e2e_common::para_doc("Recovered Healthy S8"),
        )
        .unwrap()
        .info;
    let noted = w
        .add_note(
            inserted.id,
            0,
            inserted.revision,
            NoteSpec {
                point: (200.0, 200.0),
                contents: "Healthy Note S8".into(),
                color: [255, 220, 80],
            },
        )
        .unwrap()
        .info;
    let out = dir.path().join("s8_recovered.pdf");
    w.save_as(noted.id, out.clone()).unwrap();
    w.close(noted.id).unwrap();

    let reopened = w.open(out, None).unwrap();
    assert_eq!(
        w.search(reopened.id, "Recovered Healthy S8".into())
            .unwrap()
            .len(),
        1
    );
    assert!(w
        .list_annotations(reopened.id, 0, reopened.revision)
        .unwrap()
        .iter()
        .any(|a| a.contents == "Healthy Note S8"));
    w.close(reopened.id).unwrap();
}
