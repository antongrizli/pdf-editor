mod e2e_support;

use std::sync::{atomic::AtomicBool, Arc};
use std::time::{Duration, Instant};

use lopdf::{dictionary, Document, Object, Stream};
use ocr::OcrLine;
use pdf_core::OcrPageResult;
use serde_json::json;
use tempfile::TempDir;

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn build_20_page_native_table_pdf(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let mut pdf = Document::with_version("1.7");
    let parent = pdf.new_object_id();
    let font = pdf.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let resources = pdf.add_object(dictionary! {
        "Font" => dictionary! { "F" => font },
    });
    let mut kids = Vec::with_capacity(20);
    for p in 0..20usize {
        let mut ops = format!("BT /F 16 Tf 72 730 Td (Native Report Page {p}) Tj ET\n");
        // 4x3 ruled-style grid of text cells + narrative paragraph
        for r in 0..4i64 {
            let y = 660 - r * 28;
            for c in 0..3i64 {
                let x = 72 + c * 150;
                ops.push_str(&format!("BT /F 11 Tf {x} {y} Td (P{p}R{r}C{c}) Tj ET\n"));
            }
        }
        ops.push_str(&format!(
            "BT /F 12 Tf 72 480 Td (Summary paragraph for native detection page {p}.) Tj ET\n"
        ));
        let contents = pdf.add_object(Stream::new(dictionary! {}, ops.into_bytes()));
        let page = pdf.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => parent,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => resources,
            "Contents" => contents,
        });
        kids.push(Object::Reference(page));
    }
    pdf.set_object(
        parent,
        dictionary! { "Type" => "Pages", "Count" => 20, "Kids" => kids },
    );
    let root = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => parent });
    pdf.trailer.set("Root", root);
    let path = dir.join(name);
    pdf.save(&path).expect("save 20p native");
    path
}

#[test]
#[ignore = "benchmark: run in release mode with --ignored --nocapture"]
fn bench_r2_multipage_ocr_raster_and_commit_searchable_batch() {
    let w = e2e_support::worker();

    // Untimed fixture setup: 8-page 300-DPI + 8-page 150-DPI scans
    let pages = 8u32;
    let doc_300 = e2e_support::scan_doc_with_dims(&w, 612.0, 792.0, 2550, 3300, pages);
    let doc_150 = e2e_support::scan_doc_with_dims(&w, 612.0, 792.0, 1275, 1650, pages);

    let t_pages_300 = Instant::now();
    let list_300 = w
        .ocr_pages(doc_300.id, doc_300.revision)
        .expect("ocr_pages 300");
    let ocr_pages_300_ms = ms(t_pages_300.elapsed());

    let t_raster_300 = Instant::now();
    let mut dims_300 = (0u32, 0u32);
    for p in 0..pages {
        let r = w
            .ocr_raster(doc_300.id, list_300.source, p)
            .expect("raster 300");
        dims_300 = r.pixels.dimensions();
    }
    let raster_300_total_ms = ms(t_raster_300.elapsed());
    let raster_300_per_page_ms = raster_300_total_ms / f64::from(pages);

    let t_pages_150 = Instant::now();
    let list_150 = w
        .ocr_pages(doc_150.id, doc_150.revision)
        .expect("ocr_pages 150");
    let ocr_pages_150_ms = ms(t_pages_150.elapsed());

    let t_raster_150 = Instant::now();
    let mut dims_150 = (0u32, 0u32);
    for p in 0..pages {
        let r = w
            .ocr_raster(doc_150.id, list_150.source, p)
            .expect("raster 150");
        dims_150 = r.pixels.dimensions();
    }
    let raster_150_total_ms = ms(t_raster_150.elapsed());
    let raster_150_per_page_ms = raster_150_total_ms / f64::from(pages);

    let batch: Vec<OcrPageResult> = (0..pages)
        .map(|p| {
            let lines = (0..10u32)
                .map(|i| {
                    let y0 = 0.08 + i as f32 * 0.08;
                    e2e_support::ocr_line_with_words(
                        &format!("Batch page {p} line {i} Рахунок 0417"),
                        y0,
                        y0 + 0.04,
                    )
                })
                .collect();
            OcrPageResult { page: p, lines }
        })
        .collect();

    let t_commit = Instant::now();
    w.commit_searchable(
        doc_300.id,
        list_300.source,
        batch,
        Arc::new(AtomicBool::new(false)),
    )
    .expect("commit_searchable 8x10");
    let commit_8p_10lines_ms = ms(t_commit.elapsed());

    let _ = w.close(doc_300.id);
    let _ = w.close(doc_150.id);

    println!(
        "[bench_r2_multipage_ocr_raster_and_commit_searchable_batch] \
         300dpi_dims={dims_300:?} ocr_pages_300={ocr_pages_300_ms:.2}ms raster_300={raster_300_total_ms:.2}ms ({raster_300_per_page_ms:.2}ms/p) \
         150dpi_dims={dims_150:?} ocr_pages_150={ocr_pages_150_ms:.2}ms raster_150={raster_150_total_ms:.2}ms ({raster_150_per_page_ms:.2}ms/p) \
         commit_searchable_8x10={commit_8p_10lines_ms:.2}ms"
    );
    let payload = json!({
        "bench": "multipage_ocr_raster_and_commit_searchable_batch",
        "pages": pages,
        "dims_300": [dims_300.0, dims_300.1],
        "dims_150": [dims_150.0, dims_150.1],
        "ocr_pages_300_ms": ocr_pages_300_ms,
        "raster_300_total_ms": raster_300_total_ms,
        "raster_300_per_page_ms": raster_300_per_page_ms,
        "ocr_pages_150_ms": ocr_pages_150_ms,
        "raster_150_total_ms": raster_150_total_ms,
        "raster_150_per_page_ms": raster_150_per_page_ms,
        "commit_searchable_8p_10lines_ms": commit_8p_10lines_ms,
    });
    println!("E2E_BENCH_R2_JSON={payload}");
}

