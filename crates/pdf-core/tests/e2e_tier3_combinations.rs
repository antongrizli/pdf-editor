mod e2e_common;

use std::io::Read;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    mpsc, Arc,
};
use std::time::{Duration, Instant};

use image::{Rgb, RgbImage, RgbaImage};
use ocr::{OcrEngine, OcrError, OcrLine, OcrOptions, OcrRecognitionLevel, VisionEngine};
use pdf_core::{
    ComplexReason, ConversionFormat, CoreError, DocInfo, DocWorker, NoteSpec, OcrPageResult,
    RectPt, TextBlock, TileRequest,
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

fn assert_aspect_close(w: u32, h: u32, expected_w: f32, expected_h: f32) {
    let actual = w as f32 / h as f32;
    let expected = expected_w / expected_h;
    assert!(
        (actual - expected).abs() <= expected * 0.02 + 0.01,
        "aspect mismatch: {w}x{h} ({actual:.4}) vs {expected_w}x{expected_h} ({expected:.4})"
    );
}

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
    let rect = e2e_common::rect(0.0, 0.0, width_pt, height_pt);
    for page in 0..pages {
        let bar = ((px_h / 6).saturating_add(page * (px_h / 16).max(4))).min(px_h - 5);
        let png = e2e_common::make_scan_png(px_w, px_h, paper, false, &[bar]);
        info = w
            .place_image(info.id, page, info.revision, rect, png)
            .expect("place scan page")
            .info;
    }
    info
}

// ============================================================================
// 1. F1 x F2 x F6: lopdf build + cropped/rotated high-zoom + single-page rev
// ============================================================================

#[test]
fn t3_f1_f2_f6_lopdf_cropped_rotated_single_page_edit_isolates_revisions() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();

    // Part A: Cropped + 90-deg rotated page rendering parity at 1.0x and 8.0x clipped tiles.
    let cropped_path =
        e2e_common::cropped_rotated_pdf(dir.path(), "cropped_rot90.pdf", 90, [72, 100, 500, 700]);
    let cropped_doc = w.open(cropped_path, None).unwrap();
    assert_eq!(cropped_doc.pages.len(), 1);
    assert_eq!(cropped_doc.pages[0].rotation_deg, 90);
    // CropBox width=428, height=600 -> rotated 90 deg becomes 600 x 428 pt.
    assert_eq!(
        (
            cropped_doc.pages[0].width_pt,
            cropped_doc.pages[0].height_pt
        ),
        (600.0, 428.0)
    );
    let cropped_1x = e2e_common::render_full_page(&w, cropped_doc.id, 0, 1.0);
    assert_eq!(cropped_1x.dimensions(), (600, 428));
    // Outer red square at (10, 10) in MediaBox must be clipped out; blue/green inside CropBox must appear.
    let has_blue = cropped_1x
        .pixels()
        .any(|p| p.0[2] > 180 && p.0[0] < 60 && p.0[1] < 110);
    let has_green = cropped_1x
        .pixels()
        .any(|p| p.0[1] > 150 && p.0[0] < 60 && p.0[2] < 100);
    assert!(has_blue && has_green, "expected cropped shapes inside view");
    let has_red_corner = cropped_1x
        .pixels()
        .any(|p| p.0[0] > 200 && p.0[1] < 50 && p.0[2] < 50);
    assert!(
        !has_red_corner,
        "outer MediaBox red box must be cropped out"
    );

    // 8.0x clipped tile (4800 x 3424 > 16MP cap) stitched parity.
    let big_8x = e2e_common::decode_png(
        &w.render_tile(tile(cropped_doc.id, 0, 8.0, 200, 200, 512, 512))
            .unwrap(),
    );
    let mut stitched = RgbaImage::new(512, 512);
    for dy in [0_u32, 256] {
        for dx in [0_u32, 256] {
            let sub = e2e_common::decode_png(
                &w.render_tile(tile(cropped_doc.id, 0, 8.0, 200 + dx, 200 + dy, 256, 256))
                    .unwrap(),
            );
            image::imageops::replace(&mut stitched, &sub, i64::from(dx), i64::from(dy));
        }
    }
    assert!(e2e_common::max_channel_diff(&big_8x, &stitched) <= 2);
    w.close(cropped_doc.id).unwrap();

    // Part B: 4-page rotated mixed lopdf doc + single-page edit isolates page_revisions & pixels.
    let mixed_path = e2e_common::make_lopdf_mixed_pdf(dir.path(), "mixed4.pdf", 4, true);
    let doc = w.open(mixed_path, None).unwrap();
    assert_eq!(doc.pages.len(), 4);
    assert_eq!(
        e2e_common::page_revisions(&doc),
        Some(vec![doc.revision; 4])
    );
    let before_pages: Vec<RgbaImage> = (0..4)
        .map(|p| e2e_common::render_full_page(&w, doc.id, p, 1.0))
        .collect();

    let edited = w
        .insert_text_block(
            doc.id,
            1,
            doc.revision,
            e2e_common::rect(72.0, 120.0, 320.0, 48.0),
            e2e_common::para_doc("Tier3 Rotated Edit Marker"),
        )
        .unwrap()
        .info;
    assert_page_revisions_isolated(&doc, &edited, &[1]);

    for p in [0_u32, 2, 3] {
        assert_eq!(
            e2e_common::render_full_page(&w, edited.id, p, 1.0),
            before_pages[p as usize],
            "unaffected page {p} pixels changed"
        );
    }
    assert_ne!(
        e2e_common::render_full_page(&w, edited.id, 1, 1.0),
        before_pages[1]
    );

    // 8.0x clipped tile on edited page 1 matches stitched sub-tiles.
    let p1_8x = e2e_common::decode_png(
        &w.render_tile(tile(edited.id, 1, 8.0, 400, 800, 512, 512))
            .unwrap(),
    );
    let mut p1_stitched = RgbaImage::new(512, 512);
    for dy in [0_u32, 256] {
        for dx in [0_u32, 256] {
            let sub = e2e_common::decode_png(
                &w.render_tile(tile(edited.id, 1, 8.0, 400 + dx, 800 + dy, 256, 256))
                    .unwrap(),
            );
            image::imageops::replace(&mut p1_stitched, &sub, i64::from(dx), i64::from(dy));
        }
    }
    assert!(e2e_common::max_channel_diff(&p1_8x, &p1_stitched) <= 2);

    w.close(edited.id).unwrap();
}

