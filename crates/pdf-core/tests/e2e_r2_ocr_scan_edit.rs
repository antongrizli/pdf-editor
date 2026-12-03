mod e2e_support;

use std::sync::{
    atomic::{AtomicBool, Ordering},
    mpsc, Arc,
};

use image::{Rgb, RgbImage};
use lopdf::Document;
use ocr::{OcrLine, OcrQuad};
use pdf_core::{CoreError, DocInfo, DocWorker, NoteSpec, OcrPageResult, RectPt, TileRequest};
use tempfile::TempDir;

const PAPER: [u8; 3] = [229, 215, 184];

fn custom_scan_doc(
    w: &DocWorker,
    width_pt: f32,
    height_pt: f32,
    px_w: u32,
    px_h: u32,
    pages: u32,
    paper: [u8; 3],
) -> DocInfo {
    let mut info = w
        .new_document(width_pt, height_pt, pages)
        .expect("new scan");
    let rect = e2e_support::rect(0.0, 0.0, width_pt, height_pt);
    for page in 0..pages {
        let bar = ((px_h / 6).saturating_add(page * (px_h / 16).max(4))).min(px_h - 5);
        let png = e2e_support::make_scan_png(px_w, px_h, paper, false, &[bar]);
        info = w
            .place_image(info.id, page, info.revision, rect, png)
            .expect("place scan page")
            .info;
    }
    info
}

fn rotated_cropped_scan(w: &DocWorker, dir: &std::path::Path, name: &str) -> DocInfo {
    let (doc, _) = e2e_support::tinted_multiline_scan(w, PAPER, false);
    let path = dir.join(name);
    w.save_as(doc.id, path.clone()).expect("save before rotate");
    w.close(doc.id).expect("close temp");
    let mut pdf = Document::load(&path).expect("load lopdf");
    let page = *pdf.get_pages().values().next().expect("page 1");
    let dict = pdf.get_dictionary_mut(page).expect("page dict");
    dict.set("Rotate", 90);
    dict.set(
        "CropBox",
        vec![10.into(), 20.into(), 230.into(), 280.into()],
    );
    pdf.save(&path).expect("save rotated crop");
    w.open(path, None).expect("open rotated crop")
}

fn assert_aspect_close(w: u32, h: u32, expected_w: f32, expected_h: f32) {
    let actual = w as f32 / h as f32;
    let expected = expected_w / expected_h;
    assert!(
        (actual - expected).abs() <= expected * 0.02 + 0.01,
        "aspect mismatch: {w}x{h} ({actual:.4}) vs {expected_w}x{expected_h} ({expected:.4})"
    );
}

fn assert_matrix_close(actual: [f32; 6], expected: [f32; 6]) {
    for (i, (a, e)) in actual.iter().zip(expected).enumerate() {
        assert!(
            (a - e).abs() <= 0.01,
            "matrix[{i}] mismatch: {a} vs {e} (full={actual:?} expected={expected:?})"
        );
    }
}

fn replacement_for(target: &pdf_core::ScanLineTarget, text: &str) -> serde_json::Value {
    let size = (target.info().size_pt * 0.85).clamp(6.0, 11.0);
    e2e_support::para_doc_styled(text, "Noto Sans", size)
}

// ---------------------------------------------------------------------------
// F10 — Parallel multi-page OCR & retry_scan_line (5 Tier 1 + 5 Tier 2)
// ---------------------------------------------------------------------------

#[test]
fn f10_t1_multipage_scan_1_5_10_pages_ocr_raster_all_pages() {
    let w = e2e_support::worker();
    for pages in [1u32, 5, 10] {
        let doc = e2e_support::scan_doc_with_dims(&w, 612.0, 792.0, 2550, 3300, pages);
        let list = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages");
        assert_eq!(list.pages.len(), pages as usize);
        assert!(list.pages.iter().all(|p| p.eligible));
        for page in 0..pages {
            let raster = w.ocr_raster(doc.id, list.source, page).expect("ocr_raster");
            let (rw, rh) = raster.pixels.dimensions();
            assert_eq!((rw, rh), (2550, 3300));
            assert_matrix_close(raster.matrix, [612.0, 0.0, 0.0, 792.0, 0.0, 0.0]);
            assert!(raster.pixels.pixels().any(|p| p.0[0] < 80));
        }
        let _ = w.close(doc.id);
    }
}

#[test]
fn f10_t1_scan_line_crop_returns_cropped_ink_for_multiple_lines() {
    let w = e2e_support::worker();
    let (doc, lines) = e2e_support::tinted_multiline_scan(&w, PAPER, false);
    let source = w
        .scan_edit_pages(doc.id, doc.revision)
        .expect("scan_edit_pages");
    let targets = w
        .prepare_scan_lines(
            doc.id,
            source.source,
            0,
            lines,
            Arc::new(AtomicBool::new(false)),
        )
        .expect("prepare_scan_lines");
    assert_eq!(targets.len(), 2);
    for target in &targets {
        let crop = w
            .scan_line_crop(doc.id, target.clone())
            .expect("scan_line_crop");
        assert!(
            crop.width() > crop.height(),
            "expected wide line crop: {:?}",
            crop.dimensions()
        );
        assert!(
            crop.pixels().any(|p| p.0 == [30, 30, 30]),
            "expected dark ink in crop"
        );
        assert!(
            crop.pixels().any(|p| p.0 == PAPER),
            "expected paper background in crop"
        );
    }
    let _ = w.close(doc.id);
}

#[test]
fn f10_t1_parallel_scan_line_crops_and_multithread_ocr_raster() {
    let w = e2e_support::worker();
    let doc = custom_scan_doc(&w, 240.0, 300.0, 480, 600, 5, PAPER);
    let ocr_list = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages");
    let edit_list = w
        .scan_edit_pages(doc.id, doc.revision)
        .expect("scan_edit_pages");
    let mut page_targets = Vec::new();
    for page in 0..3u32 {
        let lines = vec![e2e_support::ocr_line("Line", 0.15, 0.25)];
        let targets = w
            .prepare_scan_lines(
                doc.id,
                edit_list.source,
                page,
                lines,
                Arc::new(AtomicBool::new(false)),
            )
            .expect("prepare");
        page_targets.push(targets.into_iter().next().expect("target"));
    }

    std::thread::scope(|s| {
        let mut handles = Vec::new();
        for page in 0..5u32 {
            let wc = w.clone();
            let src = ocr_list.source;
            let id = doc.id;
            handles.push(s.spawn(move || {
                let r = wc.ocr_raster(id, src, page).expect("mt ocr_raster");
                let (rw, rh) = r.pixels.dimensions();
                assert!(rw > 0 && rh > 0);
                assert_aspect_close(rw, rh, 240.0, 300.0);
                assert_matrix_close(r.matrix, [240.0, 0.0, 0.0, 300.0, 0.0, 0.0]);
            }));
        }
        for target in page_targets {
            let wc = w.clone();
            let id = doc.id;
            handles.push(s.spawn(move || {
                let crop = wc.scan_line_crop(id, target).expect("mt crop");
                assert!(crop.width() > 0 && crop.height() > 0);
            }));
        }
        for h in handles {
            h.join().expect("thread join");
        }
    });
    let _ = w.close(doc.id);
}

