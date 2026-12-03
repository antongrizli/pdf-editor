mod common;

use std::io::Cursor;
use std::sync::{atomic::AtomicBool, Arc};

use image::{ImageFormat, Rgb, RgbImage};
use ocr::{OcrLine, OcrQuad};
use pdf_core::{CoreError, DocInfo, DocWorker, NoteSpec, OcrPageResult, RectPt};
use serde_json::json;

const PAPER: [u8; 3] = [229, 215, 184];

fn scan(worker: &DocWorker) -> DocInfo {
    let doc = worker.new_document(240.0, 300.0, 1).unwrap();
    let mut image = RgbImage::from_pixel(480, 600, Rgb(PAPER));
    for row in [171, 351] {
        for y in row..row + 10 {
            for x in 70..190 {
                image.put_pixel(x, y, Rgb([30; 3]));
            }
        }
    }
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, ImageFormat::Png).unwrap();
    worker
        .place_image(
            doc.id,
            0,
            doc.revision,
            RectPt {
                x: 0.,
                y: 0.,
                w: 240.,
                h: 300.,
            },
            bytes.into_inner(),
        )
        .unwrap()
        .info
}

fn line(y: f32) -> OcrLine {
    OcrLine {
        text: "Рахунок 0417".into(),
        confidence: 1.,
        quad: OcrQuad {
            top_left: [0.13, y],
            top_right: [0.43, y],
            bottom_left: [0.13, y + 0.05],
            bottom_right: [0.43, y + 0.05],
        },
        words: Vec::new(),
    }
}

fn replacement(text: &str) -> serde_json::Value {
    json!({ "type": "doc", "content": [{ "type": "paragraph", "content": [
        { "type": "text", "text": text, "marks": [{ "type": "textStyle", "attrs": { "fontFamily": "Noto Sans", "fontSize": "12pt" }}] }
    ] }] })
}