// ============================================================================
// 2. F2 x F3 x F4 x F5: High-zoom clipped + raw vs PNG + gen cancellation
// ============================================================================

#[test]
fn t3_f2_f3_f4_f5_high_zoom_priority_raw_vs_png_and_stale_gen_cancel() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();

    let gen = Arc::new(AtomicU64::new(1));
    // Full-page cache path (1.0x) and high-zoom clipped path (8.0x).
    let req_1x = tile(doc.id, 0, 1.0, 0, 0, 612, 792);
    let req_8x = tile(doc.id, 0, 8.0, 500, 400, 512, 512);

    let png_1x = w.render_tile(req_1x).unwrap();
    let raw_1x = w
        .render_tile_raw_with_priority(
            req_1x,
            DocWorker::PRIORITY_VISIBLE,
            Some((Arc::clone(&gen), 1)),
        )
        .unwrap()
        .into_rgb_image()
        .unwrap();
    assert_eq!(image::load_from_memory(&png_1x).unwrap().to_rgb8(), raw_1x);

    let png_8x = w.render_tile(req_8x).unwrap();
    let raw_8x = w
        .render_tile_raw_with_priority(
            req_8x,
            DocWorker::PRIORITY_VISIBLE,
            Some((Arc::clone(&gen), 1)),
        )
        .unwrap()
        .into_rgb_image()
        .unwrap();
    assert_eq!(image::load_from_memory(&png_8x).unwrap().to_rgb8(), raw_8x);

    let thumb_png = w.render_thumbnail(doc.id, 2, 160).unwrap();
    let thumb_raw = w
        .render_thumbnail_raw_with_priority(
            doc.id,
            2,
            160,
            DocWorker::PRIORITY_THUMBNAIL,
            Some((Arc::clone(&gen), 1)),
        )
        .unwrap()
        .into_rgb_image()
        .unwrap();
    assert_eq!(
        image::load_from_memory(&thumb_png).unwrap().to_rgb8(),
        thumb_raw
    );

    // Stale generation cancellation across both tile and thumbnail APIs.
    gen.store(2, Ordering::Release);
    assert!(matches!(
        w.render_tile_raw_with_priority(
            req_1x,
            DocWorker::PRIORITY_VISIBLE,
            Some((Arc::clone(&gen), 1)),
        ),
        Err(CoreError::Cancelled)
    ));
    assert!(matches!(
        w.render_tile_raw_with_priority(
            req_8x,
            DocWorker::PRIORITY_PREFETCH,
            Some((Arc::clone(&gen), 1)),
        ),
        Err(CoreError::Cancelled)
    ));
    assert!(matches!(
        w.render_thumbnail_raw_with_priority(
            doc.id,
            0,
            160,
            DocWorker::PRIORITY_THUMBNAIL,
            Some((Arc::clone(&gen), 1)),
        ),
        Err(CoreError::Cancelled)
    ));

    // Current generation (gen=2) succeeds with zero cross-talk across scales.
    let raw_1x_g2 = w
        .render_tile_raw_with_priority(
            req_1x,
            DocWorker::PRIORITY_VISIBLE,
            Some((Arc::clone(&gen), 2)),
        )
        .unwrap()
        .into_rgb_image()
        .unwrap();
    let raw_8x_g2 = w
        .render_tile_raw_with_priority(
            req_8x,
            DocWorker::PRIORITY_VISIBLE,
            Some((Arc::clone(&gen), 2)),
        )
        .unwrap()
        .into_rgb_image()
        .unwrap();
    assert_eq!(raw_1x_g2, raw_1x);
    assert_eq!(raw_8x_g2, raw_8x);

    w.close(doc.id).unwrap();
}

// ============================================================================
// 3. F3 x F5 x F6: Concurrent multi-doc renders during move_pages + undo/redo
// ============================================================================

