mod e2e_common;

use std::io::Cursor;
use std::sync::{
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    Arc, Mutex, MutexGuard, OnceLock,
};
use std::time::{Duration, Instant};

use e2e_common::BenchStats;
use image::{ExtendedColorType, ImageEncoder, Rgb, RgbImage};
use lopdf::Document;
use pdf_core::{CoreError, DocWorker, TileRequest};
use png::{Compression, Filter};
use serde_json::json;
use tempfile::TempDir;

/// Process-wide serialization lock so `cargo test -p pdf-core --test e2e_r1_bench -- --ignored --nocapture`
/// (even without `--test-threads=1`) executes each benchmark cleanly without 6-way contention on `OnceLock<DocWorker>`.
static BENCH_SERIAL_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn lock_bench() -> MutexGuard<'static, ()> {
    BENCH_SERIAL_LOCK
        .get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

#[test]
#[ignore = "benchmark: run with --ignored --nocapture"]
fn bench_r1_cold_vs_warm_multi_tile_render() {
    let _bench_guard = lock_bench();
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();

    // Untimed setup: 8.4 MP 300-DPI scan + 10-page vector/text PDF + warmup doc
    let (_scan_dir, _scan_path, scan) =
        e2e_common::make_scanned_pdf(&w, 1, 612.0, 792.0, 2550, 3300, [242, 238, 228]);
    let pdf = e2e_common::make_lopdf_mixed_pdf(dir.path(), "bench_10p.pdf", 10, false);
    let vec_doc = w.open(pdf, None).unwrap();

    // Explicit untimed warmup pass on a scratch doc to initialize PDFium internal state/fonts
    let warm_doc = w.new_document(612.0, 792.0, 1).unwrap();
    let _ = w
        .render_tile(TileRequest {
            doc: warm_doc.id,
            page: 0,
            scale: 1.0,
            x: 0,
            y: 0,
            w: 256,
            h: 256,
        })
        .unwrap();
    w.close(warm_doc.id).unwrap();

    // 1. 8.4 MP scan multi-tile grid: cold pass + 5 timed warm passes (pure render+encode, no PNG decode inside timer)
    let mut scan_cold_ms = 0.0;
    let mut scan_warm_durations = Vec::with_capacity(5);
    for round in 0..6 {
        let mut tiles_out = Vec::with_capacity(12);
        let start = Instant::now();
        for gy in 0..4u32 {
            for gx in 0..3u32 {
                let x = gx * 512;
                let y = gy * 512;
                if x < 1224 && y < 1584 {
                    let png = w
                        .render_tile(TileRequest {
                            doc: scan.id,
                            page: 0,
                            scale: 2.0,
                            x,
                            y,
                            w: 512,
                            h: 512,
                        })
                        .unwrap();
                    tiles_out.push((png, 512.min(1224 - x), 512.min(1584 - y)));
                }
            }
        }
        let elapsed = start.elapsed();
        for (png, expected_w, expected_h) in &tiles_out {
            assert!(e2e_common::is_png_bytes(png));
            if round == 0 {
                assert_eq!(e2e_common::png_dims(png), (*expected_w, *expected_h));
            }
        }
        if round == 0 {
            scan_cold_ms = ms(elapsed);
        } else {
            scan_warm_durations.push(elapsed);
        }
    }
    w.close(scan.id).unwrap();
    let scan_warm_stats = BenchStats::from_durations(&scan_warm_durations);

    // 2. 10-page dense text + vector PDF: cold pass + 5 timed warm passes
    let mut vec_cold_ms = 0.0;
    let mut vec_warm_durations = Vec::with_capacity(5);
    for round in 0..6 {
        let mut tiles_out = Vec::with_capacity(9);
        let start = Instant::now();
        for gy in 0..3u32 {
            for gx in 0..3u32 {
                let x = gx * 512;
                let y = gy * 512;
                let png = w
                    .render_tile(TileRequest {
                        doc: vec_doc.id,
                        page: 0,
                        scale: 2.0,
                        x,
                        y,
                        w: 512,
                        h: 512,
                    })
                    .unwrap();
                tiles_out.push((png, 512.min(1224 - x), 512.min(1584 - y)));
            }
        }
        let elapsed = start.elapsed();
        for (png, expected_w, expected_h) in &tiles_out {
            assert!(e2e_common::is_png_bytes(png));
            if round == 0 {
                assert_eq!(e2e_common::png_dims(png), (*expected_w, *expected_h));
            }
        }
        if round == 0 {
            vec_cold_ms = ms(elapsed);
        } else {
            vec_warm_durations.push(elapsed);
        }
    }
    w.close(vec_doc.id).unwrap();
    let vec_warm_stats = BenchStats::from_durations(&vec_warm_durations);

    println!(
        "[bench_r1_cold_vs_warm_multi_tile_render] profile={} scan_cold={scan_cold_ms:.2}ms {} | vector_cold={vec_cold_ms:.2}ms {}",
        BenchStats::build_profile(),
        scan_warm_stats.format_summary("scan_warm"),
        vec_warm_stats.format_summary("vector_warm"),
    );
    let payload = json!({
        "bench": "cold_vs_warm_multi_tile_render",
        "profile": BenchStats::build_profile(),
        "scan_cold_ms": scan_cold_ms,
        "scan_warm": scan_warm_stats.to_json(),
        "vector_cold_ms": vec_cold_ms,
        "vector_warm": vec_warm_stats.to_json(),
    });
    println!("E2E_BENCH_R1_JSON={payload}");
}