#[test]
#[ignore = "benchmark: run in release mode with --ignored --nocapture"]
fn bench_r2_dense_60_line_prepare_scan_lines() {
    let w = e2e_support::worker();

    // Untimed fixture setup: 2550x3300 tinted scan with 60 ink bars
    let bar_rows: Vec<u32> = (0..60u32).map(|i| 165 + i * 49).collect();
    let png = e2e_support::make_scan_png(2550, 3300, [229, 215, 184], false, &bar_rows);

    let setup_doc = || {
        let info = w.new_document(612.0, 792.0, 1).expect("new dense doc");
        w.place_image(
            info.id,
            0,
            info.revision,
            e2e_support::rect(0.0, 0.0, 612.0, 792.0),
            png.clone(),
        )
        .expect("place dense png")
        .info
    };

    let clean_doc = setup_doc();
    let clean_lines: Vec<OcrLine> = (0..60u32)
        .map(|i| {
            let y0 = 0.045 + i as f32 * 0.015;
            e2e_support::ocr_line(&format!("Dense line {i:02} 0417"), y0, y0 + 0.010)
        })
        .collect();

    let t_clean_elig = Instant::now();
    let clean_src = w
        .scan_edit_pages(clean_doc.id, clean_doc.revision)
        .expect("scan_edit_pages")
        .source;
    let clean_elig_ms = ms(t_clean_elig.elapsed());

    let t_clean_prep = Instant::now();
    let clean_targets = w
        .prepare_scan_lines(
            clean_doc.id,
            clean_src,
            0,
            clean_lines,
            Arc::new(AtomicBool::new(false)),
        )
        .expect("prepare clean 60");
    let clean_prep_ms = ms(t_clean_prep.elapsed());
    assert_eq!(clean_targets.len(), 60);
    let _ = w.close(clean_doc.id);

    // Slight overlap variant (triggers separate_scan_lines path across pairs)
    let overlap_doc = setup_doc();
    let overlap_lines: Vec<OcrLine> = (0..60u32)
        .map(|i| {
            let y0 = 0.045 + i as f32 * 0.015;
            let y1 = y0 + 0.0165;
            e2e_support::ocr_line(&format!("Overlap line {i:02} 0417"), y0, y1)
        })
        .collect();

    let t_ov_elig = Instant::now();
    let ov_src = w
        .scan_edit_pages(overlap_doc.id, overlap_doc.revision)
        .expect("scan_edit_pages ov")
        .source;
    let overlap_elig_ms = ms(t_ov_elig.elapsed());

    let t_ov_prep = Instant::now();
    let ov_targets = w
        .prepare_scan_lines(
            overlap_doc.id,
            ov_src,
            0,
            overlap_lines,
            Arc::new(AtomicBool::new(false)),
        )
        .expect("prepare overlap 60");
    let overlap_prep_ms = ms(t_ov_prep.elapsed());
    assert_eq!(ov_targets.len(), 60);
    let _ = w.close(overlap_doc.id);

    println!(
        "[bench_r2_dense_60_line_prepare_scan_lines] \
         clean_elig={clean_elig_ms:.2}ms clean_prep={clean_prep_ms:.2}ms ({:.2}ms/line) \
         overlap_elig={overlap_elig_ms:.2}ms overlap_prep={overlap_prep_ms:.2}ms ({:.2}ms/line)",
        clean_prep_ms / 60.0,
        overlap_prep_ms / 60.0
    );
    let payload = json!({
        "bench": "dense_60_line_prepare_scan_lines",
        "lines": 60,
        "clean_elig_ms": clean_elig_ms,
        "clean_prep_ms": clean_prep_ms,
        "clean_ms_per_line": clean_prep_ms / 60.0,
        "overlap_elig_ms": overlap_elig_ms,
        "overlap_prep_ms": overlap_prep_ms,
        "overlap_ms_per_line": overlap_prep_ms / 60.0,
    });
    println!("E2E_BENCH_R2_JSON={payload}");
}