#[test]
fn f10_t1_retry_dual_crop_contrast_simulation_preserves_target_validity() {
    let w = e2e_support::worker();
    let (doc, lines) = e2e_support::tinted_multiline_scan(&w, PAPER, false);
    let source = w
        .scan_edit_pages(doc.id, doc.revision)
        .expect("scan_edit_pages")
        .source;
    let targets = w
        .prepare_scan_lines(doc.id, source, 0, lines, Arc::new(AtomicBool::new(false)))
        .expect("prepare");
    let target = &targets[0];

    let raw_crop = w.scan_line_crop(doc.id, target.clone()).expect("raw crop");
    let contrast_crop = RgbImage::from_fn(raw_crop.width(), raw_crop.height(), |x, y| {
        let [r, g, b] = raw_crop.get_pixel(x, y).0;
        let luma = (3 * u32::from(r) + 6 * u32::from(g) + u32::from(b)) / 10;
        if luma < 140 {
            Rgb([255, 255, 255])
        } else {
            Rgb([0, 0, 0])
        }
    });
    assert_eq!(raw_crop.dimensions(), contrast_crop.dimensions());
    assert!(contrast_crop.pixels().any(|p| p.0 == [255, 255, 255]));
    assert!(contrast_crop.pixels().any(|p| p.0 == [0, 0, 0]));

    let outcome = w
        .commit_scan_line(
            doc.id,
            target.clone(),
            replacement_for(target, "Retried 0901"),
            None,
            Arc::new(AtomicBool::new(false)),
        )
        .expect("commit after retry");
    assert_eq!(outcome.info.revision, doc.revision + 1);
    assert_eq!(
        w.search(doc.id, "Retried 0901".into())
            .expect("search")
            .len(),
        1
    );
    let _ = w.close(doc.id);
}

#[test]
fn f10_t1_stale_source_version_rejected_across_ocr_raster_and_prepare() {
    let w = e2e_support::worker();
    let dir = TempDir::new().expect("tempdir");
    let (doc, lines) = e2e_support::tinted_multiline_scan(&w, PAPER, false);
    let ocr_src = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages").source;
    let edit_src = w
        .scan_edit_pages(doc.id, doc.revision)
        .expect("scan_edit_pages")
        .source;
    let targets = w
        .prepare_scan_lines(
            doc.id,
            edit_src,
            0,
            lines.clone(),
            Arc::new(AtomicBool::new(false)),
        )
        .expect("prepare");

    w.save_as(doc.id, dir.path().join("saved.pdf"))
        .expect("save_as");

    assert!(matches!(
        w.ocr_raster(doc.id, ocr_src, 0),
        Err(CoreError::Stale)
    ));
    assert!(matches!(
        w.prepare_scan_lines(doc.id, edit_src, 0, lines, Arc::new(AtomicBool::new(false)),),
        Err(CoreError::Stale)
    ));
    assert!(matches!(
        w.scan_line_crop(doc.id, targets[0].clone()),
        Err(CoreError::Stale)
    ));
    assert!(matches!(
        w.commit_searchable(
            doc.id,
            ocr_src,
            vec![OcrPageResult {
                page: 0,
                lines: vec![e2e_support::ocr_line("Stale", 0.27, 0.32)],
            }],
            Arc::new(AtomicBool::new(false)),
        ),
        Err(CoreError::Stale)
    ));
    let _ = w.close(doc.id);
}

#[test]
fn f10_t2_multipage_10_page_parallel_mock_ocr_and_commit_searchable() {
    let w = e2e_support::worker();
    let pages = 10u32;
    let doc = custom_scan_doc(&w, 612.0, 792.0, 1275, 1650, pages, [242, 238, 228]);
    let before_p0 = e2e_support::render_full_page(&w, doc.id, 0, 1.0);
    let before_p9 = e2e_support::render_full_page(&w, doc.id, 9, 1.0);
    let list = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages");

    let results = std::thread::scope(|s| {
        let (job_tx, job_rx) = mpsc::channel::<(u32, pdf_core::OcrRaster)>();
        let job_rx = Arc::new(std::sync::Mutex::new(job_rx));
        let (res_tx, res_rx) = mpsc::channel::<OcrPageResult>();

        let mut workers = Vec::new();
        for _ in 0..4 {
            let rx = Arc::clone(&job_rx);
            let tx = res_tx.clone();
            workers.push(s.spawn(move || loop {
                let item = rx.lock().expect("lock").recv();
                let Ok((page, raster)) = item else { break };
                assert!(raster.pixels.width() > 0 && raster.pixels.height() > 0);
                let line = e2e_support::ocr_line_with_words(
                    &format!("BatchPage {page:02} Marker 0417"),
                    0.22,
                    0.27,
                );
                tx.send(OcrPageResult {
                    page,
                    lines: vec![line],
                })
                .expect("send result");
            }));
        }
        drop(res_tx);

        for page in 0..pages {
            let raster = w
                .ocr_raster(doc.id, list.source, page)
                .expect("pipeline raster");
            job_tx.send((page, raster)).expect("send job");
        }
        drop(job_tx);

        for handle in workers {
            handle.join().expect("worker join");
        }
        let mut collected: Vec<OcrPageResult> = res_rx.into_iter().collect();
        collected.sort_by_key(|r| r.page);
        collected
    });

    assert_eq!(results.len(), 10);
    let after = w
        .commit_searchable(
            doc.id,
            list.source,
            results,
            Arc::new(AtomicBool::new(false)),
        )
        .expect("commit_searchable 10p");
    assert_eq!(after.revision, doc.revision + 1);
    assert_eq!(e2e_support::render_full_page(&w, doc.id, 0, 1.0), before_p0);
    assert_eq!(e2e_support::render_full_page(&w, doc.id, 9, 1.0), before_p9);

    for page in 0..pages {
        let hits = w
            .search(doc.id, format!("BatchPage {page:02}"))
            .expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].page, page);
    }
    let _ = w.close(doc.id);
}

#[test]
fn f10_t2_scan_edit_raster_and_prepare_across_multipage_doc() {
    let w = e2e_support::worker();
    let mut doc = w.new_document(240.0, 300.0, 5).expect("new 5p");
    let png = e2e_support::make_scan_png(480, 600, PAPER, false, &[171, 351]);
    let full = e2e_support::rect(0.0, 0.0, 240.0, 300.0);
    for page in [0u32, 2, 4] {
        doc = w
            .place_image(doc.id, page, doc.revision, full, png.clone())
            .expect("place scan")
            .info;
    }
    for page in [1u32, 3] {
        doc = w
            .insert_text_block(
                doc.id,
                page,
                doc.revision,
                e2e_support::rect(24.0, 48.0, 180.0, 40.0),
                e2e_support::para_doc(&format!("Native page {page}")),
            )
            .expect("insert native")
            .info;
    }

    let list = w
        .scan_edit_pages(doc.id, doc.revision)
        .expect("scan_edit_pages");
    assert_eq!(
        list.pages.iter().map(|p| p.eligible).collect::<Vec<_>>(),
        [true, false, true, false, true]
    );
    for scan_p in [0u32, 2, 4] {
        let (src, raster) = w
            .scan_edit_raster(doc.id, doc.revision, scan_p)
            .expect("scan_edit_raster");
        assert!(raster.pixels.width() > 0);
        let targets = w
            .prepare_scan_lines(
                doc.id,
                src,
                scan_p,
                vec![e2e_support::ocr_line("Рахунок 0417", 0.27, 0.32)],
                Arc::new(AtomicBool::new(false)),
            )
            .expect("prepare scan");
        assert_eq!(targets[0].info().paper, Some(PAPER));
    }
    for native_p in [1u32, 3] {
        assert!(matches!(
            w.scan_edit_raster(doc.id, doc.revision, native_p),
            Err(CoreError::InvalidRequest(_))
        ));
        assert!(matches!(
            w.prepare_scan_lines(
                doc.id,
                list.source,
                native_p,
                vec![e2e_support::ocr_line("Native", 0.27, 0.32)],
                Arc::new(AtomicBool::new(false)),
            ),
            Err(CoreError::InvalidRequest(_))
        ));
    }
    let _ = w.close(doc.id);
}