#[test]
#[ignore = "benchmark: run with --ignored --nocapture"]
fn bench_r1_20_page_thumbnail_burst() {
    let _bench_guard = lock_bench();
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();

    // Untimed setup
    let pdf20 = e2e_common::make_lopdf_mixed_pdf(dir.path(), "bench_20p.pdf", 20, false);
    let pdf50 = e2e_common::make_lopdf_mixed_pdf(dir.path(), "bench_50p.pdf", 50, false);
    let doc20 = w.open(pdf20, None).unwrap();
    let doc50 = w.open(pdf50, None).unwrap();

    // Untimed warmup on a scratch document
    let warm = w.new_document(612.0, 792.0, 1).unwrap();
    let _ = w.render_thumbnail(warm.id, 0, 160).unwrap();
    w.close(warm.id).unwrap();

    // 20-page burst: cold + 5 warm passes (render_thumbnail only; PNG decode verification outside timers)
    let mut cold20_out = Vec::with_capacity(20);
    let cold20_start = Instant::now();
    for p in 0..20u32 {
        cold20_out.push(w.render_thumbnail(doc20.id, p, 160).unwrap());
    }
    let cold20_ms = ms(cold20_start.elapsed());
    for png in &cold20_out {
        assert_eq!(e2e_common::png_dims(png), (124, 160));
    }

    let mut warm20_durations = Vec::with_capacity(5);
    for _ in 0..5 {
        let mut out = Vec::with_capacity(20);
        let start = Instant::now();
        for p in 0..20u32 {
            out.push(w.render_thumbnail(doc20.id, p, 160).unwrap());
        }
        warm20_durations.push(start.elapsed());
        for png in &out {
            assert!(e2e_common::is_png_bytes(png));
        }
    }
    w.close(doc20.id).unwrap();
    let warm20_stats = BenchStats::from_durations(&warm20_durations);

    // 50-page burst: cold + 5 warm passes
    let mut cold50_out = Vec::with_capacity(50);
    let cold50_start = Instant::now();
    for p in 0..50u32 {
        cold50_out.push(w.render_thumbnail(doc50.id, p, 160).unwrap());
    }
    let cold50_ms = ms(cold50_start.elapsed());
    for png in &cold50_out {
        assert_eq!(e2e_common::png_dims(png), (124, 160));
    }

    let mut warm50_durations = Vec::with_capacity(5);
    for _ in 0..5 {
        let mut out = Vec::with_capacity(50);
        let start = Instant::now();
        for p in 0..50u32 {
            out.push(w.render_thumbnail(doc50.id, p, 160).unwrap());
        }
        warm50_durations.push(start.elapsed());
        for png in &out {
            assert!(e2e_common::is_png_bytes(png));
        }
    }
    w.close(doc50.id).unwrap();
    let warm50_stats = BenchStats::from_durations(&warm50_durations);

    println!(
        "[bench_r1_20_page_thumbnail_burst] profile={} p20_cold={cold20_ms:.2}ms {} | p50_cold={cold50_ms:.2}ms {}",
        BenchStats::build_profile(),
        warm20_stats.format_summary("p20_warm"),
        warm50_stats.format_summary("p50_warm"),
    );
    let payload = json!({
        "bench": "20_page_thumbnail_burst",
        "profile": BenchStats::build_profile(),
        "p20_cold_ms": cold20_ms,
        "p20_warm": warm20_stats.to_json(),
        "p20_warm_ms_per_page": warm20_stats.median_ms / 20.0,
        "p50_cold_ms": cold50_ms,
        "p50_warm": warm50_stats.to_json(),
        "p50_warm_ms_per_page": warm50_stats.median_ms / 50.0,
    });
    println!("E2E_BENCH_R1_JSON={payload}");
}