#[test]
fn raw_scan_uses_sampled_paper_and_one_undo_step() {
    let worker = common::worker();
    let doc = scan(&worker);
    let before = common::render_page(&worker, doc.id, 0, 2.0);
    let source = worker.scan_edit_pages(doc.id, doc.revision).unwrap();
    assert!(source.pages[0].eligible);
    let lines = worker
        .prepare_scan_lines(
            doc.id,
            source.source,
            0,
            vec![line(0.27), line(0.57)],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    let target = &lines[0];
    assert_eq!(target.info().paper, Some(PAPER));
    let crop = worker.scan_line_crop(doc.id, target.clone()).unwrap();
    assert!(crop.width() > crop.height());
    assert!(crop.pixels().any(|pixel| pixel.0 == [30; 3]));
    assert_eq!(worker.info(doc.id).unwrap().revision, doc.revision);
    let placement = RectPt {
        y: 103.0,
        ..target.info().frame
    };
    let edited = worker
        .commit_scan_line(
            doc.id,
            target.clone(),
            replacement("Invoice 0901"),
            Some(placement),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap()
        .info;
    assert_eq!(edited.revision, doc.revision + 1);
    assert_eq!(
        worker.search(doc.id, "Invoice 0901".into()).unwrap().len(),
        1
    );
    let after = common::render_page(&worker, doc.id, 0, 2.0);
    assert_eq!(common::pixel_at(&after, 2.0, 94.0, 87.0), PAPER);
    common::assert_same_outside(&before, &after, 2.0, &[target.info().rect, placement], 2.0);
    worker.undo(doc.id).unwrap();
    assert_eq!(common::render_page(&worker, doc.id, 0, 2.0), before);
    worker.redo(doc.id).unwrap();
    assert_eq!(common::render_page(&worker, doc.id, 0, 2.0), after);
}

#[test]
fn a_short_scan_line_accepts_a_smaller_font() {
    let worker = common::worker();
    let doc = scan(&worker);
    let mut short = line(0.28);
    short.quad.bottom_left[1] = 0.305;
    short.quad.bottom_right[1] = 0.305;
    let source = worker.scan_edit_pages(doc.id, doc.revision).unwrap();
    let target = worker
        .prepare_scan_lines(
            doc.id,
            source.source,
            0,
            vec![short],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap()
        .remove(0);
    let frame = target.info().frame;
    assert!(frame.h < 10.8, "{frame:?}");
    let sized = |size: &str| {
        let mut content = replacement("0901");
        content["content"][0]["content"][0]["marks"][0]["attrs"]["fontSize"] = json!(size);
        content
    };
    let preview = |size: &str| {
        worker
            .preview_scan_line(doc.id, target.clone(), sized(size), None)
            .unwrap()
    };
    assert!(preview("12pt").overflows_frame);
    assert!(!preview("6pt").overflows_frame);
    worker
        .commit_scan_line(
            doc.id,
            target.clone(),
            sized("6pt"),
            None,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert_eq!(worker.search(doc.id, "0901".into()).unwrap().len(), 1);
}

#[test]
fn searchable_replacement_removes_only_the_chosen_occurrence() {
    let worker = common::worker();
    let doc = scan(&worker);
    let lines = vec![line(0.27), line(0.57)];
    let token = worker.ocr_pages(doc.id, doc.revision).unwrap().source;
    let searchable = worker
        .commit_searchable(
            doc.id,
            token,
            vec![OcrPageResult {
                page: 0,
                lines: lines.clone(),
            }],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert_eq!(
        worker.search(doc.id, "Рахунок 0417".into()).unwrap().len(),
        2
    );
    let source = worker.scan_edit_pages(doc.id, searchable.revision).unwrap();
    let targets = worker
        .prepare_scan_lines(
            doc.id,
            source.source,
            0,
            lines,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert!(
        targets[0].info().reason.is_none(),
        "{:?}",
        targets[0].info().reason
    );
    worker
        .commit_scan_line(
            doc.id,
            targets[0].clone(),
            replacement("Рахунок 0901"),
            None,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    let old = worker.search(doc.id, "Рахунок 0417".into()).unwrap();
    assert_eq!(old.len(), 1);
    assert!(old[0].rects[0].y > 150.0);
    assert_eq!(
        worker.search(doc.id, "Рахунок 0901".into()).unwrap().len(),
        1
    );
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("scan-edited.pdf");
    worker.save_as(doc.id, path.clone()).unwrap();
    let reopened = worker.open(path, None).unwrap();
    assert_eq!(
        worker
            .search(reopened.id, "Рахунок 0901".into())
            .unwrap()
            .len(),
        1
    );
    let token = worker
        .scan_edit_pages(reopened.id, reopened.revision)
        .unwrap()
        .source;
    let remaining = worker
        .prepare_scan_lines(
            reopened.id,
            token,
            0,
            vec![line(0.57)],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert!(
        remaining[0].info().reason.is_none(),
        "{:?}",
        remaining[0].info().reason
    );
    worker
        .commit_scan_line(
            reopened.id,
            remaining[0].clone(),
            replacement("Рахунок 0902"),
            None,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert!(worker
        .search(reopened.id, "Рахунок 0417".into())
        .unwrap()
        .is_empty());
}

#[test]
fn close_but_disjoint_scan_lines_can_be_edited() {
    let worker = common::worker();
    let doc = scan(&worker);
    let source = worker.scan_edit_pages(doc.id, doc.revision).unwrap().source;
    let targets = worker
        .prepare_scan_lines(
            doc.id,
            source,
            0,
            vec![line(0.27), line(0.324)],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert!(targets.iter().all(|target| target.info().reason.is_none()));
    let first = &targets[0];
    assert!(first.info().rect.y + first.info().rect.h <= 0.324 * doc.pages[0].height_pt);
    worker
        .commit_scan_line(
            doc.id,
            first.clone(),
            replacement("Edit"),
            None,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert_eq!(worker.search(doc.id, "Edit".into()).unwrap().len(), 1);
    worker.close(doc.id).unwrap();
}

#[test]
fn overlapping_ocr_boxes_with_a_clear_pixel_gap_can_be_edited() {
    let worker = common::worker();
    let doc = scan(&worker);
    let source = worker.scan_edit_pages(doc.id, doc.revision).unwrap().source;
    let targets = worker
        .prepare_scan_lines(
            doc.id,
            source,
            0,
            vec![line(0.27), line(0.317)],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert!(targets.iter().all(|target| target.info().reason.is_none()));
    let first = &targets[0];
    assert!(first.info().rect.y + first.info().rect.h <= targets[1].info().rect.y);
    worker.close(doc.id).unwrap();
}

#[test]
fn a_stale_save_and_overlapping_lines_refuse_the_edit() {
    let worker = common::worker();
    let doc = scan(&worker);
    let source = worker.scan_edit_pages(doc.id, doc.revision).unwrap();
    assert!(matches!(
        worker.prepare_scan_lines(
            doc.id,
            source.source,
            0,
            vec![line(0.27)],
            Arc::new(AtomicBool::new(true)),
        ),
        Err(CoreError::Cancelled)
    ));
    let overlapping = worker
        .prepare_scan_lines(
            doc.id,
            source.source,
            0,
            vec![line(0.27), line(0.30)],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert!(overlapping
        .iter()
        .all(|target| target.info().paper.is_none()));
    let targets = worker
        .prepare_scan_lines(
            doc.id,
            source.source,
            0,
            vec![line(0.27)],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    let tmp = tempfile::tempdir().unwrap();
    worker.save_as(doc.id, tmp.path().join("scan.pdf")).unwrap();
    assert!(matches!(
        worker.commit_scan_line(
            doc.id,
            targets[0].clone(),
            replacement("New"),
            None,
            Arc::new(AtomicBool::new(false))
        ),
        Err(CoreError::Stale)
    ));
    assert_eq!(worker.info(doc.id).unwrap().revision, doc.revision);
}

#[test]
fn a_note_protects_the_line_under_it() {
    let worker = common::worker();
    let doc = scan(&worker);
    worker
        .add_note(
            doc.id,
            0,
            doc.revision,
            NoteSpec {
                point: (60.0, 85.0),
                contents: "Leave this intact".into(),
                color: [255, 235, 0],
            },
        )
        .unwrap();
    let doc = worker.info(doc.id).unwrap();
    let source = worker.scan_edit_pages(doc.id, doc.revision).unwrap();
    let lines = worker
        .prepare_scan_lines(
            doc.id,
            source.source,
            0,
            vec![line(0.27), line(0.57)],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert_eq!(
        lines[0].info().reason.as_deref(),
        Some("This line overlaps other page content.")
    );
    assert_eq!(worker.info(doc.id).unwrap().revision, doc.revision);
}

#[test]
fn a_rotated_crop_can_be_corrected_at_the_displayed_edge() {
    let worker = common::worker();
    let doc = scan(&worker);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rotated-crop.pdf");
    worker.save_as(doc.id, path.clone()).unwrap();
    let mut pdf = lopdf::Document::load(&path).unwrap();
    let page = *pdf.get_pages().values().next().unwrap();
    let dict = pdf.get_dictionary_mut(page).unwrap();
    dict.set("Rotate", 90);
    dict.set(
        "CropBox",
        vec![10.into(), 20.into(), 230.into(), 280.into()],
    );
    pdf.save(&path).unwrap();
    let doc = worker.open(path, None).unwrap();
    let before = common::render_page(&worker, doc.id, 0, 2.0);
    let source = worker.scan_edit_pages(doc.id, doc.revision).unwrap().source;
    let targets = worker
        .prepare_scan_lines(
            doc.id,
            source,
            0,
            vec![line(0.002)],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    let target = &targets[0];
    assert_eq!(target.info().rect.y, 0.0);
    assert_eq!(target.info().paper, Some(PAPER));
    worker
        .commit_scan_line(
            doc.id,
            target.clone(),
            replacement("Edge"),
            Some(RectPt {
                h: 17.0,
                ..target.info().frame
            }),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    let hits = worker.search(doc.id, "Edge".into()).unwrap();
    assert_eq!(hits.len(), 1);
    assert!(hits[0].rects[0].y < 17.0);
    let after = common::render_page(&worker, doc.id, 0, 2.0);
    common::assert_same_outside(
        &before,
        &after,
        2.0,
        &[target.info().rect, hits[0].rects[0]],
        2.0,
    );
}

#[test]
fn legacy_searchable_line_can_be_removed_without_a_second_hidden_copy() {
    let worker = common::worker();
    let doc = scan(&worker);
    let lines = vec![line(0.27), line(0.57)];
    let source = worker.ocr_pages(doc.id, doc.revision).unwrap().source;
    worker
        .commit_searchable(
            doc.id,
            source,
            vec![OcrPageResult {
                page: 0,
                lines: lines.clone(),
            }],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("legacy-searchable.pdf");
    worker.save_as(doc.id, path.clone()).unwrap();
    worker.close(doc.id).unwrap();
    let mut pdf = lopdf::Document::load(&path).unwrap();
    let page = *pdf.get_pages().values().next().unwrap();
    let mut content = lopdf::content::Content::decode_strict(&pdf.get_page_content(page)).unwrap();
    let mut line_mark = false;
    content.operations.retain(|op| {
        if op.operator == "BDC"
            && op.operands.first().and_then(|arg| arg.as_name().ok()) == Some(b"PdfEditorOcrLine")
        {
            line_mark = true;
            return false;
        }
        if line_mark && op.operator == "EMC" {
            line_mark = false;
            return false;
        }
        true
    });
    let stream = pdf.add_object(lopdf::Stream::new(
        lopdf::dictionary! {},
        content.encode().unwrap(),
    ));
    pdf.get_dictionary_mut(page)
        .unwrap()
        .set("Contents", stream);
    pdf.save(&path).unwrap();

    let doc = worker.open(path, None).unwrap();
    let before = common::render_page(&worker, doc.id, 0, 1.0);
    let source = worker.scan_edit_pages(doc.id, doc.revision).unwrap().source;
    let targets = worker
        .prepare_scan_lines(doc.id, source, 0, lines, Arc::new(AtomicBool::new(false)))
        .unwrap();
    assert!(
        targets[0].info().reason.is_none(),
        "{:?}",
        targets[0].info().reason
    );
    worker
        .commit_scan_line(
            doc.id,
            targets[0].clone(),
            json!({"type":"doc","content":[]}),
            None,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert_eq!(
        worker.search(doc.id, "Рахунок 0417".into()).unwrap().len(),
        1
    );
    worker.undo(doc.id).unwrap();
    assert_eq!(
        worker.search(doc.id, "Рахунок 0417".into()).unwrap().len(),
        2
    );
    assert_eq!(common::render_page(&worker, doc.id, 0, 1.0), before);
}

#[test]
fn an_existing_patch_does_not_allow_overwriting_external_hidden_text() {
    let worker = common::worker();
    let doc = scan(&worker);
    let lines = vec![line(0.27), line(0.57)];
    let source = worker.ocr_pages(doc.id, doc.revision).unwrap().source;
    worker
        .commit_searchable(
            doc.id,
            source,
            vec![OcrPageResult {
                page: 0,
                lines: vec![lines[0].clone()],
            }],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("external-ocr.pdf");
    worker.save_as(doc.id, path.clone()).unwrap();
    let mut pdf = lopdf::Document::load(&path).unwrap();
    let page = *pdf.get_pages().values().next().unwrap();
    let mut content = lopdf::content::Content::decode_strict(&pdf.get_page_content(page)).unwrap();
    let mark = content
        .operations
        .iter_mut()
        .find(|op| {
            op.operator == "BMC"
                && op.operands.first().and_then(|arg| arg.as_name().ok()) == Some(b"PdfEditorOcr")
        })
        .unwrap();
    mark.operands[0] = lopdf::Object::Name(b"ExternalOcr".to_vec());
    content.operations.extend(
        lopdf::content::Content::decode_strict(b"/PdfEditorScanPatch BMC EMC")
            .unwrap()
            .operations,
    );
    let stream = pdf.add_object(lopdf::Stream::new(
        lopdf::dictionary! {},
        content.encode().unwrap(),
    ));
    pdf.get_dictionary_mut(page)
        .unwrap()
        .set("Contents", stream);
    pdf.save(&path).unwrap();
    let doc = worker.open(path, None).unwrap();
    let source = worker.scan_edit_pages(doc.id, doc.revision).unwrap();
    assert!(source.pages[0].eligible);
    let targets = worker
        .prepare_scan_lines(
            doc.id,
            source.source,
            0,
            lines,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert!(targets[0].info().reason.is_some());
    assert_eq!(targets[1].info().paper, Some(PAPER));
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires English and Cyrillic Apple Vision models on this host"]
fn vision_can_correct_a_line_in_its_saved_searchable_pdf() {
    use ocr::{OcrEngine, VisionEngine};
    let worker = common::worker();
    let doc = worker.new_document(595.0, 842.0, 1).unwrap();
    let source_png = include_bytes!("../../ocr/tests/fixtures/mixed.png").to_vec();
    let doc = worker
        .place_image(
            doc.id,
            0,
            doc.revision,
            RectPt {
                x: 0.,
                y: 0.,
                w: 595.,
                h: 842.,
            },
            source_png,
        )
        .unwrap()
        .info;
    let source = worker.ocr_pages(doc.id, doc.revision).unwrap().source;
    let raster = worker.ocr_raster(doc.id, source, 0).unwrap();
    let languages = ["en-US", "ru-RU", "uk-UA"].map(str::to_owned);
    let lines = std::thread::spawn(move || VisionEngine.recognize(&raster.pixels, &languages))
        .join()
        .unwrap()
        .unwrap();
    assert_eq!(lines.len(), 3);
    let doc = worker
        .commit_searchable(
            doc.id,
            source,
            vec![OcrPageResult {
                page: 0,
                lines: lines.clone(),
            }],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    let token = worker.scan_edit_pages(doc.id, doc.revision).unwrap().source;
    let targets = worker
        .prepare_scan_lines(
            doc.id,
            token,
            0,
            lines.clone(),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    let target = targets
        .iter()
        .find(|target| target.info().text.starts_with("Рахунок"))
        .unwrap();
    assert!(target.info().reason.is_none(), "{:?}", target.info().reason);
    worker
        .commit_scan_line(
            doc.id,
            target.clone(),
            replacement("Рахунок 0901"),
            None,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    let doc = worker.info(doc.id).unwrap();
    let token = worker.scan_edit_pages(doc.id, doc.revision).unwrap().source;
    let remaining = worker
        .prepare_scan_lines(doc.id, token, 0, lines, Arc::new(AtomicBool::new(false)))
        .unwrap();
    let english = remaining
        .iter()
        .find(|target| target.info().text.starts_with("Invoice"))
        .unwrap();
    assert!(
        english.info().reason.is_none(),
        "{:?}",
        english.info().reason
    );
    worker
        .commit_scan_line(
            doc.id,
            english.clone(),
            replacement("Invoice number 0901"),
            None,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vision-corrected.pdf");
    worker.save_as(doc.id, path.clone()).unwrap();
    if let Ok(check) = std::process::Command::new("qpdf")
        .arg("--check")
        .arg(&path)
        .output()
    {
        assert!(
            check.status.success(),
            "{}",
            String::from_utf8_lossy(&check.stderr)
        );
    }
    if let Ok(extracted) = std::process::Command::new("gs")
        .args([
            "-q",
            "-dBATCH",
            "-dNOPAUSE",
            "-sDEVICE=txtwrite",
            "-sOutputFile=-",
        ])
        .arg(&path)
        .output()
    {
        assert!(extracted.status.success());
        let text = String::from_utf8_lossy(&extracted.stdout);
        assert!(
            text.contains("Рахунок 0901") && text.contains("Invoice number 0901"),
            "{text}"
        );
        assert!(!text.contains("Рахунок за послуги"), "{text}");
    }
    let reopened = worker.open(path, None).unwrap();
    assert_eq!(worker.search(reopened.id, "0901".into()).unwrap().len(), 2);
    assert!(worker
        .search(reopened.id, "за послуги".into())
        .unwrap()
        .is_empty());
    assert_eq!(
        worker
            .search(reopened.id, "Счёт за услуги".into())
            .unwrap()
            .len(),
        1
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires the local Core ML bundle from scripts/fetch-inpainting.sh"]
fn core_ml_reconstructs_a_patterned_scan_and_commits_the_preview() {
    let worker = common::worker();
    let doc = worker.new_document(240.0, 300.0, 1).unwrap();
    let image = RgbImage::from_fn(480, 600, |x, y| {
        if (90..170).contains(&x) && (169..186).contains(&y) {
            Rgb([30; 3])
        } else if (x / 7) % 2 == 0 {
            Rgb([238, 226, 180])
        } else {
            Rgb([170, 213, 230])
        }
    });
    let mut png = Cursor::new(Vec::new());
    image.write_to(&mut png, ImageFormat::Png).unwrap();
    let doc = worker
        .place_image(
            doc.id,
            0,
            doc.revision,
            RectPt {
                x: 0.0,
                y: 0.0,
                w: 240.0,
                h: 300.0,
            },
            png.into_inner(),
        )
        .unwrap()
        .info;
    let before = common::render_page(&worker, doc.id, 0, 2.0);
    let source = worker.scan_edit_pages(doc.id, doc.revision).unwrap().source;
    let token = Arc::new(AtomicBool::new(false));
    let target = worker
        .prepare_scan_lines(doc.id, source, 0, vec![line(0.27)], token.clone())
        .unwrap()
        .remove(0);
    assert!(target.info().reconstruct_background);
    let assets = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/inpainting");
    let png = worker
        .reconstruct_scan_line(
            doc.id,
            target.clone(),
            assets.join("inpaint"),
            assets.join("LaMa.mlmodelc"),
            token.clone(),
        )
        .unwrap();
    assert!(image::load_from_memory(&png).is_ok());
    assert_eq!(worker.info(doc.id).unwrap().revision, doc.revision);
    let rect = target.info().rect;
    let edited = worker
        .commit_scan_line(
            doc.id,
            target,
            json!({"type":"doc","content":[{"type":"paragraph"}]}),
            None,
            token,
        )
        .unwrap();
    assert_eq!(edited.info.revision, doc.revision + 1);
    let after = common::render_page(&worker, doc.id, 0, 2.0);
    assert_ne!(common::pixel_at(&after, 2.0, 60.0, 88.0), [30; 3]);
    common::assert_same_outside(&before, &after, 2.0, &[rect], 2.0);
    worker.undo(doc.id).unwrap();
    assert_eq!(common::render_page(&worker, doc.id, 0, 2.0), before);
    worker.close(doc.id).unwrap();
}