#[cfg(unix)]
#[test]
fn f10_t2_reconstruct_scan_line_concurrent_with_scan_line_crop() {
    let w = e2e_support::worker();
    let dir = TempDir::new().expect("tempdir");
    let (helper, model) = e2e_support::synthetic_inpaint_helper(dir.path(), 200);
    let (doc, lines) = e2e_support::tinted_multiline_scan(&w, [238, 226, 180], true);
    let source = w
        .scan_edit_pages(doc.id, doc.revision)
        .expect("scan_edit_pages")
        .source;
    let targets = w
        .prepare_scan_lines(doc.id, source, 0, lines, Arc::new(AtomicBool::new(false)))
        .expect("prepare");
    assert!(targets[0].info().reconstruct_background);
    let t0 = targets[0].clone();
    let t1 = targets[1].clone();

    std::thread::scope(|s| {
        let wc = w.clone();
        let id = doc.id;
        let recon = s.spawn(move || {
            let png = wc
                .reconstruct_scan_line(id, t0, helper, model, Arc::new(AtomicBool::new(false)))
                .expect("reconstruct");
            assert!(e2e_support::is_png_bytes(&png));
        });

        let crop = w.scan_line_crop(doc.id, t1).expect("concurrent crop");
        assert!(crop.pixels().any(|p| p.0 == [30, 30, 30]));
        let tile = w
            .render_tile(TileRequest {
                doc: doc.id,
                page: 0,
                scale: 1.0,
                x: 0,
                y: 0,
                w: 240,
                h: 300,
            })
            .expect("concurrent tile");
        assert_eq!(e2e_support::png_dims(&tile), (240, 300));
        recon.join().expect("recon join");
    });
    let _ = w.close(doc.id);
}

#[cfg(unix)]
#[test]
fn f10_t2_reconstruct_scan_line_cancelled_returns_cancelled() {
    let w = e2e_support::worker();
    let dir = TempDir::new().expect("tempdir");
    let (helper, model) = e2e_support::synthetic_inpaint_helper(dir.path(), 150);
    let (doc, lines) = e2e_support::tinted_multiline_scan(&w, [238, 226, 180], true);
    let source = w
        .scan_edit_pages(doc.id, doc.revision)
        .expect("scan_edit_pages")
        .source;
    let target = w
        .prepare_scan_lines(
            doc.id,
            source,
            0,
            vec![lines[0].clone()],
            Arc::new(AtomicBool::new(false)),
        )
        .expect("prepare")
        .remove(0);

    // Pre-set cancellation
    assert!(matches!(
        w.reconstruct_scan_line(
            doc.id,
            target.clone(),
            helper.clone(),
            model.clone(),
            Arc::new(AtomicBool::new(true)),
        ),
        Err(CoreError::Cancelled)
    ));

    // Mid-flight cancellation
    let cancel = Arc::new(AtomicBool::new(false));
    let res = std::thread::scope(|s| {
        let cancel_flip = Arc::clone(&cancel);
        s.spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(30));
            cancel_flip.store(true, Ordering::SeqCst);
        });
        w.reconstruct_scan_line(doc.id, target, helper, model, cancel)
    });
    assert!(matches!(res, Err(CoreError::Cancelled)));
    assert_eq!(w.info(doc.id).expect("info").revision, doc.revision);
    let _ = w.close(doc.id);
}