#[test]
#[ignore = "benchmark: run with --ignored --nocapture"]
fn bench_r1_rapid_zoom_sequence() {
    let _bench_guard = lock_bench();
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let pdf = e2e_common::make_lopdf_mixed_pdf(dir.path(), "bench_zoom.pdf", 2, false);
    let doc = w.open(pdf, None).unwrap();

    // Untimed warmup pass on page 1
    let _ = w
        .render_tile(TileRequest {
            doc: doc.id,
            page: 1,
            scale: 1.0,
            x: 0,
            y: 0,
            w: 512,
            h: 512,
        })
        .unwrap();

    // 1. Rapid zoom sequence: 0.5 -> 1.0 -> 1.5 -> 2.0 -> 4.0 -> 1.0 (verify PNG dims outside timer)
    let zoom_levels = [0.5_f32, 1.0, 1.5, 2.0, 4.0, 1.0];
    let mut seq_durations = Vec::with_capacity(5);
    for round in 0..5 {
        let mut out = Vec::with_capacity(zoom_levels.len());
        let start = Instant::now();
        for &scale in &zoom_levels {
            let max_w = (612.0 * scale).ceil() as u32;
            let max_h = (792.0 * scale).ceil() as u32;
            let req_w = 512.min(max_w);
            let req_h = 512.min(max_h);
            let png = w
                .render_tile(TileRequest {
                    doc: doc.id,
                    page: 0,
                    scale,
                    x: 0,
                    y: 0,
                    w: req_w,
                    h: req_h,
                })
                .unwrap();
            out.push((png, req_w, req_h));
        }
        seq_durations.push(start.elapsed());
        for (png, req_w, req_h) in &out {
            assert!(e2e_common::is_png_bytes(png));
            if round == 0 {
                assert_eq!(e2e_common::png_dims(png), (*req_w, *req_h));
            }
        }
    }
    let seq_stats = BenchStats::from_durations(&seq_durations);

    // 2. High-zoom 8.0x clipped fallback 4x4 grid (> 16 MP)
    // Untimed warmup at 8.0x on page 1
    let _ = w
        .render_tile(TileRequest {
            doc: doc.id,
            page: 1,
            scale: 8.0,
            x: 0,
            y: 0,
            w: 512,
            h: 512,
        })
        .unwrap();

    let mut clipped_durations = Vec::with_capacity(5);
    for round in 0..5 {
        let mut out = Vec::with_capacity(16);
        let start = Instant::now();
        for gy in 0..4u32 {
            for gx in 0..4u32 {
                let png = w
                    .render_tile(TileRequest {
                        doc: doc.id,
                        page: 0,
                        scale: 8.0,
                        x: gx * 512,
                        y: gy * 512,
                        w: 512,
                        h: 512,
                    })
                    .unwrap();
                out.push(png);
            }
        }
        clipped_durations.push(start.elapsed());
        for png in &out {
            assert!(e2e_common::is_png_bytes(png));
            if round == 0 {
                assert_eq!(e2e_common::png_dims(png), (512, 512));
            }
        }
    }
    w.close(doc.id).unwrap();
    let clipped_stats = BenchStats::from_durations(&clipped_durations);

    println!(
        "[bench_r1_rapid_zoom_sequence] profile={} {} | {}",
        BenchStats::build_profile(),
        seq_stats.format_summary("zoom_seq"),
        clipped_stats.format_summary("high_zoom_8x_16tiles"),
    );
    let payload = json!({
        "bench": "rapid_zoom_sequence",
        "profile": BenchStats::build_profile(),
        "zoom_levels": zoom_levels,
        "zoom_sequence": seq_stats.to_json(),
        "high_zoom_8x_16tiles": clipped_stats.to_json(),
    });
    println!("E2E_BENCH_R1_JSON={payload}");
}

