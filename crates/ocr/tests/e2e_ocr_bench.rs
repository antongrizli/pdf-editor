//! Reproducible benchmarks for `crates/ocr` (F8, F9, F11):
//! - Cold vs warm single-page Vision & `ProcessEngine` (`ocr-worker`) timings on `fixtures/mixed.png`.
//! - 8-page raw-RGB IPC batch benchmark comparing sequential vs 2-worker vs 4-worker concurrency.
//!
//! Run in release mode:
//! `cargo test -p ocr --test e2e_ocr_bench --release -- --ignored --nocapture`

#![cfg(target_os = "macos")]

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

use image::{Rgb, RgbImage};
use ocr::{
    probe_vision_availability, OcrEngine, OcrLine, OcrOptions, OcrRecognitionLevel, ProcessEngine,
    VisionEngine,
};

fn mean_ms(samples: &[f64]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    samples.iter().sum::<f64>() / samples.len() as f64
}

fn median_ms(samples: &[f64]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let mid = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted[mid]
    } else {
        (sorted[mid - 1] + sorted[mid]) / 2.0
    }
}

fn pad_to_letter_300dpi(src: &RgbImage) -> RgbImage {
    let mut canvas = RgbImage::from_pixel(2550, 3300, Rgb([255, 255, 255]));
    let copy_w = src.width().min(canvas.width());
    let copy_h = src.height().min(canvas.height());
    for y in 0..copy_h {
        for x in 0..copy_w {
            canvas.put_pixel(x, y, *src.get_pixel(x, y));
        }
    }
    canvas
}

fn verify_mixed_parity(label: &str, lines: &[OcrLine]) {
    assert_eq!(lines.len(), 3, "{label}: expected 3 lines, got {lines:?}");
    let total_words: usize = lines.iter().map(|l| l.words.len()).sum();
    assert_eq!(
        total_words, 13,
        "{label}: expected 13 words, got {total_words} ({lines:?})"
    );
}