#[test]
fn f10_t2_out_of_range_page_in_ocr_raster_and_prepare_scan_lines() {
    let w = e2e_support::worker();
    let doc = e2e_support::low_dpi_scan_doc(&w, 2);
    let list = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages");
    assert!(matches!(
        w.ocr_raster(doc.id, list.source, 2),
        Err(CoreError::PageOutOfRange { page: 2, count: 2 } | CoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        w.scan_edit_raster(doc.id, doc.revision, 2),
        Err(CoreError::PageOutOfRange { page: 2, count: 2 } | CoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        w.prepare_scan_lines(
            doc.id,
            list.source,
            2,
            vec![e2e_support::ocr_line("Line", 0.2, 0.3)],
            Arc::new(AtomicBool::new(false)),
        ),
        Err(CoreError::PageOutOfRange { page: 2, count: 2 } | CoreError::InvalidRequest(_))
    ));
    // Worker remains healthy
    let valid = w.ocr_raster(doc.id, list.source, 0).expect("page 0 ok");
    assert!(valid.pixels.width() > 0);
    let _ = w.close(doc.id);
}

// ---------------------------------------------------------------------------
// F11 — Native-DPI cap, matrix & multilingual OCR (5 Tier 1 + 5 Tier 2)
// ---------------------------------------------------------------------------

#[test]
fn f11_t1_low_dpi_72_and_150_ocr_raster_bounds_and_matrix() {
    let w = e2e_support::worker();
    for (px_w, px_h) in [(612u32, 792u32), (1275u32, 1650u32)] {
        let doc = e2e_support::scan_doc_with_dims(&w, 612.0, 792.0, px_w, px_h, 1);
        let list = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages");
        let raster = w.ocr_raster(doc.id, list.source, 0).expect("ocr_raster");
        let (rw, rh) = raster.pixels.dimensions();
        assert!((1..=2550).contains(&rw), "unexpected width {rw}");
        assert!((1..=3300).contains(&rh), "unexpected height {rh}");
        assert!(rw * rh <= 10_000_000);
        assert_aspect_close(rw, rh, 612.0, 792.0);
        assert_matrix_close(raster.matrix, [612.0, 0.0, 0.0, 792.0, 0.0, 0.0]);
        if e2e_support::is_strict_mode() {
            // Never below 100 DPI (850 x 1100 here), where recognition would suffer.
            assert!(
                rw <= px_w.max(850) && rh <= px_h.max(1100) && rw < 2550,
                "strict native-DPI cap failed for {px_w}x{px_h}: got {rw}x{rh}"
            );
        }
        let _ = w.close(doc.id);
    }
}

#[test]
fn f11_t1_high_dpi_600_scan_caps_at_300_dpi() {
    let w = e2e_support::worker();
    let doc = e2e_support::scan_doc_with_dims(&w, 612.0, 792.0, 5100, 6600, 1);
    let list = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages");
    let raster = w.ocr_raster(doc.id, list.source, 0).expect("ocr_raster");
    assert_eq!(raster.pixels.dimensions(), (2550, 3300));
    assert_matrix_close(raster.matrix, [612.0, 0.0, 0.0, 792.0, 0.0, 0.0]);
    let _ = w.close(doc.id);
}

#[test]
fn f11_t1_oversized_page_ocr_raster_respects_8192_and_10m_caps() {
    let w = e2e_support::worker();
    let doc = e2e_support::scan_doc_with_dims(&w, 2000.0, 4000.0, 2000, 4000, 1);
    let list = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages");
    let raster = w.ocr_raster(doc.id, list.source, 0).expect("ocr_raster");
    let (rw, rh) = raster.pixels.dimensions();
    assert!(rw > 0 && rh > 0);
    assert!(rw <= 8192 && rh <= 8192, "side cap exceeded: {rw}x{rh}");
    assert!(
        u64::from(rw) * u64::from(rh) <= 10_000_000,
        "10M pixel cap exceeded: {rw}x{rh}"
    );
    assert_aspect_close(rw, rh, 2000.0, 4000.0);
    let _ = w.close(doc.id);
}

#[test]
fn f11_t1_small_page_240x300_low_dpi_raster_preserves_aspect_and_matrix() {
    let w = e2e_support::worker();
    let doc = e2e_support::low_dpi_scan_doc(&w, 1);
    let list = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages");
    let raster = w.ocr_raster(doc.id, list.source, 0).expect("ocr_raster");
    let (rw, rh) = raster.pixels.dimensions();
    assert!((1..=1000).contains(&rw));
    assert!((1..=1250).contains(&rh));
    assert_aspect_close(rw, rh, 240.0, 300.0);
    assert_matrix_close(raster.matrix, [240.0, 0.0, 0.0, 300.0, 0.0, 0.0]);
    if e2e_support::is_strict_mode() {
        // The scan is 43 DPI; the render stops at the 100 DPI floor.
        assert!(rw <= 334 && rh <= 417, "strict cap failed: {rw}x{rh}");
    }
    let _ = w.close(doc.id);
}

#[test]
fn f11_t1_default_300_dpi_a4_scan_dimensions_and_matrix() {
    let w = e2e_support::worker();
    let doc = e2e_support::scan_doc_with_dims(&w, 595.0, 842.0, 2480, 3508, 1);
    let list = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages");
    let raster = w.ocr_raster(doc.id, list.source, 0).expect("ocr_raster");
    let (rw, rh) = raster.pixels.dimensions();
    assert!((2475..=2480).contains(&rw), "unexpected A4 width {rw}");
    assert!((3504..=3509).contains(&rh), "unexpected A4 height {rh}");
    assert_matrix_close(raster.matrix, [595.0, 0.0, 0.0, 842.0, 0.0, 0.0]);
    let _ = w.close(doc.id);
}

#[test]
fn f11_t2_cyrillic_ukrainian_english_cjk_greek_commit_searchable() {
    let w = e2e_support::worker();
    let dir = TempDir::new().expect("tempdir");
    let doc = e2e_support::scan_doc_with_dims(&w, 595.0, 842.0, 1240, 1754, 1);
    let before_1x = e2e_support::render_full_page(&w, doc.id, 0, 1.0);
    let before_2x = e2e_support::render_full_page(&w, doc.id, 0, 2.0);
    let source = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages").source;

    let phrases = [
        ("Invoice 0417", 0.12, 0.17),
        ("Счёт за услуги 0417", 0.22, 0.27),
        ("Рахунок за послуги ЇЄІҐ 0417", 0.32, 0.37),
        ("請求書 漢字 ▶ 0417", 0.42, 0.47),
        ("Τιμολόγιο 0417", 0.52, 0.57),
        ("Straße Café 0417", 0.62, 0.67),
    ];
    let lines = phrases
        .iter()
        .map(|(text, yt, yb)| e2e_support::ocr_line(text, *yt, *yb))
        .collect();
    w.commit_searchable(
        doc.id,
        source,
        vec![OcrPageResult { page: 0, lines }],
        Arc::new(AtomicBool::new(false)),
    )
    .expect("commit_searchable");

    assert_eq!(e2e_support::render_full_page(&w, doc.id, 0, 1.0), before_1x);
    assert_eq!(e2e_support::render_full_page(&w, doc.id, 0, 2.0), before_2x);

    let out = dir.path().join("multilingual_searchable.pdf");
    w.save_as(doc.id, out.clone()).expect("save_as");
    w.close(doc.id).expect("close");

    let reopened = w.open(out, None).expect("reopen");
    for (needle, select_expect) in [
        ("Invoice 0417", "Invoice"),
        ("Счёт за услуги", "Счёт"),
        ("Рахунок за послуги ЇЄІҐ", "ЇЄІҐ"),
        ("漢字", "漢字"),
        ("Τιμολόγιο", "Τιμολόγιο"),
        ("Straße Café", "Straße"),
    ] {
        let hits = w.search(reopened.id, needle.into()).expect("search");
        assert!(!hits.is_empty(), "missing hit for {needle}");
        let rects = &hits[0].rects;
        let x0 = rects.iter().map(|r| r.x).fold(f32::INFINITY, f32::min);
        let x1 = rects.iter().map(|r| r.x + r.w).fold(0.0, f32::max);
        let y_mid = rects[0].y + rects[0].h / 2.0;
        let sel = w
            .select_text(reopened.id, 0, (x0 + 0.5, y_mid), (x1 - 0.5, y_mid))
            .expect("select_text");
        assert!(
            sel.text.contains(select_expect),
            "select_text for {needle} returned {:?}",
            sel.text
        );
    }
    let _ = w.close(reopened.id);
}

#[test]
fn f11_t2_rotated_and_cropped_scan_ocr_raster_matrix_and_select_text() {
    let w = e2e_support::worker();
    let dir = TempDir::new().expect("tempdir");
    let doc = rotated_cropped_scan(&w, dir.path(), "rot_crop.pdf");
    let list = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages");
    let raster = w.ocr_raster(doc.id, list.source, 0).expect("ocr_raster");
    assert_matrix_close(raster.matrix, [0.0, 260.0, -220.0, 0.0, 230.0, 20.0]);

    let line_main = e2e_support::ocr_line("Рахунок 0417", 0.25, 0.30);
    let line_edge = OcrLine {
        text: "Edge text".into(),
        confidence: 1.0,
        quad: OcrQuad {
            top_left: [0.83, 0.25],
            top_right: [0.97, 0.25],
            bottom_left: [0.83, 0.30],
            bottom_right: [0.97, 0.30],
        },
        words: Vec::new(),
    };
    w.commit_searchable(
        doc.id,
        list.source,
        vec![OcrPageResult {
            page: 0,
            lines: vec![line_main, line_edge],
        }],
        Arc::new(AtomicBool::new(false)),
    )
    .expect("commit_searchable");

    let edge_hits = w.search(doc.id, "Edge text".into()).expect("search edge");
    assert_eq!(edge_hits.len(), 1);
    assert!(edge_hits[0].rects[0].x > 210.0);

    let hits = w
        .search(doc.id, "Рахунок 0417".into())
        .expect("search main");
    assert_eq!(hits.len(), 1);
    let r = hits[0].rects[0];
    let picked = w
        .select_text(
            doc.id,
            0,
            (r.x + 1.0, r.y + r.h / 2.0),
            (r.x + r.w - 1.0, r.y + r.h / 2.0),
        )
        .expect("select_text");
    assert_eq!(picked.text, "Рахунок 0417");
    let _ = w.close(doc.id);
}

#[test]
fn f11_t2_all_four_rotations_preserve_ocr_raster_aspect_and_selection() {
    let w = e2e_support::worker();
    let dir = TempDir::new().expect("tempdir");
    let mut doc = custom_scan_doc(&w, 240.0, 300.0, 480, 600, 4, PAPER);
    for p in 1..4u32 {
        doc = w.rotate_pages(doc.id, vec![p], p as i32).expect("rotate");
    }
    let path = dir.path().join("rot4.pdf");
    w.save_as(doc.id, path.clone()).expect("save");
    w.close(doc.id).expect("close");
    let doc = w.open(path, None).expect("reopen");

    let list = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages");
    let mut batch = Vec::new();
    for p in 0..4u32 {
        let r = w.ocr_raster(doc.id, list.source, p).expect("raster");
        let (rw, rh) = r.pixels.dimensions();
        if p % 2 == 0 {
            assert!(rw < rh, "page {p} should be portrait: {rw}x{rh}");
            assert_aspect_close(rw, rh, 240.0, 300.0);
        } else {
            assert!(rw > rh, "page {p} should be landscape: {rw}x{rh}");
            assert_aspect_close(rw, rh, 300.0, 240.0);
        }
        batch.push(OcrPageResult {
            page: p,
            lines: vec![e2e_support::ocr_line(&format!("RotPage {p}"), 0.25, 0.32)],
        });
    }
    w.commit_searchable(doc.id, list.source, batch, Arc::new(AtomicBool::new(false)))
        .expect("commit");
    for p in 0..4u32 {
        let hits = w.search(doc.id, format!("RotPage {p}")).expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].page, p);
        let r = hits[0].rects[0];
        let sel = w
            .select_text(
                doc.id,
                p,
                (r.x + 1.0, r.y + r.h / 2.0),
                (r.x + r.w - 1.0, r.y + r.h / 2.0),
            )
            .expect("select_text");
        assert_eq!(sel.text, format!("RotPage {p}"));
    }
    let _ = w.close(doc.id);
}