#[test]
#[ignore = "benchmark: run in release mode with --ignored --nocapture"]
fn bench_r2_20page_native_and_scanned_eligibility_and_text_detection() {
    let w = e2e_support::worker();
    let dir = TempDir::new().expect("tempdir");

    // Untimed fixture setup: 20p native + 20p 300-DPI scan
    let native_path = build_20_page_native_table_pdf(dir.path(), "bench_20p_native.pdf");
    let native_doc = w.open(native_path, None).expect("open native 20p");
    let scan_doc = e2e_support::high_dpi_scan_doc(&w, 20);

    // Cold vs warm eligibility on 20p native + 20p scan
    let t = Instant::now();
    let n_ocr_cold = w
        .ocr_pages(native_doc.id, native_doc.revision)
        .expect("n ocr cold");
    let native_ocr_cold_ms = ms(t.elapsed());
    assert!(n_ocr_cold.pages.iter().all(|p| !p.eligible));

    let t = Instant::now();
    let n_edit_cold = w
        .scan_edit_pages(native_doc.id, native_doc.revision)
        .expect("n edit cold");
    let native_edit_cold_ms = ms(t.elapsed());
    assert!(n_edit_cold.pages.iter().all(|p| !p.eligible));

    let t = Instant::now();
    let s_ocr_cold = w
        .ocr_pages(scan_doc.id, scan_doc.revision)
        .expect("s ocr cold");
    let scan_ocr_cold_ms = ms(t.elapsed());
    assert!(s_ocr_cold.pages.iter().all(|p| p.eligible));

    let t = Instant::now();
    let s_edit_cold = w
        .scan_edit_pages(scan_doc.id, scan_doc.revision)
        .expect("s edit cold");
    let scan_edit_cold_ms = ms(t.elapsed());
    assert!(s_edit_cold.pages.iter().all(|p| p.eligible));

    let t = Instant::now();
    let _ = w
        .ocr_pages(scan_doc.id, scan_doc.revision)
        .expect("s ocr warm");
    let scan_ocr_warm_ms = ms(t.elapsed());

    let t = Instant::now();
    let _ = w
        .scan_edit_pages(scan_doc.id, scan_doc.revision)
        .expect("s edit warm");
    let scan_edit_warm_ms = ms(t.elapsed());

    // Cold vs warm text_blocks + text_tables across all 20 native pages
    let t = Instant::now();
    for p in 0..20u32 {
        assert!(!w.text_blocks(native_doc.id, p).expect("tb cold").is_empty());
    }
    let text_blocks_20p_cold_ms = ms(t.elapsed());

    let t = Instant::now();
    for p in 0..20u32 {
        let _ = w.text_tables(native_doc.id, p).expect("tt after tb");
    }
    let text_tables_20p_after_tb_ms = ms(t.elapsed());

    let t = Instant::now();
    for p in 0..20u32 {
        assert!(!w.text_blocks(native_doc.id, p).expect("tb warm").is_empty());
        let _ = w.text_tables(native_doc.id, p).expect("tt warm");
    }
    let blocks_and_tables_20p_warm_ms = ms(t.elapsed());

    let native_source_builds = w.source_builds(native_doc.id).expect("source_builds");
    let _ = w.close(native_doc.id);
    let _ = w.close(scan_doc.id);

    println!(
        "[bench_r2_20page_native_and_scanned_eligibility_and_text_detection] \
         native_ocr_cold={native_ocr_cold_ms:.2}ms native_edit_cold={native_edit_cold_ms:.2}ms \
         scan_ocr_cold={scan_ocr_cold_ms:.2}ms scan_edit_cold={scan_edit_cold_ms:.2}ms \
         scan_ocr_warm={scan_ocr_warm_ms:.2}ms scan_edit_warm={scan_edit_warm_ms:.2}ms \
         tb_20p_cold={text_blocks_20p_cold_ms:.2}ms tt_20p={text_tables_20p_after_tb_ms:.2}ms \
         tb_tt_20p_warm={blocks_and_tables_20p_warm_ms:.2}ms source_builds={native_source_builds}"
    );
    let payload = json!({
        "bench": "20page_native_and_scanned_eligibility_and_text_detection",
        "pages": 20,
        "native_ocr_cold_ms": native_ocr_cold_ms,
        "native_edit_cold_ms": native_edit_cold_ms,
        "scan_ocr_cold_ms": scan_ocr_cold_ms,
        "scan_edit_cold_ms": scan_edit_cold_ms,
        "scan_ocr_warm_ms": scan_ocr_warm_ms,
        "scan_edit_warm_ms": scan_edit_warm_ms,
        "text_blocks_20p_cold_ms": text_blocks_20p_cold_ms,
        "text_tables_20p_after_tb_ms": text_tables_20p_after_tb_ms,
        "blocks_and_tables_20p_warm_ms": blocks_and_tables_20p_warm_ms,
        "native_source_builds": native_source_builds,
    });
    println!("E2E_BENCH_R2_JSON={payload}");
}