#[cfg(unix)]
#[test]
#[ignore = "benchmark: run with --ignored --nocapture"]
fn bench_r1_reconstruct_scan_line_concurrent_tile_latency() {
    let _bench_guard = lock_bench();
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let (helper, model, started, proceed) =
        e2e_common::make_gated_inpaint_helper(dir.path(), "bench");
    let (doc, lines) = e2e_common::tinted_multiline_scan(&w, [238, 226, 180], true);
    let source = w.scan_edit_pages(doc.id, doc.revision).unwrap().source;
    let target = w
        .prepare_scan_lines(
            doc.id,
            source,
            0,
            vec![lines[0].clone()],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap()
        .remove(0);

    // Explicit untimed warmup render
    let _ = w
        .render_tile(TileRequest {
            doc: doc.id,
            page: 0,
            scale: 1.0,
            x: 0,
            y: 0,
            w: 240,
            h: 300,
        })
        .unwrap();

    let recon_done = Arc::new(AtomicBool::new(false));
    let (reconstruct_total_ms, tile_durations) = std::thread::scope(|s| {
        let wc = w.clone();
        let id = doc.id;
        let t_clone = target.clone();
        let done_flag = Arc::clone(&recon_done);
        let recon_handle = s.spawn(move || {
            let start = Instant::now();
            let png = wc
                .reconstruct_scan_line(id, t_clone, helper, model, Arc::new(AtomicBool::new(false)))
                .unwrap();
            done_flag.store(true, Ordering::SeqCst);
            assert!(e2e_common::is_png_bytes(&png));
            ms(start.elapsed())
        });

        // Wait until PrepareReconstructScanLine has completed on pdfium-worker and the
        // external inpaint subprocess has genuinely started, preventing tile #1 queue races.
        let deadline = Instant::now() + Duration::from_secs(5);
        while !started.exists() {
            assert!(Instant::now() < deadline, "gated helper never started");
            std::thread::sleep(Duration::from_millis(2));
        }

        let mut lats = Vec::with_capacity(10);
        for _ in 0..10 {
            let start = Instant::now();
            let png = w
                .render_tile(TileRequest {
                    doc: doc.id,
                    page: 0,
                    scale: 1.0,
                    x: 0,
                    y: 0,
                    w: 240,
                    h: 300,
                })
                .unwrap();
            lats.push(start.elapsed());
            assert_eq!(e2e_common::png_dims(&png), (240, 300));
        }
        assert!(
            !recon_done.load(Ordering::SeqCst),
            "reconstruct_scan_line should still be gated while tiles completed"
        );
        std::fs::write(&proceed, b"go").unwrap();
        let total = recon_handle.join().unwrap();
        (total, lats)
    });
    w.close(doc.id).unwrap();

    let tile_stats = BenchStats::from_durations(&tile_durations);
    println!(
        "[bench_r1_reconstruct_scan_line_concurrent_tile_latency] profile={} reconstruct_total={reconstruct_total_ms:.2}ms {}",
        BenchStats::build_profile(),
        tile_stats.format_summary("concurrent_tile"),
    );
    let payload = json!({
        "bench": "reconstruct_scan_line_concurrent_tile_latency",
        "profile": BenchStats::build_profile(),
        "reconstruct_total_ms": reconstruct_total_ms,
        "concurrent_tile": tile_stats.to_json(),
    });
    println!("E2E_BENCH_R1_JSON={payload}");
}

#[test]
#[ignore = "benchmark: run with --ignored --nocapture"]
fn bench_r1_priority_and_stale_gen_cancellation() {
    let _bench_guard = lock_bench();
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let pdf = e2e_common::make_lopdf_mixed_pdf(dir.path(), "bench_prio.pdf", 10, false);
    let doc = w.open(pdf, None).unwrap();

    // Warm up on a scratch document (different doc/page/scale from timed visible_under_bg tiles)
    // so PRIORITY_VISIBLE preemption always measures genuine cold rasterization rather than a PageRasterCache hit.
    let warm_doc = w.new_document(612.0, 792.0, 1).unwrap();
    let _ = w
        .render_tile_raw_with_priority(
            TileRequest {
                doc: warm_doc.id,
                page: 0,
                scale: 0.75,
                x: 0,
                y: 0,
                w: 256,
                h: 256,
            },
            DocWorker::PRIORITY_VISIBLE,
            None,
        )
        .unwrap();
    w.close(warm_doc.id).unwrap();

    let heavy_doc = e2e_common::scan_doc_with_dims(&w, 612.0, 792.0, 1275, 1650, 4);

    let mut visible_under_bg_durations = Vec::with_capacity(5);
    let mut stale_cancel_durations = Vec::with_capacity(5);
    let mut in_queue_cancel_durations = Vec::with_capacity(5);
    let mut in_queue_cancelled_total = 0usize;

    for round in 0..5u64 {
        let gen_atom = Arc::new(AtomicU64::new(round + 1));
        let cur_gen = round + 1;
        // Distinct page and scale per round guarantees PageRasterCache miss for visible_under_bg.
        let vis_page = (round % 10) as u32;
        let vis_scale = 1.1 + 0.1 * (round as f32);
        let bg_scale = 2.0 + 0.1 * (round as f32);

        // Queue 16 background tiles alongside a cold PRIORITY_VISIBLE tile
        let vis_dur = std::thread::scope(|s| {
            let bg_entered = Arc::new(AtomicUsize::new(0));
            let mut bg_handles = Vec::with_capacity(16);
            for i in 0..16u32 {
                let wc = w.clone();
                let ga = Arc::clone(&gen_atom);
                let entered = Arc::clone(&bg_entered);
                let target_doc = if i < 4 { heavy_doc.id } else { doc.id };
                let target_page = if i < 4 { i } else { i % 10 };
                bg_handles.push(s.spawn(move || {
                    entered.fetch_add(1, Ordering::Release);
                    let _ = wc.render_tile_raw_with_priority(
                        TileRequest {
                            doc: target_doc,
                            page: target_page,
                            scale: bg_scale,
                            x: 0,
                            y: 0,
                            w: 512,
                            h: 512,
                        },
                        DocWorker::PRIORITY_BACKGROUND,
                        Some((ga, cur_gen)),
                    );
                }));
            }
            let deadline = Instant::now() + Duration::from_secs(5);
            while bg_entered.load(Ordering::Acquire) < 16 {
                assert!(Instant::now() < deadline);
                std::thread::yield_now();
            }
            std::thread::sleep(Duration::from_millis(2));
            let t_vis = Instant::now();
            let raw = w
                .render_tile_raw_with_priority(
                    TileRequest {
                        doc: doc.id,
                        page: vis_page,
                        scale: vis_scale,
                        x: 0,
                        y: 0,
                        w: 512,
                        h: 512,
                    },
                    DocWorker::PRIORITY_VISIBLE,
                    Some((Arc::clone(&gen_atom), cur_gen)),
                )
                .unwrap();
            let elapsed = t_vis.elapsed();
            assert_eq!((raw.width, raw.height), (512, 512));
            for h in bg_handles {
                h.join().unwrap();
            }
            elapsed
        });
        visible_under_bg_durations.push(vis_dur);

        // Bump generation and measure 20 fast-path stale cancellations
        gen_atom.store(cur_gen + 1, Ordering::Release);
        let t_cancel = Instant::now();
        for i in 0..20u32 {
            let res = w.render_tile_raw_with_priority(
                TileRequest {
                    doc: doc.id,
                    page: i % 10,
                    scale: bg_scale,
                    x: 0,
                    y: 0,
                    w: 512,
                    h: 512,
                },
                DocWorker::PRIORITY_PREFETCH,
                Some((Arc::clone(&gen_atom), cur_gen)),
            );
            assert!(matches!(res, Err(CoreError::Cancelled)));
        }
        stale_cancel_durations.push(t_cancel.elapsed());

        // Exercise genuine in-queue stale-gen cancellation behind busy worker renders
        let queue_gen = Arc::new(AtomicU64::new(1));
        let (inq_dur, cancelled_in_round) = std::thread::scope(|s| {
            let bg_entered = Arc::new(AtomicUsize::new(0));
            let mut bg_handles = Vec::with_capacity(4);
            for p in 0..4u32 {
                let wc = w.clone();
                let hid = heavy_doc.id;
                let entered = Arc::clone(&bg_entered);
                bg_handles.push(s.spawn(move || {
                    entered.fetch_add(1, Ordering::Release);
                    if p == 0 {
                        let _ = wc.render_tile_raw_with_priority(
                            TileRequest {
                                doc: hid,
                                page: p,
                                scale: 4.0 + 0.1 * (round as f32),
                                x: 0,
                                y: 0,
                                w: 1024,
                                h: 1024,
                            },
                            DocWorker::PRIORITY_BACKGROUND,
                            None,
                        );
                    } else {
                        let _ = wc.render_thumbnail_raw_with_priority(
                            hid,
                            p,
                            1024,
                            DocWorker::PRIORITY_THUMBNAIL,
                            None,
                        );
                    }
                }));
            }
            let deadline = Instant::now() + Duration::from_secs(5);
            while bg_entered.load(Ordering::Acquire) < 4 {
                assert!(Instant::now() < deadline);
                std::thread::yield_now();
            }
            std::thread::sleep(Duration::from_millis(5));

            let prefetch_entered = Arc::new(AtomicUsize::new(0));
            let mut prefetch_handles = Vec::with_capacity(6);
            for p in 0..6u32 {
                let wc = w.clone();
                let qg = Arc::clone(&queue_gen);
                let entered = Arc::clone(&prefetch_entered);
                let did = doc.id;
                prefetch_handles.push(s.spawn(move || {
                    entered.fetch_add(1, Ordering::Release);
                    wc.render_tile_raw_with_priority(
                        TileRequest {
                            doc: did,
                            page: p % 10,
                            scale: bg_scale,
                            x: 0,
                            y: 0,
                            w: 512,
                            h: 512,
                        },
                        DocWorker::PRIORITY_PREFETCH,
                        Some((qg, 1)),
                    )
                }));
            }
            while prefetch_entered.load(Ordering::Acquire) < 6 {
                assert!(Instant::now() < deadline);
                std::thread::yield_now();
            }
            std::thread::sleep(Duration::from_millis(5));

            let t_inq = Instant::now();
            queue_gen.store(2, Ordering::Release);
            let mut cancelled = 0usize;
            for h in prefetch_handles {
                match h.join().unwrap() {
                    Err(CoreError::Cancelled) => cancelled += 1,
                    Ok(_) => {}
                    Err(other) => panic!("unexpected error in in-queue cancel bench: {other:?}"),
                }
            }
            let elapsed = t_inq.elapsed();
            for h in bg_handles {
                h.join().unwrap();
            }
            (elapsed, cancelled)
        });
        assert!(
            cancelled_in_round >= 1,
            "round {round}: expected at least 1 queued PRIORITY_PREFETCH request cancelled"
        );
        in_queue_cancelled_total += cancelled_in_round;
        in_queue_cancel_durations.push(inq_dur);
    }
    w.close(heavy_doc.id).unwrap();
    w.close(doc.id).unwrap();

    let vis_stats = BenchStats::from_durations(&visible_under_bg_durations);
    let cancel_stats = BenchStats::from_durations(&stale_cancel_durations);
    let inq_stats = BenchStats::from_durations(&in_queue_cancel_durations);
    println!(
        "[bench_r1_priority_and_stale_gen_cancellation] profile={} {} | {} | {} (cancelled={in_queue_cancelled_total})",
        BenchStats::build_profile(),
        vis_stats.format_summary("visible_under_bg"),
        cancel_stats.format_summary("cancel_20_stale"),
        inq_stats.format_summary("in_queue_cancel"),
    );
    let payload = json!({
        "bench": "priority_and_stale_gen_cancellation",
        "profile": BenchStats::build_profile(),
        "visible_under_bg": vis_stats.to_json(),
        "cancel_20_stale": cancel_stats.to_json(),
        "in_queue_cancel": inq_stats.to_json(),
        "in_queue_cancelled_total": in_queue_cancelled_total,
    });
    println!("E2E_BENCH_R1_JSON={payload}");
}

#[test]
#[ignore = "benchmark: run with --ignored --nocapture"]
fn bench_r1_profile_save_open_render_throughput() {
    let _bench_guard = lock_bench();
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let src = e2e_common::make_lopdf_mixed_pdf(dir.path(), "bench_save_50p.pdf", 50, false);

    // Synthetic 2 MP RGB image for F1 png encode/decode profiling
    let img = RgbImage::from_fn(1600, 1200, |x, y| {
        Rgb([
            ((x * 3 + y) & 0xff) as u8,
            ((x ^ (y * 5)) & 0xff) as u8,
            ((y * 7) & 0xff) as u8,
        ])
    });

    // Explicit untimed warmup pass (lopdf + png + DocWorker)
    let warm_doc = w.open(src.clone(), None).unwrap();
    let _ = w.render_thumbnail(warm_doc.id, 0, 160).unwrap();
    w.close(warm_doc.id).unwrap();
    {
        let mut warm_png = Vec::new();
        let mut enc = png::Encoder::new(&mut warm_png, 1600, 1200);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fast);
        enc.set_filter(png::Filter::NoFilter);
        enc.write_header()
            .unwrap()
            .write_image_data(img.as_raw())
            .unwrap();
        let _ = image::load_from_memory(&warm_png).unwrap();
        let lopdf_doc = Document::load(&src).unwrap();
        let _ = lopdf_doc.get_pages().len();
    }

    let mut lopdf_durations = Vec::with_capacity(5);
    let mut png_encode_durations = Vec::with_capacity(5);
    let mut image_encode_durations = Vec::with_capacity(5);
    let mut png_decode_durations = Vec::with_capacity(5);
    let mut worker_durations = Vec::with_capacity(5);

    for iter in 0..5 {
        // 1. lopdf load + save roundtrip
        let lopdf_out = dir.path().join(format!("lopdf_out_{iter}.pdf"));
        let t_lopdf = Instant::now();
        let mut ldoc = Document::load(&src).unwrap();
        ldoc.save(&lopdf_out).unwrap();
        lopdf_durations.push(t_lopdf.elapsed());

        // 2a. png::Encoder (Fast/NoFilter) encode only
        let mut png_buf = Vec::new();
        let t_enc = Instant::now();
        {
            let mut enc = png::Encoder::new(&mut png_buf, 1600, 1200);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            enc.set_compression(Compression::Fast);
            enc.set_filter(Filter::NoFilter);
            let mut writer = enc.write_header().unwrap();
            writer.write_image_data(img.as_raw()).unwrap();
        }
        png_encode_durations.push(t_enc.elapsed());

        // 2b. image::codecs::png::PngEncoder (Fast/NoFilter) encode only
        let mut fast_check = Cursor::new(Vec::new());
        let t_img_enc = Instant::now();
        image::codecs::png::PngEncoder::new_with_quality(
            &mut fast_check,
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::NoFilter,
        )
        .write_image(img.as_raw(), 1600, 1200, ExtendedColorType::Rgb8)
        .unwrap();
        image_encode_durations.push(t_img_enc.elapsed());

        // 2c. PNG decode only (dimensions checked outside timer)
        let t_dec = Instant::now();
        let decoded = image::load_from_memory(&png_buf).unwrap().to_rgb8();
        png_decode_durations.push(t_dec.elapsed());
        assert_eq!(decoded.dimensions(), (1600, 1200));

        // 3. DocWorker open + edit + save_as + reopen + 5-page render (PNG dims verified outside timer)
        let worker_out = dir.path().join(format!("worker_out_{iter}.pdf"));
        let mut rendered_pages = Vec::with_capacity(5);
        let t_worker = Instant::now();
        let doc = w.open(src.clone(), None).unwrap();
        let edited = w
            .insert_text_block(
                doc.id,
                0,
                doc.revision,
                e2e_common::rect(72.0, 420.0, 300.0, 40.0),
                e2e_common::para_doc("Bench edited page zero"),
            )
            .unwrap()
            .info;
        w.save_as(edited.id, worker_out.clone()).unwrap();
        w.close(edited.id).unwrap();

        let reopened = w.open(worker_out, None).unwrap();
        for p in 0..5u32 {
            let png = w
                .render_tile(TileRequest {
                    doc: reopened.id,
                    page: p,
                    scale: 1.0,
                    x: 0,
                    y: 0,
                    w: 612,
                    h: 792,
                })
                .unwrap();
            rendered_pages.push(png);
        }
        w.close(reopened.id).unwrap();
        worker_durations.push(t_worker.elapsed());
        for png in &rendered_pages {
            assert!(e2e_common::is_png_bytes(png));
            if iter == 0 {
                assert_eq!(e2e_common::png_dims(png), (612, 792));
            }
        }
    }

    let lopdf_stats = BenchStats::from_durations(&lopdf_durations);
    let png_enc_stats = BenchStats::from_durations(&png_encode_durations);
    let img_enc_stats = BenchStats::from_durations(&image_encode_durations);
    let png_dec_stats = BenchStats::from_durations(&png_decode_durations);
    let worker_stats = BenchStats::from_durations(&worker_durations);

    println!(
        "[bench_r1_profile_save_open_render_throughput] profile={} {} | {} | {} | {} | {}",
        BenchStats::build_profile(),
        lopdf_stats.format_summary("lopdf_50p_roundtrip"),
        png_enc_stats.format_summary("png_2mp_encode_fast"),
        img_enc_stats.format_summary("png_2mp_image_encode"),
        png_dec_stats.format_summary("png_2mp_decode"),
        worker_stats.format_summary("worker_open_edit_save_render5p"),
    );
    let payload = json!({
        "bench": "profile_save_open_render_throughput",
        "profile": BenchStats::build_profile(),
        "lopdf_50p_roundtrip": lopdf_stats.to_json(),
        "png_2mp_encode_fast": png_enc_stats.to_json(),
        "png_2mp_image_encode": img_enc_stats.to_json(),
        "png_2mp_decode": png_dec_stats.to_json(),
        "worker_open_edit_save_render5p": worker_stats.to_json(),
    });
    println!("E2E_BENCH_R1_JSON={payload}");
}