#[test]
fn f11_t2_scan_edit_raster_on_low_vs_high_dpi_matches_ocr_raster_matrix() {
    let w = e2e_support::worker();
    for (px_w, px_h) in [(612u32, 792u32), (2550u32, 3300u32)] {
        let doc = e2e_support::scan_doc_with_dims(&w, 612.0, 792.0, px_w, px_h, 1);
        let ocr_list = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages");
        let ocr_r = w
            .ocr_raster(doc.id, ocr_list.source, 0)
            .expect("ocr_raster");
        let (_, edit_r) = w
            .scan_edit_raster(doc.id, doc.revision, 0)
            .expect("scan_edit_raster");
        assert_matrix_close(ocr_r.matrix, edit_r.matrix);
        assert_aspect_close(edit_r.pixels.width(), edit_r.pixels.height(), 612.0, 792.0);
        if e2e_support::is_strict_mode() && px_w < 2550 {
            assert!(
                ocr_r.pixels.width() <= px_w.max(850) && ocr_r.pixels.height() <= px_h.max(1100)
            );
        }
        let _ = w.close(doc.id);
    }
}

#[test]
fn f11_t2_extreme_wide_banner_page_respects_8192_cap() {
    let w = e2e_support::worker();
    let doc = e2e_support::scan_doc_with_dims(&w, 3000.0, 200.0, 3000, 200, 1);
    let list = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages");
    let raster = w.ocr_raster(doc.id, list.source, 0).expect("ocr_raster");
    let (rw, rh) = raster.pixels.dimensions();
    assert!(rw <= 8192 && rh <= 8192, "cap exceeded: {rw}x{rh}");
    assert!(u64::from(rw) * u64::from(rh) <= 10_000_000);
    assert!(rw > rh * 10, "expected wide banner ratio: {rw}x{rh}");
    let _ = w.close(doc.id);
}

// ---------------------------------------------------------------------------
// F12 — Single-render prepare_scan_lines & separate_scan_lines (5 T1 + 5 T2)
// ---------------------------------------------------------------------------

#[test]
fn f12_t1_tinted_paper_uniform_ring_detects_exact_rgb() {
    let w = e2e_support::worker();
    let (doc, lines) = e2e_support::tinted_multiline_scan(&w, PAPER, false);
    let source = w
        .scan_edit_pages(doc.id, doc.revision)
        .expect("scan_edit_pages")
        .source;
    let targets = w
        .prepare_scan_lines(doc.id, source, 0, lines, Arc::new(AtomicBool::new(false)))
        .expect("prepare");
    assert_eq!(targets.len(), 2);
    for t in &targets {
        assert_eq!(t.info().paper, Some(PAPER));
        assert!(!t.info().reconstruct_background);
        assert!(t.info().reason.is_none());
    }
    let _ = w.close(doc.id);
}

#[test]
fn f12_t1_patterned_paper_sets_reconstruct_background_true() {
    let w = e2e_support::worker();
    let (doc, lines) = e2e_support::tinted_multiline_scan(&w, [0, 0, 0], true);
    let source = w
        .scan_edit_pages(doc.id, doc.revision)
        .expect("scan_edit_pages")
        .source;
    let targets = w
        .prepare_scan_lines(doc.id, source, 0, lines, Arc::new(AtomicBool::new(false)))
        .expect("prepare");
    assert_eq!(targets.len(), 2);
    for t in &targets {
        assert_eq!(t.info().paper, None);
        assert!(t.info().reconstruct_background);
        assert!(t.info().reason.is_none());
    }
    let _ = w.close(doc.id);
}

#[test]
fn f12_t1_overlapping_boxes_with_clear_gap_separated_cleanly() {
    let w = e2e_support::worker();
    let (doc, separable, _) = e2e_support::overlapping_scan_lines_doc(&w);
    let source = w
        .scan_edit_pages(doc.id, doc.revision)
        .expect("scan_edit_pages")
        .source;
    let targets = w
        .prepare_scan_lines(
            doc.id,
            source,
            0,
            separable,
            Arc::new(AtomicBool::new(false)),
        )
        .expect("prepare separable");
    assert_eq!(targets.len(), 2);
    assert!(targets.iter().all(|t| t.info().reason.is_none()));
    assert!(
        targets[0].info().rect.y + targets[0].info().rect.h <= targets[1].info().rect.y,
        "expected clean separation: {:?} vs {:?}",
        targets[0].info().rect,
        targets[1].info().rect
    );
    let _ = w.close(doc.id);
}

#[test]
fn f12_t1_true_collision_boxes_refused_with_overlap_reason() {
    let w = e2e_support::worker();
    let (doc, _, colliding) = e2e_support::overlapping_scan_lines_doc(&w);
    let source = w
        .scan_edit_pages(doc.id, doc.revision)
        .expect("scan_edit_pages")
        .source;
    let targets = w
        .prepare_scan_lines(
            doc.id,
            source,
            0,
            colliding,
            Arc::new(AtomicBool::new(false)),
        )
        .expect("prepare colliding");
    assert_eq!(targets.len(), 2);
    for t in &targets {
        assert_eq!(t.info().paper, None);
        assert_eq!(
            t.info().reason.as_deref(),
            Some("This line overlaps other page content.")
        );
    }
    let _ = w.close(doc.id);
}

#[test]
fn f12_t1_angled_line_refused_cleanly() {
    let w = e2e_support::worker();
    let (doc, _) = e2e_support::tinted_multiline_scan(&w, PAPER, false);
    let source = w
        .scan_edit_pages(doc.id, doc.revision)
        .expect("scan_edit_pages")
        .source;
    let angled = OcrLine {
        text: "Angled text".into(),
        confidence: 1.0,
        quad: OcrQuad {
            top_left: [0.13, 0.25],
            top_right: [0.43, 0.35],
            bottom_left: [0.13, 0.30],
            bottom_right: [0.43, 0.40],
        },
        words: Vec::new(),
    };
    let targets = w
        .prepare_scan_lines(
            doc.id,
            source,
            0,
            vec![angled],
            Arc::new(AtomicBool::new(false)),
        )
        .expect("prepare angled");
    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].info().paper, None);
    assert_eq!(
        targets[0].info().reason.as_deref(),
        Some("This scan line is angled.")
    );
    assert!(matches!(
        w.commit_scan_line(
            doc.id,
            targets[0].clone(),
            e2e_support::para_doc("No"),
            None,
            Arc::new(AtomicBool::new(false)),
        ),
        Err(CoreError::InvalidRequest(_))
    ));
    let _ = w.close(doc.id);
}