#[test]
#[ignore = "benchmark: run in release mode with --ignored --nocapture"]
fn bench_ocr_vision_cold_vs_warm_single_page_mixed_png() {
    let avail = probe_vision_availability();
    if !avail.available {
        eprintln!("Apple Vision unavailable, skipping benchmark: {avail:?}");
        return;
    }

    let image = image::load_from_memory(include_bytes!("fixtures/mixed.png"))
        .expect("decode fixtures/mixed.png")
        .into_rgb8();
    let langs = ["en-US", "ru-RU", "uk-UA"].map(str::to_owned);
    let accurate_opts = OcrOptions::default();
    let fast_opts = OcrOptions {
        recognition_level: OcrRecognitionLevel::Fast,
        max_dpi: None,
    };

    // 1. In-process VisionEngine (call #1 cold vs calls #2..=#5 warm)
    let mut vision_accurate_ms = Vec::with_capacity(5);
    let mut vision_accurate_lines = Vec::new();
    for i in 0..5 {
        let t0 = Instant::now();
        let lines = VisionEngine
            .recognize_with_options(&image, &langs, &accurate_opts)
            .expect("VisionEngine Accurate");
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        vision_accurate_ms.push(elapsed_ms);
        if i == 0 {
            vision_accurate_lines = lines;
        }
    }
    verify_mixed_parity("VisionEngine Accurate", &vision_accurate_lines);

    let mut vision_auto_ms = Vec::with_capacity(3);
    for _ in 0..3 {
        let t0 = Instant::now();
        let lines = VisionEngine
            .recognize_with_options(&image, &[], &accurate_opts)
            .expect("VisionEngine Accurate auto-lang");
        vision_auto_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(lines.len(), 3);
    }

    let mut vision_fast_ms = Vec::with_capacity(3);
    for _ in 0..3 {
        let t0 = Instant::now();
        let lines = VisionEngine
            .recognize_with_options(&image, &langs, &fast_opts)
            .expect("VisionEngine Fast");
        vision_fast_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(lines.len(), 3);
    }

    // 2. Out-of-process warm ProcessEngine (`ocr-worker` binary)
    let worker = PathBuf::from(env!("CARGO_BIN_EXE_ocr-worker"));
    let proc_engine = ProcessEngine::with_program(worker);

    let mut proc_accurate_ms = Vec::with_capacity(5);
    let mut proc_accurate_lines = Vec::new();
    for i in 0..5 {
        let t0 = Instant::now();
        let lines = proc_engine
            .recognize_with_options(&image, &langs, &accurate_opts)
            .expect("ProcessEngine Accurate");
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        proc_accurate_ms.push(elapsed_ms);
        if i == 0 {
            proc_accurate_lines = lines;
        }
    }
    verify_mixed_parity("ProcessEngine Accurate", &proc_accurate_lines);

    let vision_texts: Vec<&str> = vision_accurate_lines
        .iter()
        .map(|l| l.text.as_str())
        .collect();
    let proc_texts: Vec<&str> = proc_accurate_lines
        .iter()
        .map(|l| l.text.as_str())
        .collect();
    assert_eq!(
        proc_texts, vision_texts,
        "ProcessEngine Accurate output diverged from VisionEngine Accurate"
    );

    let mut proc_auto_ms = Vec::with_capacity(3);
    for _ in 0..3 {
        let t0 = Instant::now();
        let lines = proc_engine
            .recognize_with_options(&image, &[], &accurate_opts)
            .expect("ProcessEngine Accurate auto-lang");
        proc_auto_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(lines.len(), 3);
    }

    let mut proc_fast_ms = Vec::with_capacity(3);
    for _ in 0..3 {
        let t0 = Instant::now();
        let lines = proc_engine
            .recognize_with_options(&image, &langs, &fast_opts)
            .expect("ProcessEngine Fast");
        proc_fast_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
        assert_eq!(lines.len(), 3);
    }

    let vision_warm = &vision_accurate_ms[1..];
    let proc_warm = &proc_accurate_ms[1..];

    println!("=== Single-Page Vision OCR Cold vs Warm Benchmark (mixed.png 2480x3508) ===");
    println!(
        "VisionEngine  Accurate (3 langs): cold={:.1} ms | warm mean={:.1} ms median={:.1} ms",
        vision_accurate_ms[0],
        mean_ms(vision_warm),
        median_ms(vision_warm)
    );
    println!(
        "VisionEngine  Accurate (auto):    mean={:.1} ms median={:.1} ms",
        mean_ms(&vision_auto_ms),
        median_ms(&vision_auto_ms)
    );
    println!(
        "VisionEngine  Fast     (3 langs): mean={:.1} ms median={:.1} ms",
        mean_ms(&vision_fast_ms),
        median_ms(&vision_fast_ms)
    );
    println!(
        "ProcessEngine Accurate (3 langs): cold={:.1} ms | warm mean={:.1} ms median={:.1} ms",
        proc_accurate_ms[0],
        mean_ms(proc_warm),
        median_ms(proc_warm)
    );
    println!(
        "ProcessEngine Accurate (auto):    mean={:.1} ms median={:.1} ms",
        mean_ms(&proc_auto_ms),
        median_ms(&proc_auto_ms)
    );
    println!(
        "ProcessEngine Fast     (3 langs): mean={:.1} ms median={:.1} ms",
        mean_ms(&proc_fast_ms),
        median_ms(&proc_fast_ms)
    );

    let summary = serde_json::json!({
        "fixture": "mixed.png",
        "dimensions": [image.width(), image.height()],
        "parity": {
            "accurate_line_count": proc_accurate_lines.len(),
            "accurate_word_count": proc_accurate_lines.iter().map(|l| l.words.len()).sum::<usize>(),
            "vision_process_exact_text_match": proc_texts == vision_texts,
        },
        "vision_engine": {
            "accurate_cold_ms": vision_accurate_ms[0],
            "accurate_warm_samples_ms": vision_warm,
            "accurate_warm_mean_ms": mean_ms(vision_warm),
            "accurate_warm_median_ms": median_ms(vision_warm),
            "auto_mean_ms": mean_ms(&vision_auto_ms),
            "auto_median_ms": median_ms(&vision_auto_ms),
            "fast_mean_ms": mean_ms(&vision_fast_ms),
            "fast_median_ms": median_ms(&vision_fast_ms),
        },
        "process_engine": {
            "accurate_cold_ms": proc_accurate_ms[0],
            "accurate_warm_samples_ms": proc_warm,
            "accurate_warm_mean_ms": mean_ms(proc_warm),
            "accurate_warm_median_ms": median_ms(proc_warm),
            "auto_mean_ms": mean_ms(&proc_auto_ms),
            "auto_median_ms": median_ms(&proc_auto_ms),
            "fast_mean_ms": mean_ms(&proc_fast_ms),
            "fast_median_ms": median_ms(&proc_fast_ms),
        }
    });
    println!("E2E_BENCH_OCR_JSON={summary}");
}