#[test]
#[ignore = "benchmark: run in release mode with --ignored --nocapture"]
fn bench_r2_dense_native_page_detection() {
    let w = e2e_support::worker();
    let dir = TempDir::new().expect("tempdir");
    let mut pdf = Document::with_version("1.7");
    let parent = pdf.new_object_id();
    let font = pdf.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let mut ops = String::new();
    for row in 0..90 {
        for col in 0..12 {
            let (x, y) = (20 + col * 48, 780 - row * 8);
            ops.push_str(&format!("BT /F 6 Tf {x} {y} Td (r{row}c{col}) Tj ET\n"));
        }
    }
    let contents = pdf.add_object(Stream::new(dictionary! {}, ops.into_bytes()));
    let page = pdf.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => parent,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F" => font } },
        "Contents" => contents,
    });
    pdf.set_object(
        parent,
        dictionary! { "Type" => "Pages", "Count" => 1, "Kids" => vec![Object::Reference(page)] },
    );
    let root = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => parent });
    pdf.trailer.set("Root", root);
    let path = dir.path().join("dense.pdf");
    pdf.save(&path).expect("save dense");
    let doc = w.open(path, None).expect("open dense");
    w.text_blocks(doc.id, 0).expect("first");
    let t = Instant::now();
    let blocks = w.text_blocks(doc.id, 0).expect("warm");
    println!(
        "[bench_r2_dense_native_page_detection] blocks={} text_blocks={:.2}ms",
        blocks.len(),
        ms(t.elapsed())
    );
}