#[test]
fn f12_t2_rotated_cropped_scan_line_commit_and_assert_same_outside() {
    let w = e2e_support::worker();
    let dir = TempDir::new().expect("tempdir");
    let doc = rotated_cropped_scan(&w, dir.path(), "rot_crop_edit.pdf");
    let before = e2e_support::render_full_page(&w, doc.id, 0, 2.0);
    let source = w
        .scan_edit_pages(doc.id, doc.revision)
        .expect("scan_edit_pages")
        .source;
    let edge_line = e2e_support::ocr_line("Рахунок 0417", 0.002, 0.052);
    let targets = w
        .prepare_scan_lines(
            doc.id,
            source,
            0,
            vec![edge_line],
            Arc::new(AtomicBool::new(false)),
        )
        .expect("prepare");
    let target = &targets[0];
    assert_eq!(target.info().rect.y, 0.0);
    assert_eq!(target.info().paper, Some(PAPER));
    let placement = RectPt {
        h: 17.0,
        ..target.info().frame
    };
    w.commit_scan_line(
        doc.id,
        target.clone(),
        e2e_support::para_doc_styled("Edge", "Noto Sans", 10.0),
        Some(placement),
        Arc::new(AtomicBool::new(false)),
    )
    .expect("commit rotated edge");
    let hits = w.search(doc.id, "Edge".into()).expect("search Edge");
    assert_eq!(hits.len(), 1);
    let after = e2e_support::render_full_page(&w, doc.id, 0, 2.0);
    e2e_support::assert_same_outside(
        &before,
        &after,
        2.0,
        &[target.info().rect, hits[0].rects[0]],
        2.0,
    );

    w.undo(doc.id).expect("undo");
    assert_eq!(e2e_support::render_full_page(&w, doc.id, 0, 2.0), before);
    w.redo(doc.id).expect("redo");
    assert_eq!(e2e_support::render_full_page(&w, doc.id, 0, 2.0), after);
    let _ = w.close(doc.id);
}

#[test]
fn f12_t2_commit_scan_line_on_tinted_paper_preserves_surrounding_pixels() {
    let w = e2e_support::worker();
    let dir = TempDir::new().expect("tempdir");
    let (doc, lines) = e2e_support::tinted_multiline_scan(&w, PAPER, false);
    let before = e2e_support::render_full_page(&w, doc.id, 0, 2.0);
    let source = w
        .scan_edit_pages(doc.id, doc.revision)
        .expect("scan_edit_pages")
        .source;
    let targets = w
        .prepare_scan_lines(doc.id, source, 0, lines, Arc::new(AtomicBool::new(false)))
        .expect("prepare");
    let target = &targets[0];
    let placement = RectPt {
        y: 103.0,
        ..target.info().frame
    };
    w.commit_scan_line(
        doc.id,
        target.clone(),
        replacement_for(target, "Invoice 0901"),
        Some(placement),
        Arc::new(AtomicBool::new(false)),
    )
    .expect("commit");
    let after = e2e_support::render_full_page(&w, doc.id, 0, 2.0);
    assert_eq!(e2e_support::pixel_at(&after, 2.0, 94.0, 87.0), PAPER);
    e2e_support::assert_same_outside(&before, &after, 2.0, &[target.info().rect, placement], 2.0);

    let out = dir.path().join("tinted_saved.pdf");
    w.save_as(doc.id, out.clone()).expect("save");
    w.close(doc.id).expect("close");
    let reopened = w.open(out, None).expect("reopen");
    assert_eq!(
        w.search(reopened.id, "Invoice 0901".into())
            .expect("search")
            .len(),
        1
    );
    let _ = w.close(reopened.id);
}

#[test]
fn f12_t2_note_annotation_protects_scan_line_under_it() {
    let w = e2e_support::worker();
    let (doc, lines) = e2e_support::tinted_multiline_scan(&w, PAPER, false);
    let noted = w
        .add_note(
            doc.id,
            0,
            doc.revision,
            NoteSpec {
                point: (60.0, 85.0),
                contents: "Protected region".into(),
                color: [255, 235, 0],
            },
        )
        .expect("add_note")
        .info;
    let source = w
        .scan_edit_pages(noted.id, noted.revision)
        .expect("scan_edit_pages")
        .source;
    let test_lines = vec![
        lines[0].clone(),
        e2e_support::ocr_line("Below popup 1200", 0.72, 0.77),
    ];
    let targets = w
        .prepare_scan_lines(
            noted.id,
            source,
            0,
            test_lines,
            Arc::new(AtomicBool::new(false)),
        )
        .expect("prepare");
    assert_eq!(
        targets[0].info().reason.as_deref(),
        Some("This line overlaps other page content.")
    );
    assert_eq!(targets[1].info().reason, None);
    assert_eq!(targets[1].info().paper, Some(PAPER));
    let _ = w.close(noted.id);
}

#[test]
fn f12_t2_prepare_scan_lines_over_512_limit_and_blank_lines() {
    let w = e2e_support::worker();
    let (doc, valid_lines) = e2e_support::tinted_multiline_scan(&w, PAPER, false);
    let source = w
        .scan_edit_pages(doc.id, doc.revision)
        .expect("scan_edit_pages")
        .source;

    let too_many: Vec<OcrLine> = (0..513)
        .map(|i| {
            let y0 = (i as f32 * 0.0015).min(0.95);
            e2e_support::ocr_line(&format!("L{i}"), y0, y0 + 0.01)
        })
        .collect();
    assert!(matches!(
        w.prepare_scan_lines(
            doc.id,
            source,
            0,
            too_many,
            Arc::new(AtomicBool::new(false)),
        ),
        Err(CoreError::InvalidRequest(_))
    ));

    let mut with_blanks = vec![
        e2e_support::ocr_line("", 0.05, 0.10),
        e2e_support::ocr_line("   \t  ", 0.12, 0.17),
    ];
    with_blanks.extend(valid_lines);
    let targets = w
        .prepare_scan_lines(
            doc.id,
            source,
            0,
            with_blanks,
            Arc::new(AtomicBool::new(false)),
        )
        .expect("prepare filtering blanks");
    assert_eq!(targets.len(), 2);
    assert_eq!(targets[0].info().text, "Рахунок 0417");
    assert_eq!(targets[1].info().text, "Total 1200");
    let _ = w.close(doc.id);
}

#[test]
fn f12_t2_prepare_scan_lines_cancellation_and_patterned_reconstruct_commit() {
    let w = e2e_support::worker();
    let (doc, lines) = e2e_support::tinted_multiline_scan(&w, [0, 0, 0], true);
    let source = w
        .scan_edit_pages(doc.id, doc.revision)
        .expect("scan_edit_pages")
        .source;

    assert!(matches!(
        w.prepare_scan_lines(
            doc.id,
            source,
            0,
            lines.clone(),
            Arc::new(AtomicBool::new(true)),
        ),
        Err(CoreError::Cancelled)
    ));

    #[cfg(unix)]
    {
        let dir = TempDir::new().expect("tempdir");
        let (helper, model) = e2e_support::synthetic_inpaint_helper(dir.path(), 0);
        let before = e2e_support::render_full_page(&w, doc.id, 0, 2.0);
        let target = w
            .prepare_scan_lines(
                doc.id,
                source,
                0,
                vec![lines[0].clone()],
                Arc::new(AtomicBool::new(false)),
            )
            .expect("prepare patterned")
            .remove(0);
        assert!(target.info().reconstruct_background);
        let preview_png = w
            .reconstruct_scan_line(
                doc.id,
                target.clone(),
                helper,
                model,
                Arc::new(AtomicBool::new(false)),
            )
            .expect("reconstruct");
        assert!(e2e_support::is_png_bytes(&preview_png));
        let patch_rect = target.info().rect;
        let outcome = w
            .commit_scan_line(
                doc.id,
                target,
                e2e_support::para_doc(""),
                None,
                Arc::new(AtomicBool::new(false)),
            )
            .expect("commit clear patterned");
        assert_eq!(outcome.info.revision, doc.revision + 1);
        let after = e2e_support::render_full_page(&w, doc.id, 0, 2.0);
        e2e_support::assert_same_outside(&before, &after, 2.0, &[patch_rect], 2.0);
        w.undo(doc.id).expect("undo");
        assert_eq!(e2e_support::render_full_page(&w, doc.id, 0, 2.0), before);
    }
    let _ = w.close(doc.id);
}