#[test]
fn t3_f3_f5_f6_concurrent_multidoc_renders_during_move_and_undo_redo() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let path_a = e2e_common::make_lopdf_mixed_pdf(dir.path(), "doc_a.pdf", 6, false);
    let path_b = e2e_common::make_lopdf_mixed_pdf(dir.path(), "doc_b.pdf", 6, true);

    let doc_a = w.open(path_a, None).unwrap();
    let doc_b = w.open(path_b, None).unwrap();

    let a_p0_before = e2e_common::render_full_page(&w, doc_a.id, 0, 1.0);
    let a_p5_before = e2e_common::render_full_page(&w, doc_a.id, 5, 1.0);
    let b_baselines: Vec<RgbaImage> = (0..6)
        .map(|p| e2e_common::render_full_page(&w, doc_b.id, p, 1.0))
        .collect();

    let (moved_info, undone_info, redone_info) = std::thread::scope(|s| {
        let mut handles = Vec::new();
        for t in 0..4u32 {
            let wc = w.clone();
            let bid = doc_b.id;
            let expected_ref = &b_baselines;
            handles.push(s.spawn(move || {
                for step in 0..6u32 {
                    let p = (t + step) % 6;
                    let raw_tile = wc
                        .render_tile_raw_with_priority(
                            tile(
                                bid,
                                p,
                                1.0,
                                0,
                                0,
                                expected_ref[p as usize].width(),
                                expected_ref[p as usize].height(),
                            ),
                            DocWorker::PRIORITY_VISIBLE,
                            None,
                        )
                        .unwrap()
                        .into_rgb_image()
                        .unwrap();
                    let exp_rgb =
                        image::DynamicImage::ImageRgba8(expected_ref[p as usize].clone()).to_rgb8();
                    assert_eq!(raw_tile, exp_rgb, "doc_b page {p} corrupted");
                    let thumb = wc
                        .render_thumbnail_raw_with_priority(
                            bid,
                            p,
                            128,
                            DocWorker::PRIORITY_THUMBNAIL,
                            None,
                        )
                        .unwrap();
                    assert_eq!(thumb.width.max(thumb.height), 128);
                }
            }));
        }

        let moved = w.move_pages(doc_a.id, vec![5], 0).unwrap();
        assert_page_revisions_structural(&doc_a, &moved);
        assert_eq!(w.search(doc_a.id, "marker_5".into()).unwrap()[0].page, 0);

        let undone = w.undo(doc_a.id).unwrap();
        assert_page_revisions_structural(&moved, &undone);
        assert_eq!(w.search(doc_a.id, "marker_5".into()).unwrap()[0].page, 5);

        let redone = w.redo(doc_a.id).unwrap();
        assert_page_revisions_structural(&undone, &redone);

        for h in handles {
            h.join().unwrap();
        }
        (moved, undone, redone)
    });

    assert_eq!(
        e2e_common::page_revisions(&w.info(doc_b.id).unwrap()),
        e2e_common::page_revisions(&doc_b)
    );
    assert_eq!(
        e2e_common::render_full_page(&w, doc_a.id, 0, 1.0),
        a_p5_before
    );
    assert_eq!(
        e2e_common::render_full_page(&w, doc_a.id, 1, 1.0),
        a_p0_before
    );
    assert_eq!(w.search(doc_a.id, "marker_5".into()).unwrap()[0].page, 0);
    assert!(
        redone_info.revision > undone_info.revision && undone_info.revision > moved_info.revision
    );

    w.close(doc_a.id).unwrap();
    w.close(doc_b.id).unwrap();
}

// ============================================================================
// 4. F5 x F7 x F12: Gated ReconstructScanLine unblocks priority tiles & commits
// ============================================================================