#[test]
#[ignore = "benchmark: run in release mode with --ignored --nocapture"]
fn bench_ocr_multipage_raw_ipc_batch_8pages() {
    let avail = probe_vision_availability();
    if !avail.available {
        eprintln!("Apple Vision unavailable, skipping benchmark: {avail:?}");
        return;
    }

    let mixed = image::load_from_memory(include_bytes!("fixtures/mixed.png"))
        .expect("decode fixtures/mixed.png")
        .into_rgb8();
    let letter_scan = pad_to_letter_300dpi(&mixed);

    // 8-page batch alternating 2480x3508 fixture and synthetic 2550x3300 300-DPI Letter scan.
    let pages: Vec<RgbImage> = (0..8)
        .map(|i| {
            if i % 2 == 0 {
                mixed.clone()
            } else {
                letter_scan.clone()
            }
        })
        .collect();
    let langs = ["en-US", "ru-RU", "uk-UA"].map(str::to_owned);
    let worker = PathBuf::from(env!("CARGO_BIN_EXE_ocr-worker"));

    let run_batch = |workers: usize| -> f64 {
        let engine = Arc::new(ProcessEngine::with_program(worker.clone()));
        let next_idx = AtomicUsize::new(0);
        let t0 = Instant::now();
        std::thread::scope(|scope| {
            for _ in 0..workers {
                let eng = Arc::clone(&engine);
                let pages_ref = &pages;
                let langs_ref = &langs;
                let idx_ref = &next_idx;
                scope.spawn(move || loop {
                    let idx = idx_ref.fetch_add(1, Ordering::Relaxed);
                    if idx >= pages_ref.len() {
                        break;
                    }
                    let lines = eng
                        .recognize(&pages_ref[idx], langs_ref)
                        .unwrap_or_else(|e| panic!("page {idx} OCR failed: {e}"));
                    assert_eq!(lines.len(), 3, "page {idx} unexpected lines: {lines:?}");
                });
            }
        });
        t0.elapsed().as_secs_f64() * 1000.0
    };

    let seq_ms = run_batch(1);
    let par2_ms = run_batch(2);
    let par4_ms = run_batch(4);

    let seq_per_page = seq_ms / pages.len() as f64;
    let par2_per_page = par2_ms / pages.len() as f64;
    let par4_per_page = par4_ms / pages.len() as f64;
    let speedup_2w = seq_ms / par2_ms.max(0.001);
    let speedup_4w = seq_ms / par4_ms.max(0.001);

    println!("=== 8-Page Raw RGB IPC Batch Benchmark (4x 2480x3508 + 4x 2550x3300) ===");
    println!("Sequential (1 worker):  total={seq_ms:.1} ms | {seq_per_page:.1} ms/page");
    println!("Parallel   (2 workers): total={par2_ms:.1} ms | {par2_per_page:.1} ms/page | speedup={speedup_2w:.2}x");
    println!("Parallel   (4 workers): total={par4_ms:.1} ms | {par4_per_page:.1} ms/page | speedup={speedup_4w:.2}x");

    let summary = serde_json::json!({
        "pages": pages.len(),
        "sequential": { "workers": 1, "total_ms": seq_ms, "ms_per_page": seq_per_page },
        "parallel_2": { "workers": 2, "total_ms": par2_ms, "ms_per_page": par2_per_page, "speedup": speedup_2w },
        "parallel_4": { "workers": 4, "total_ms": par4_ms, "ms_per_page": par4_per_page, "speedup": speedup_4w },
    });
    println!("E2E_BENCH_OCR_BATCH_JSON={summary}");
}