// ---------------------------------------------------------------------------
// F13 — commit_searchable batch font & verification speedups (5 T1 + 5 T2)
// ---------------------------------------------------------------------------

#[test]
fn f13_t1_commit_searchable_pixel_invariance_1x_and_2x() {
    let w = e2e_support::worker();
    let doc = custom_scan_doc(&w, 240.0, 300.0, 480, 600, 3, PAPER);
    let before_1x: Vec<_> = (0..3)
        .map(|p| e2e_support::render_full_page(&w, doc.id, p, 1.0))
        .collect();
    let before_2x: Vec<_> = (0..3)
        .map(|p| e2e_support::render_full_page(&w, doc.id, p, 2.0))
        .collect();
    let source = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages").source;
    let pages = (0..3u32)
        .map(|p| OcrPageResult {
            page: p,
            lines: vec![e2e_support::ocr_line_with_words(
                &format!("InvariantPage {p} 0417"),
                0.27,
                0.32,
            )],
        })
        .collect();
    w.commit_searchable(doc.id, source, pages, Arc::new(AtomicBool::new(false)))
        .expect("commit_searchable");

    for p in 0..3u32 {
        assert_eq!(
            e2e_support::render_full_page(&w, doc.id, p, 1.0),
            before_1x[p as usize]
        );
        assert_eq!(
            e2e_support::render_full_page(&w, doc.id, p, 2.0),
            before_2x[p as usize]
        );
    }
    let _ = w.close(doc.id);
}

#[test]
fn f13_t1_commit_searchable_single_undo_and_redo_batch() {
    let w = e2e_support::worker();
    let doc = custom_scan_doc(&w, 240.0, 300.0, 480, 600, 4, PAPER);
    let source = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages").source;
    let pages = (0..4u32)
        .map(|p| OcrPageResult {
            page: p,
            lines: vec![e2e_support::ocr_line(
                &format!("UndoBatch {p} Token0417"),
                0.27,
                0.32,
            )],
        })
        .collect();
    let after = w
        .commit_searchable(doc.id, source, pages, Arc::new(AtomicBool::new(false)))
        .expect("commit");
    assert_eq!(after.revision, doc.revision + 1);
    assert_eq!(
        w.search(doc.id, "Token0417".into()).expect("search").len(),
        4
    );

    w.undo(doc.id).expect("undo");
    assert!(w
        .search(doc.id, "Token0417".into())
        .expect("search")
        .is_empty());

    w.redo(doc.id).expect("redo");
    assert_eq!(
        w.search(doc.id, "Token0417".into()).expect("search").len(),
        4
    );
    let _ = w.close(doc.id);
}

#[test]
fn f13_t1_commit_searchable_already_searchable_is_noop() {
    let w = e2e_support::worker();
    let doc = custom_scan_doc(&w, 240.0, 300.0, 480, 600, 2, PAPER);
    let source1 = w
        .ocr_pages(doc.id, doc.revision)
        .expect("ocr_pages 1")
        .source;
    let make_pages = || {
        vec![
            OcrPageResult {
                page: 0,
                lines: vec![e2e_support::ocr_line("FirstPass 0417", 0.27, 0.32)],
            },
            OcrPageResult {
                page: 1,
                lines: vec![e2e_support::ocr_line("FirstPass 0417", 0.27, 0.32)],
            },
        ]
    };
    let after1 = w
        .commit_searchable(
            doc.id,
            source1,
            make_pages(),
            Arc::new(AtomicBool::new(false)),
        )
        .expect("commit 1");
    let source2 = w
        .ocr_pages(doc.id, after1.revision)
        .expect("ocr_pages 2")
        .source;
    let after2 = w
        .commit_searchable(
            doc.id,
            source2,
            make_pages(),
            Arc::new(AtomicBool::new(false)),
        )
        .expect("commit 2 noop");
    assert_eq!(after2.revision, after1.revision);
    assert_eq!(
        w.search(doc.id, "FirstPass 0417".into())
            .expect("search")
            .len(),
        2
    );
    let _ = w.close(doc.id);
}

#[test]
fn f13_t1_commit_searchable_rejects_duplicate_page_indices() {
    let w = e2e_support::worker();
    let doc = custom_scan_doc(&w, 240.0, 300.0, 480, 600, 2, PAPER);
    let source = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages").source;
    let err = w.commit_searchable(
        doc.id,
        source,
        vec![
            OcrPageResult {
                page: 0,
                lines: vec![e2e_support::ocr_line("Dup A", 0.27, 0.32)],
            },
            OcrPageResult {
                page: 0,
                lines: vec![e2e_support::ocr_line("Dup B", 0.45, 0.50)],
            },
        ],
        Arc::new(AtomicBool::new(false)),
    );
    assert!(matches!(err, Err(CoreError::InvalidRequest(_))));
    assert_eq!(w.info(doc.id).expect("info").revision, doc.revision);
    assert!(w.search(doc.id, "Dup".into()).expect("search").is_empty());
    let _ = w.close(doc.id);
}

#[test]
fn f13_t1_commit_searchable_words_vs_empty_words_both_searchable() {
    let w = e2e_support::worker();
    let doc = custom_scan_doc(&w, 240.0, 300.0, 480, 600, 2, PAPER);
    let source = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages").source;
    w.commit_searchable(
        doc.id,
        source,
        vec![
            OcrPageResult {
                page: 0,
                lines: vec![e2e_support::ocr_line_with_words("Рахунок 0417", 0.27, 0.32)],
            },
            OcrPageResult {
                page: 1,
                lines: vec![e2e_support::ocr_line("Invoice 0417", 0.27, 0.32)],
            },
        ],
        Arc::new(AtomicBool::new(false)),
    )
    .expect("commit");
    for (p, phrase) in [(0u32, "Рахунок 0417"), (1u32, "Invoice 0417")] {
        let hits = w.search(doc.id, phrase.into()).expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].page, p);
        let rects = &hits[0].rects;
        let x0 = rects.iter().map(|r| r.x).fold(f32::INFINITY, f32::min);
        let x1 = rects.iter().map(|r| r.x + r.w).fold(0.0, f32::max);
        let y_mid = rects[0].y + rects[0].h / 2.0;
        let sel = w
            .select_text(doc.id, p, (x0 + 0.5, y_mid), (x1 - 0.5, y_mid))
            .expect("select");
        assert_eq!(sel.text, phrase);
    }
    let _ = w.close(doc.id);
}