#[cfg(unix)]
#[test]
fn t3_f5_f7_f12_gated_reconstruct_unblocks_priority_tiles_and_commits() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let (helper, model, started, proceed) =
        e2e_common::make_gated_inpaint_helper(dir.path(), "t3_gated");
    let (doc, lines) = e2e_common::tinted_multiline_scan(&w, [238, 226, 180], true);
    let before = e2e_common::render_full_page(&w, doc.id, 0, 2.0);

    let source = w.scan_edit_pages(doc.id, doc.revision).unwrap().source;
    let targets = w
        .prepare_scan_lines(
            doc.id,
            source,
            0,
            vec![lines[0].clone()],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert_eq!(targets.len(), 1);
    let target = targets.into_iter().next().unwrap();
    assert!(target.info().reconstruct_background);
    assert_eq!(target.info().paper, None);

    let recon_done = Arc::new(AtomicBool::new(false));
    let recon_png = std::thread::scope(|s| {
        let wc = w.clone();
        let id = doc.id;
        let t_clone = target.clone();
        let done_c = Arc::clone(&recon_done);
        let handle = s.spawn(move || {
            let png = wc
                .reconstruct_scan_line(id, t_clone, helper, model, Arc::new(AtomicBool::new(false)))
                .unwrap();
            done_c.store(true, Ordering::SeqCst);
            png
        });

        let deadline = Instant::now() + Duration::from_secs(5);
        while !started.exists() {
            assert!(Instant::now() < deadline, "gated helper never started");
            std::thread::sleep(Duration::from_millis(5));
        }

        // Priority visible tiles, thumbnails, and info must complete while subprocess is blocked.
        let vis = w
            .render_tile_raw_with_priority(
                tile(doc.id, 0, 1.0, 0, 0, 240, 300),
                DocWorker::PRIORITY_VISIBLE,
                None,
            )
            .unwrap();
        assert_eq!((vis.width, vis.height), (240, 300));
        let thumb = w
            .render_thumbnail_raw_with_priority(doc.id, 0, 120, DocWorker::PRIORITY_THUMBNAIL, None)
            .unwrap();
        assert_eq!(thumb.height, 120);
        assert_eq!(w.info(doc.id).unwrap().pages.len(), 1);
        assert!(
            !recon_done.load(Ordering::SeqCst),
            "priority renders finished while reconstruct subprocess was still gated"
        );

        std::fs::write(&proceed, b"go").unwrap();
        handle.join().unwrap()
    });
    assert!(e2e_common::is_png_bytes(&recon_png));

    let patch_rect = target.info().rect;
    let placement = RectPt {
        y: 103.0,
        ..target.info().frame
    };
    let committed = w
        .commit_scan_line(
            doc.id,
            target,
            e2e_common::para_doc_styled("Replaced 0417", "Noto Sans", 10.0),
            Some(placement),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap()
        .info;
    assert_eq!(committed.revision, doc.revision + 1);
    let after = e2e_common::render_full_page(&w, doc.id, 0, 2.0);
    assert_ne!(before, after);
    e2e_common::assert_same_outside(&before, &after, 2.0, &[patch_rect, placement], 2.0);
    assert_eq!(w.search(doc.id, "Replaced 0417".into()).unwrap().len(), 1);

    w.undo(doc.id).unwrap();
    assert_eq!(e2e_common::render_full_page(&w, doc.id, 0, 2.0), before);
    w.redo(doc.id).unwrap();
    assert_eq!(e2e_common::render_full_page(&w, doc.id, 0, 2.0), after);

    w.close(doc.id).unwrap();
}

// ============================================================================
// 5. F8 x F9 x F11: Vision availability, OcrOptions & OCR raster bounds
// ============================================================================

#[test]
fn t3_f8_f9_f11_vision_availability_options_and_ocr_raster_bounds() {
    let w = e2e_common::worker();

    // Read-only probe + engine availability consistency (no in-process set_var race).
    let probed = ocr::probe_vision_availability();
    let engine = VisionEngine;
    assert_eq!(engine.availability(), probed);
    assert_eq!(probed.platform_supported, cfg!(target_os = "macos"));

    let avail_json = serde_json::to_value(&probed).unwrap();
    assert!(avail_json.get("platformSupported").is_some());
    assert!(avail_json.get("osSupported").is_some());
    assert!(avail_json.get("computeSupported").is_some());

    // OcrOptions default (Accurate) vs opt-in Fast + maxDpi serde roundtrip.
    let def_opts = OcrOptions::default();
    assert_eq!(def_opts.recognition_level, OcrRecognitionLevel::Accurate);
    assert_eq!(def_opts.max_dpi, None);
    let fast_opts: OcrOptions =
        serde_json::from_str(r#"{"recognitionLevel":"fast","maxDpi":150}"#).unwrap();
    assert_eq!(fast_opts.recognition_level, OcrRecognitionLevel::Fast);
    assert_eq!(fast_opts.max_dpi, Some(150));

    // Empty 0x0 image rejected cleanly without invoking Vision model compilation.
    let zero_img = RgbImage::new(0, 0);
    let err = engine.recognize_with_options(&zero_img, &[], &fast_opts);
    assert!(matches!(
        err,
        Err(OcrError::InvalidImageSize {
            width: 0,
            height: 0
        } | OcrError::UnsupportedPlatform
            | OcrError::Vision(_))
    ));

    // OcrLine / OcrWord UTF-8 byte ranges roundtrip cleanly.
    let line = e2e_common::ocr_line_with_words("Рахунок ЇЄІҐ 0417", 0.25, 0.30);
    let roundtrip: OcrLine = serde_json::from_str(&serde_json::to_string(&line).unwrap()).unwrap();
    assert_eq!(roundtrip, line);
    for word in &roundtrip.words {
        assert!(!roundtrip.text[word.byte_range.clone()].is_empty());
    }

    // Low-DPI, High-DPI, and Banner OCR raster bounds & aspect parity.
    let low_doc = e2e_common::low_dpi_scan_doc(&w, 1);
    let low_src = w.ocr_pages(low_doc.id, low_doc.revision).unwrap().source;
    let low_r = w.ocr_raster(low_doc.id, low_src, 0).unwrap();
    let (lw, lh) = low_r.pixels.dimensions();
    assert!((1..=8192).contains(&lw) && (1..=8192).contains(&lh));
    assert!(u64::from(lw) * u64::from(lh) <= 10_000_000);
    assert_aspect_close(lw, lh, 240.0, 300.0);
    if e2e_common::is_strict_mode() {
        assert!(
            lw <= 334 && lh <= 417,
            "strict native-DPI cap failed: {lw}x{lh}"
        );
    }
    w.close(low_doc.id).unwrap();

    let hi_doc = e2e_common::scan_doc_with_dims(&w, 612.0, 792.0, 5100, 6600, 1);
    let hi_src = w.ocr_pages(hi_doc.id, hi_doc.revision).unwrap().source;
    let hi_r = w.ocr_raster(hi_doc.id, hi_src, 0).unwrap();
    assert_eq!(hi_r.pixels.dimensions(), (2550, 3300));
    w.close(hi_doc.id).unwrap();

    let banner_doc = e2e_common::scan_doc_with_dims(&w, 3000.0, 200.0, 3000, 200, 1);
    let banner_src = w
        .ocr_pages(banner_doc.id, banner_doc.revision)
        .unwrap()
        .source;
    let banner_r = w.ocr_raster(banner_doc.id, banner_src, 0).unwrap();
    let (bw, bh) = banner_r.pixels.dimensions();
    assert!(bw <= 8192 && bh <= 8192);
    assert!(u64::from(bw) * u64::from(bh) <= 10_000_000);
    assert_aspect_close(bw, bh, 3000.0, 200.0);
    w.close(banner_doc.id).unwrap();
}

// ============================================================================
// 6. F9 x F10 x F11 x F13: Parallel multi-page OCR batch commit & save/reopen
// ============================================================================

#[test]
fn t3_f9_f10_f11_f13_parallel_multipage_ocr_batch_commit_and_save_reopen() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();

    let mut doc = custom_scan_doc(&w, 595.0, 842.0, 1240, 1754, 6, TINTED_PAPER);
    for p in 1..6u32 {
        doc = w.rotate_pages(doc.id, vec![p], (p % 4) as i32).unwrap();
    }
    let save_init = dir.path().join("rot6_init.pdf");
    w.save_as(doc.id, save_init.clone()).unwrap();
    w.close(doc.id).unwrap();
    let doc = w.open(save_init, None).unwrap();

    let before_1x: Vec<RgbaImage> = (0..6)
        .map(|p| e2e_common::render_full_page(&w, doc.id, p, 1.0))
        .collect();
    let before_2x: Vec<RgbaImage> = (0..6)
        .map(|p| e2e_common::render_full_page(&w, doc.id, p, 2.0))
        .collect();

    let phrases = [
        "English Invoice 0417",
        "Счёт за услуги 0417",
        "Рахунок ЇЄІҐ 0417",
        "請求書 漢字 ▶ 0417",
        "Τιμολόγιο 0417",
        "Straße Café 0417",
    ];
    let list = w.ocr_pages(doc.id, doc.revision).unwrap();
    assert!(list.pages.iter().all(|p| p.eligible));

    let batch = std::thread::scope(|s| {
        let (tx, rx) = mpsc::channel::<(u32, pdf_core::OcrRaster)>();
        let rx = Arc::new(std::sync::Mutex::new(rx));
        let (res_tx, res_rx) = mpsc::channel::<OcrPageResult>();
        let mut workers = Vec::new();
        for _ in 0..4 {
            let rx_c = Arc::clone(&rx);
            let res_tx_c = res_tx.clone();
            workers.push(s.spawn(move || loop {
                let item = rx_c.lock().unwrap().recv();
                let Ok((page, raster)) = item else { break };
                assert!(raster.pixels.width() > 0 && raster.pixels.height() > 0);
                let phrase = phrases[page as usize];
                let line = if page % 2 == 0 {
                    e2e_common::ocr_line_with_words(phrase, 0.27, 0.32)
                } else {
                    e2e_common::ocr_line(phrase, 0.27, 0.32)
                };
                res_tx_c
                    .send(OcrPageResult {
                        page,
                        lines: vec![line],
                    })
                    .unwrap();
            }));
        }
        drop(res_tx);

        for p in 0..6u32 {
            let r = w.ocr_raster(doc.id, list.source, p).unwrap();
            tx.send((p, r)).unwrap();
        }
        drop(tx);
        for h in workers {
            h.join().unwrap();
        }
        let mut out: Vec<OcrPageResult> = res_rx.into_iter().collect();
        out.sort_by_key(|r| r.page);
        out
    });

    let committed = w
        .commit_searchable(doc.id, list.source, batch, Arc::new(AtomicBool::new(false)))
        .unwrap();
    assert_eq!(committed.revision, doc.revision + 1);

    for p in 0..6u32 {
        assert_eq!(
            e2e_common::render_full_page(&w, doc.id, p, 1.0),
            before_1x[p as usize]
        );
        assert_eq!(
            e2e_common::render_full_page(&w, doc.id, p, 2.0),
            before_2x[p as usize]
        );
    }

    w.undo(doc.id).unwrap();
    assert!(w
        .search(doc.id, "English Invoice".into())
        .unwrap()
        .is_empty());
    w.redo(doc.id).unwrap();

    let final_path = dir.path().join("rot6_searchable.pdf");
    w.save_as(doc.id, final_path.clone()).unwrap();
    w.close(doc.id).unwrap();

    let reopened = w.open(final_path, None).unwrap();
    let queries = [
        (0u32, "English Invoice"),
        (1u32, "Счёт за услуги"),
        (2u32, "ЇЄІҐ"),
        (3u32, "漢字"),
        (4u32, "Τιμολόγιο"),
        (5u32, "Straße Café"),
    ];
    for (p, needle) in queries {
        let hits = w.search(reopened.id, needle.into()).unwrap();
        assert_eq!(hits.len(), 1, "expected 1 hit on page {p} for {needle}");
        assert_eq!(hits[0].page, p);
        let rects = &hits[0].rects;
        let x0 = rects.iter().map(|r| r.x).fold(f32::INFINITY, f32::min);
        let x1 = rects.iter().map(|r| r.x + r.w).fold(0.0, f32::max);
        let y_mid = rects[0].y + rects[0].h / 2.0;
        let sel = w
            .select_text(reopened.id, p, (x0 + 0.5, y_mid), (x1 - 0.5, y_mid))
            .unwrap();
        assert!(
            sel.text.contains(needle),
            "page {p} select_text {:?} missing {needle}",
            sel.text
        );
    }
    w.close(reopened.id).unwrap();
}

// ============================================================================
// 7. F10 x F12 x F13: Contrast retry + overlapping line separation + commit
// ============================================================================

#[test]
fn t3_f10_f12_f13_retry_contrast_scan_line_on_tinted_and_overlapping_scan() {
    let w = e2e_common::worker();
    let (doc, separable, _) = e2e_common::overlapping_scan_lines_doc(&w);

    let ocr_src = w.ocr_pages(doc.id, doc.revision).unwrap().source;
    let doc = w
        .commit_searchable(
            doc.id,
            ocr_src,
            vec![OcrPageResult {
                page: 0,
                lines: separable.clone(),
            }],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();

    let edit_src = w.scan_edit_pages(doc.id, doc.revision).unwrap().source;
    let targets = w
        .prepare_scan_lines(
            doc.id,
            edit_src,
            0,
            separable,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert_eq!(targets.len(), 2);
    assert!(targets.iter().all(|t| t.info().reason.is_none()));
    assert!(targets.iter().all(|t| t.info().paper == Some(TINTED_PAPER)));
    assert!(targets[0].info().rect.y + targets[0].info().rect.h <= targets[1].info().rect.y);

    // Fetch crop and simulate dual-pass contrast threshold retry.
    let crop = w.scan_line_crop(doc.id, targets[0].clone()).unwrap();
    let thresholded = RgbImage::from_fn(crop.width(), crop.height(), |x, y| {
        let [r, g, b] = crop.get_pixel(x, y).0;
        let luma = (3 * u32::from(r) + 6 * u32::from(g) + u32::from(b)) / 10;
        if luma < 140 {
            Rgb([255, 255, 255])
        } else {
            Rgb([0, 0, 0])
        }
    });
    assert!(thresholded.pixels().any(|p| p.0 == [255, 255, 255]));
    assert!(thresholded.pixels().any(|p| p.0 == [0, 0, 0]));

    let before_2x = e2e_common::render_full_page(&w, doc.id, 0, 2.0);
    let patch_rect = targets[0].info().rect;
    let font_pt = (targets[0].info().size_pt * 0.85).clamp(6.0, 11.0);
    w.commit_scan_line(
        doc.id,
        targets[0].clone(),
        e2e_common::para_doc_styled("Retried 0901", "Noto Sans", font_pt),
        None,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();

    let after_2x = e2e_common::render_full_page(&w, doc.id, 0, 2.0);
    e2e_common::assert_same_outside(&before_2x, &after_2x, 2.0, &[patch_rect], 2.0);

    assert!(w.search(doc.id, "Line A".into()).unwrap().is_empty());
    assert_eq!(w.search(doc.id, "Line B".into()).unwrap().len(), 1);
    assert_eq!(w.search(doc.id, "Retried 0901".into()).unwrap().len(), 1);

    w.close(doc.id).unwrap();
}

// ============================================================================
// 8. F6 x F12 x F14: Annotation protection, page_revisions & source_builds
// ============================================================================

#[test]
fn t3_f6_f12_f14_annotation_protection_page_revisions_and_source_builds() {
    let w = e2e_common::worker();
    let doc = e2e_common::scan_doc_with_paper(&w, 240.0, 300.0, 480, 600, 2, TINTED_PAPER);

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
        .unwrap()
        .info;
    assert_page_revisions_isolated(&doc, &noted, &[0]);

    let edit_src = w.scan_edit_pages(noted.id, noted.revision).unwrap().source;
    let test_lines = vec![
        e2e_common::ocr_line("Under note 0417", 0.27, 0.32),
        e2e_common::ocr_line("Below popup 1200", 0.72, 0.77),
    ];
    let targets = w
        .prepare_scan_lines(
            noted.id,
            edit_src,
            0,
            test_lines,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert_eq!(
        targets[0].info().reason.as_deref(),
        Some("This line overlaps other page content.")
    );
    assert_eq!(targets[1].info().reason, None);
    assert_eq!(targets[1].info().paper, Some(TINTED_PAPER));

    // Make page 1 searchable -> ocr_pages[1] becomes false, scan_edit_pages[1] stays true.
    let ocr_src = w.ocr_pages(noted.id, noted.revision).unwrap().source;
    let committed = w
        .commit_searchable(
            noted.id,
            ocr_src,
            vec![OcrPageResult {
                page: 1,
                lines: vec![e2e_common::ocr_line("Searchable P1", 0.27, 0.32)],
            }],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();

    let ocr_after = w.ocr_pages(committed.id, committed.revision).unwrap();
    let edit_after = w.scan_edit_pages(committed.id, committed.revision).unwrap();
    assert!(!ocr_after.pages[1].eligible);
    assert!(edit_after.pages[1].eligible);

    let builds_before = w.source_builds(committed.id).unwrap();
    let blocks_p1 = w.text_blocks(committed.id, 1).unwrap();
    let _tables_p1 = w.text_tables(committed.id, 1).unwrap();
    let blocks_p1_again = w.text_blocks(committed.id, 1).unwrap();
    assert_eq!(blocks_p1, blocks_p1_again);
    assert_eq!(blocks_p1.len(), 1);
    assert!(blocks_p1[0].reasons.contains(&ComplexReason::InvisibleText));
    assert!(blocks_p1[0].scan_patch.is_some());
    assert!(!blocks_p1[0].editable);
    assert!(
        w.source_builds(committed.id).unwrap() <= builds_before + 1,
        "repeated text_blocks/text_tables should reuse source snapshot"
    );

    w.close(committed.id).unwrap();
}

// ============================================================================
// 9. F2 x F6 x F14: Native text/tables cache, page_revisions & overprint
// ============================================================================

#[test]
fn t3_f2_f6_f14_native_text_tables_edit_cache_invalidation_and_overprint() {
    let w = e2e_common::worker();
    let (_dir, tb_path) = e2e_common::copy_to_temp("text_blocks.pdf", "t3_tb.pdf");
    let doc = w.open(tb_path, None).unwrap();
    assert_eq!(w.source_builds(doc.id).unwrap(), 0);

    let blocks_p0 = w.text_blocks(doc.id, 0).unwrap();
    let tables_p0 = w.text_tables(doc.id, 0).unwrap();
    let _blocks_p1 = w.text_blocks(doc.id, 1).unwrap();
    assert_eq!(w.source_builds(doc.id).unwrap(), 1);
    assert_eq!(tables_p0.len(), 1);
    assert_eq!((tables_p0[0].rows, tables_p0[0].cols), (3, 3));
    for cell in &tables_p0[0].cells {
        assert!(blocks_p0.iter().any(|b| b.id == cell.block && b.editable));
    }

    let p0_before = e2e_common::render_full_page(&w, doc.id, 0, 1.0);
    let p1_before = e2e_common::render_full_page(&w, doc.id, 1, 1.0);
    let report = blocks_p0
        .iter()
        .find(|b| block_text(b).contains("Quarterly Report"))
        .unwrap();

    let edited = w
        .edit_text_block(
            doc.id,
            0,
            report.id,
            report.revision,
            e2e_common::para_doc("Annual Review"),
        )
        .unwrap()
        .info;
    assert_page_revisions_isolated(&doc, &edited, &[0]);
    assert_ne!(
        e2e_common::render_full_page(&w, edited.id, 0, 1.0),
        p0_before
    );
    assert_eq!(
        e2e_common::render_full_page(&w, edited.id, 1, 1.0),
        p1_before
    );
    assert!(!w
        .search(edited.id, "Annual Review".into())
        .unwrap()
        .is_empty());
    assert!(w
        .search(edited.id, "Quarterly Report".into())
        .unwrap()
        .is_empty());
    w.close(edited.id).unwrap();

    // Overprinted text must be flagged DuplicatedText, non-editable, and refused.
    let dir2 = TempDir::new().unwrap();
    let dup_path =
        e2e_common::overprinted_native_pdf(dir2.path(), "dup.pdf", "Overprint 0417", 0.5);
    let dup_doc = w.open(dup_path, None).unwrap();
    let dup_blocks = w.text_blocks(dup_doc.id, 0).unwrap();
    assert_eq!(dup_blocks.len(), 1);
    assert!(dup_blocks[0]
        .reasons
        .contains(&ComplexReason::DuplicatedText));
    assert!(!dup_blocks[0].editable);

    assert!(matches!(
        w.edit_text_block(
            dup_doc.id,
            0,
            dup_blocks[0].id,
            dup_doc.revision,
            e2e_common::para_doc("Overwrite"),
        ),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        w.replace_text_block(
            dup_doc.id,
            0,
            dup_doc.revision,
            dup_blocks[0].id,
            "Overwrite".into(),
        ),
        Err(CoreError::InvalidRequest(_))
    ));
    assert_eq!(w.info(dup_doc.id).unwrap().revision, dup_doc.revision);
    w.close(dup_doc.id).unwrap();
}

// ============================================================================
// 10. F7 x F13 x F15: Failing inpaint helper & cancelled commit keep worker healthy
// ============================================================================

#[cfg(unix)]
#[test]
fn t3_f7_f13_f15_failing_inpaint_and_cancelled_commit_preserve_worker_health() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();

    let (fail_exit, model1) =
        e2e_common::synthetic_failing_inpaint_helper(dir.path(), "fail_exit2.sh", 2, 1_920_000);
    let (fail_short, model2) =
        e2e_common::synthetic_failing_inpaint_helper(dir.path(), "short_out.sh", 0, 1024);
    let (doc, lines) = e2e_common::tinted_multiline_scan(&w, [238, 226, 180], true);
    let edit_src = w.scan_edit_pages(doc.id, doc.revision).unwrap().source;
    let target = w
        .prepare_scan_lines(
            doc.id,
            edit_src,
            0,
            vec![lines[0].clone()],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap()
        .remove(0);

    assert!(matches!(
        w.reconstruct_scan_line(
            doc.id,
            target.clone(),
            fail_exit,
            model1,
            Arc::new(AtomicBool::new(false)),
        ),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        w.reconstruct_scan_line(
            doc.id,
            target,
            fail_short,
            model2,
            Arc::new(AtomicBool::new(false)),
        ),
        Err(CoreError::InvalidRequest(_))
    ));
    let info_after_fail = w.info(doc.id).unwrap();
    assert_eq!(info_after_fail.revision, doc.revision);
    assert_eq!(
        e2e_common::page_revisions(&info_after_fail),
        e2e_common::page_revisions(&doc)
    );
    w.close(doc.id).unwrap();

    // Cancelled commit_searchable leaves scan eligible and worker healthy.
    let clean_scan = e2e_common::low_dpi_scan_doc(&w, 2);
    let ocr_src = w
        .ocr_pages(clean_scan.id, clean_scan.revision)
        .unwrap()
        .source;
    assert!(matches!(
        w.commit_searchable(
            clean_scan.id,
            ocr_src,
            vec![OcrPageResult {
                page: 0,
                lines: vec![e2e_common::ocr_line("Cancelled 0417", 0.25, 0.30)],
            }],
            Arc::new(AtomicBool::new(true)),
        ),
        Err(CoreError::Cancelled)
    ));
    let still_eligible = w.ocr_pages(clean_scan.id, clean_scan.revision).unwrap();
    assert!(still_eligible.pages.iter().all(|p| p.eligible));
    w.close(clean_scan.id).unwrap();

    // Worker immediately serves fresh renders, text_blocks, and search.
    let healthy = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    let tile_png = w
        .render_tile(tile(healthy.id, 0, 1.0, 0, 0, 256, 256))
        .unwrap();
    assert_eq!(e2e_common::png_dims(&tile_png), (256, 256));
    assert!(!w.text_blocks(healthy.id, 0).unwrap().is_empty());
    assert_eq!(w.search(healthy.id, "alpha".into()).unwrap().len(), 2);
    w.close(healthy.id).unwrap();
}

// ============================================================================
// 11. F1 x F14 x F15: Corrupt, encrypted, owner-only & save_as recovery
// ============================================================================

#[test]
fn t3_f1_f14_f15_encrypted_owner_only_and_corrupt_files_degrade_cleanly() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();

    for bad in ["not_a_pdf.pdf", "truncated.pdf"] {
        assert!(matches!(
            w.open(e2e_common::fixture(bad), None),
            Err(CoreError::InvalidPdf(_))
        ));
    }
    assert!(matches!(
        w.open(e2e_common::fixture("encrypted.pdf"), None),
        Err(CoreError::PasswordRequired)
    ));
    assert!(matches!(
        w.open(e2e_common::fixture("encrypted.pdf"), Some("wrong".into())),
        Err(CoreError::WrongPassword)
    ));

    let enc = w
        .open(e2e_common::fixture("encrypted.pdf"), Some("secret".into()))
        .unwrap();
    assert!(enc.encrypted);
    assert!(!w.text_blocks(enc.id, 0).unwrap().is_empty());
    let _ = w.text_tables(enc.id, 0).unwrap();
    let enc_ocr = w.ocr_pages(enc.id, enc.revision).unwrap();
    let enc_edit = w.scan_edit_pages(enc.id, enc.revision).unwrap();
    assert_eq!(enc_ocr.pages.len(), enc.pages.len());
    assert_eq!(enc_edit.pages.len(), enc.pages.len());
    let enc_tile = w.render_tile(tile(enc.id, 0, 1.0, 0, 0, 300, 300)).unwrap();
    assert_eq!(e2e_common::png_dims(&enc_tile), (300, 300));
    assert!(!w.search(enc.id, "alpha".into()).unwrap().is_empty());

    let enc_saved = dir.path().join("enc_saved.pdf");
    let outcome = w.save_as(enc.id, enc_saved.clone()).unwrap();
    assert!(!outcome.encryption_dropped);
    w.close(enc.id).unwrap();

    // Reopening saved encrypted file without password still requires password.
    assert!(matches!(
        w.open(enc_saved.clone(), None),
        Err(CoreError::PasswordRequired)
    ));
    let enc_reopened = w.open(enc_saved, Some("secret".into())).unwrap();
    assert!(!w
        .search(enc_reopened.id, "alpha".into())
        .unwrap()
        .is_empty());
    w.close(enc_reopened.id).unwrap();

    let owner = w.open(e2e_common::fixture("owner_only.pdf"), None).unwrap();
    assert!(owner.encrypted);
    assert!(!w.text_blocks(owner.id, 0).unwrap().is_empty());
    let _ = w.text_tables(owner.id, 0).unwrap();
    assert_eq!(
        w.ocr_pages(owner.id, owner.revision).unwrap().pages.len(),
        owner.pages.len()
    );
    assert_eq!(
        w.scan_edit_pages(owner.id, owner.revision)
            .unwrap()
            .pages
            .len(),
        owner.pages.len()
    );
    let owner_tile = w
        .render_tile(tile(owner.id, 0, 1.0, 0, 0, 256, 256))
        .unwrap();
    assert_eq!(e2e_common::png_dims(&owner_tile), (256, 256));
    w.close(owner.id).unwrap();
}

// ============================================================================
// 12. F11 x F14 x F15: Mixed PDF Markdown & DOCX export with/without OCR
// ============================================================================

#[test]
fn t3_f11_f14_f15_mixed_pdf_markdown_and_docx_export_without_vision() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let path = e2e_common::mixed_document_pdf(&w, dir.path(), "mixed_export.pdf");
    let doc = w.open(path, None).unwrap();
    assert_eq!(doc.pages.len(), 3);

    // Without Vision OCR: native pages extract text, scan page 1 degrades gracefully to image link.
    let md_no_ocr = w
        .prepare_markdown(doc.id, doc.revision, vec![0, 1, 2])
        .unwrap();
    assert!(md_no_ocr.contains("Mixed page zero native text"));
    assert!(md_no_ocr.contains("![Image 1](pdf-editor-assets/image-1.png)"));
    assert!(md_no_ocr.contains("Mixed page two rotated text"));
    assert_eq!(w.info(doc.id).unwrap().revision, doc.revision);

    let md_dest = dir.path().join("mixed.md");
    w.export_conversion(
        doc.id,
        doc.revision,
        vec![0, 1, 2],
        ConversionFormat::Markdown,
        md_dest.clone(),
        None,
    )
    .unwrap();
    let written_md = std::fs::read_to_string(&md_dest).unwrap();
    let img_tag = "![Image 1](";
    let start = written_md.find(img_tag).expect("image link in exported md");
    let rest = &written_md[start + img_tag.len()..];
    let end = rest.find(')').expect("closing paren");
    let asset_rel = &rest[..end];
    assert!(
        dir.path().join(asset_rel).exists(),
        "missing asset {asset_rel}"
    );

    let docx_dest = dir.path().join("mixed.docx");
    w.export_conversion(
        doc.id,
        doc.revision,
        vec![0, 1, 2],
        ConversionFormat::Docx,
        docx_dest.clone(),
        None,
    )
    .unwrap();
    let mut archive = zip::ZipArchive::new(std::fs::File::open(&docx_dest).unwrap()).unwrap();
    let mut xml = String::new();
    archive
        .by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    assert!(xml.contains("Mixed page zero native text"));
    assert!(xml.contains("Mixed page two rotated text"));

    // Providing OCR lines for page 1 enriches Markdown without mutating doc.revision.
    let md_with_ocr = w
        .prepare_markdown_with_ocr(
            doc.id,
            doc.revision,
            vec![0, 1, 2],
            vec![OcrPageResult {
                page: 1,
                lines: vec![e2e_common::ocr_line(
                    "Scanned Invoice Line 0417",
                    0.25,
                    0.30,
                )],
            }],
        )
        .unwrap();
    assert!(md_with_ocr.contains("Scanned Invoice Line 0417"));
    assert!(md_with_ocr.contains("Mixed page zero native text"));
    assert_eq!(w.info(doc.id).unwrap().revision, doc.revision);

    w.close(doc.id).unwrap();
}