#[test]
fn f13_t2_commit_searchable_save_reopen_search_and_select_text_multilingual() {
    let w = e2e_support::worker();
    let dir = TempDir::new().expect("tempdir");
    let doc = custom_scan_doc(&w, 595.0, 842.0, 1240, 1754, 5, PAPER);
    let source = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages").source;
    let pages = vec![
        OcrPageResult {
            page: 0,
            lines: vec![e2e_support::ocr_line("English Invoice 0417", 0.27, 0.32)],
        },
        OcrPageResult {
            page: 1,
            lines: vec![e2e_support::ocr_line("Счёт за услуги 0417", 0.27, 0.32)],
        },
        OcrPageResult {
            page: 2,
            lines: vec![e2e_support::ocr_line("Рахунок ЇЄІҐ 0417", 0.27, 0.32)],
        },
        OcrPageResult {
            page: 3,
            lines: vec![e2e_support::ocr_line("請求書 漢字 ▶ 0417", 0.27, 0.32)],
        },
        OcrPageResult {
            page: 4,
            lines: vec![
                e2e_support::ocr_line("Τιμολόγιο 0417", 0.27, 0.32),
                e2e_support::ocr_line("Straße Café 0417", 0.45, 0.50),
            ],
        },
    ];
    w.commit_searchable(doc.id, source, pages, Arc::new(AtomicBool::new(false)))
        .expect("commit 5p");

    let out = dir.path().join("batch5.pdf");
    w.save_as(doc.id, out.clone()).expect("save");
    w.close(doc.id).expect("close");

    let reopened = w.open(out, None).expect("reopen");
    for (p, needle) in [
        (0u32, "English Invoice"),
        (1u32, "Счёт за услуги"),
        (2u32, "ЇЄІҐ"),
        (3u32, "漢字"),
        (4u32, "Τιμολόγιο"),
        (4u32, "Straße Café"),
    ] {
        let hits = w.search(reopened.id, needle.into()).expect("search");
        assert!(!hits.is_empty(), "missing hit on page {p} for {needle}");
        assert_eq!(hits[0].page, p);
        let rects = &hits[0].rects;
        let x0 = rects.iter().map(|r| r.x).fold(f32::INFINITY, f32::min);
        let x1 = rects.iter().map(|r| r.x + r.w).fold(0.0, f32::max);
        let y_mid = rects[0].y + rects[0].h / 2.0;
        let sel = w
            .select_text(reopened.id, p, (x0 + 0.5, y_mid), (x1 - 0.5, y_mid))
            .expect("select");
        assert!(sel.text.contains(needle), "page {p}: {:?}", sel.text);
    }
    let _ = w.close(reopened.id);
}

#[test]
fn f13_t2_commit_searchable_cancellation_is_atomic() {
    let w = e2e_support::worker();
    let doc = custom_scan_doc(&w, 240.0, 300.0, 480, 600, 4, PAPER);
    let source = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages").source;
    let pages = (0..4u32)
        .map(|p| OcrPageResult {
            page: p,
            lines: vec![e2e_support::ocr_line("CancelAtomic 0417", 0.27, 0.32)],
        })
        .collect();
    let res = w.commit_searchable(doc.id, source, pages, Arc::new(AtomicBool::new(true)));
    assert!(matches!(res, Err(CoreError::Cancelled)));
    assert_eq!(w.info(doc.id).expect("info").revision, doc.revision);
    assert!(w
        .search(doc.id, "CancelAtomic".into())
        .expect("search")
        .is_empty());
    let _ = w.close(doc.id);
}

#[test]
fn f13_t2_commit_searchable_malformed_later_page_rolls_back_batch() {
    let w = e2e_support::worker();
    let doc = custom_scan_doc(&w, 240.0, 300.0, 480, 600, 4, PAPER);
    let source = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages").source;
    let mut broken = e2e_support::ocr_line("BrokenQuad", 0.27, 0.32);
    broken.quad.top_right[0] = 1.2;

    let res = w.commit_searchable(
        doc.id,
        source,
        vec![
            OcrPageResult {
                page: 0,
                lines: vec![e2e_support::ocr_line("BatchRollback 0", 0.27, 0.32)],
            },
            OcrPageResult {
                page: 1,
                lines: vec![e2e_support::ocr_line("BatchRollback 1", 0.27, 0.32)],
            },
            OcrPageResult {
                page: 2,
                lines: vec![e2e_support::ocr_line("BatchRollback 2", 0.27, 0.32)],
            },
            OcrPageResult {
                page: 3,
                lines: vec![broken],
            },
        ],
        Arc::new(AtomicBool::new(false)),
    );
    assert!(res.is_err());
    assert_eq!(w.info(doc.id).expect("info").revision, doc.revision);
    assert!(w
        .search(doc.id, "BatchRollback".into())
        .expect("search")
        .is_empty());
    let list = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages");
    assert!(list.pages.iter().all(|p| p.eligible));
    let _ = w.close(doc.id);
}

#[test]
fn f13_t2_commit_searchable_then_edit_scan_line_removes_old_hit_only() {
    let w = e2e_support::worker();
    let (doc, lines) = e2e_support::tinted_multiline_scan(&w, PAPER, false);
    let identical = vec![
        e2e_support::ocr_line("Рахунок 0417", 0.27, 0.32),
        e2e_support::ocr_line("Рахунок 0417", 0.57, 0.62),
    ];
    let _ = lines;
    let ocr_src = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages").source;
    let searchable = w
        .commit_searchable(
            doc.id,
            ocr_src,
            vec![OcrPageResult {
                page: 0,
                lines: identical.clone(),
            }],
            Arc::new(AtomicBool::new(false)),
        )
        .expect("commit_searchable");
    assert_eq!(
        w.search(doc.id, "Рахунок 0417".into())
            .expect("search")
            .len(),
        2
    );

    let edit_src = w
        .scan_edit_pages(doc.id, searchable.revision)
        .expect("scan_edit_pages")
        .source;
    let targets = w
        .prepare_scan_lines(
            doc.id,
            edit_src,
            0,
            identical,
            Arc::new(AtomicBool::new(false)),
        )
        .expect("prepare");
    w.commit_scan_line(
        doc.id,
        targets[0].clone(),
        replacement_for(&targets[0], "Рахунок 0901"),
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .expect("commit line 0");

    let remaining = w.search(doc.id, "Рахунок 0417".into()).expect("search old");
    assert_eq!(remaining.len(), 1);
    assert!(remaining[0].rects[0].y > 150.0);
    assert_eq!(
        w.search(doc.id, "Рахунок 0901".into())
            .expect("search new")
            .len(),
        1
    );
    let _ = w.close(doc.id);
}

#[test]
fn f13_t2_commit_searchable_prepared_markdown_non_mutating() {
    let w = e2e_support::worker();
    let doc = custom_scan_doc(&w, 612.0, 792.0, 1275, 1650, 1, PAPER);
    let draft = w
        .prepare_markdown_with_ocr(
            doc.id,
            doc.revision,
            vec![0],
            vec![OcrPageResult {
                page: 0,
                lines: vec![
                    e2e_support::ocr_line("Straße", 0.4, 0.45),
                    e2e_support::ocr_line("Wohnungsgeberbestätigung", 0.1, 0.15),
                ],
            }],
        )
        .expect("prepare_markdown_with_ocr");
    assert_eq!(draft, "Wohnungsgeberbestätigung\n\nStraße\n");
    assert_eq!(w.info(doc.id).expect("info").revision, doc.revision);
    assert!(w
        .search(doc.id, "Straße".into())
        .expect("search")
        .is_empty());
    let list = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages");
    assert_eq!(list.pages.len(), 1);
    assert!(list.pages[0].eligible);
    let _ = w.close(doc.id);
}

#[test]
fn an_opted_in_maximum_dpi_lowers_the_recognition_raster() {
    let w = e2e_support::worker();
    let doc = e2e_support::scan_doc_with_dims(&w, 612.0, 792.0, 2550, 3300, 1);
    let source = w.ocr_pages(doc.id, doc.revision).unwrap().source;
    let size = |max_dpi| {
        w.ocr_raster_capped(doc.id, source, 0, max_dpi)
            .unwrap()
            .pixels
            .dimensions()
    };
    assert_eq!(size(None), (2550, 3300));
    assert_eq!(size(Some(150)), (1275, 1650));
    assert_eq!(size(Some(10)), (612, 792), "clamped up to 72");
    assert_eq!(size(Some(1200)), (2550, 3300), "clamped down to 300");
}
