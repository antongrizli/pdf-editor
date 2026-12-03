mod common;

use std::io::Cursor;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder, ImageFormat, Rgb, RgbImage, RgbaImage};
use lopdf::{dictionary, Document, Object, Stream};
use pdf_core::{CoreError, DocWorker, NoteSpec, RectPt, TileRequest};

fn build_dense_pdf(dir: &std::path::Path, name: &str, pages_count: usize) -> std::path::PathBuf {
    let mut pdf = Document::with_version("1.7");
    let pages_id = pdf.new_object_id();
    let font = pdf.add_object(
        dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" },
    );

    let img_w = 400u32;
    let img_h = 500u32;
    let mut raw_rgb = Vec::with_capacity((img_w * img_h * 3) as usize);
    for y in 0..img_h {
        for x in 0..img_w {
            let r = ((x.wrapping_mul(7) ^ y.wrapping_mul(13)) & 0xff) as u8;
            let g = ((x.wrapping_add(y.wrapping_mul(3))) & 0xff) as u8;
            let b = ((y.wrapping_mul(11)) & 0xff) as u8;
            raw_rgb.push(r);
            raw_rgb.push(g);
            raw_rgb.push(b);
        }
    }
    let img_obj = pdf.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => img_w as i64,
            "Height" => img_h as i64,
            "ColorSpace" => "DeviceRGB",
            "BitsPerComponent" => 8,
        },
        raw_rgb,
    ));

    let mut kids = Vec::new();
    for p in 0..pages_count {
        let mut ops = String::new();
        ops.push_str("q 500 0 0 650 56 70 cm /Im0 Do Q\n");
        ops.push_str("BT /F 9 Tf\n");
        for line in 0..120 {
            let y = 760.0 - (line as f32) * 5.8;
            ops.push_str(&format!(
                "1 0 0 1 60 {y:.1} Tm (Page {p} line {line}: The quick brown fox jumps over the lazy dog 0123456789) Tj\n"
            ));
        }
        ops.push_str("ET\n");
        let contents = pdf.add_object(Stream::new(dictionary! {}, ops.into_bytes()));
        let page = pdf.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! {
                "Font" => dictionary! { "F" => font },
                "XObject" => dictionary! { "Im0" => img_obj },
            },
            "Contents" => contents,
        });
        kids.push(Object::Reference(page));
    }
    pdf.set_object(
        pages_id,
        dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => pages_count as i64 },
    );
    let root = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    pdf.trailer.set("Root", root);
    let path = dir.join(name);
    pdf.save(&path).unwrap();
    path
}

#[cfg(unix)]
fn create_gated_inpaint_helper(
    dir: &std::path::Path,
    tag: &str,
) -> (
    std::path::PathBuf,
    std::path::PathBuf,
    std::path::PathBuf,
    std::path::PathBuf,
) {
    use std::os::unix::fs::PermissionsExt;
    let helper = dir.join(format!("mock_inpaint_{tag}.sh"));
    let model = dir.join(format!("mock_model_{tag}.mlmodelc"));
    let started = dir.join(format!("started_{tag}"));
    let proceed = dir.join(format!("proceed_{tag}"));
    std::fs::write(&model, b"mock").unwrap();
    let script = format!(
        "#!/bin/sh\ncat >/dev/null\n: > '{}'\ni=0\nwhile [ ! -f '{}' ] && [ $i -lt 300 ]; do\n  sleep 0.01\n  i=$((i+1))\ndone\ndd if=/dev/zero bs=1920000 count=1 2>/dev/null\n",
        started.display(),
        proceed.display()
    );
    std::fs::write(&helper, script).unwrap();
    let mut perms = std::fs::metadata(&helper).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&helper, perms).unwrap();
    (helper, model, started, proceed)
}

#[cfg(unix)]
fn create_mock_inpaint_helper(
    dir: &std::path::Path,
    sleep_secs: &str,
) -> (std::path::PathBuf, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let helper = dir.join("mock_inpaint.sh");
    let model = dir.join("mock_model.mlmodelc");
    std::fs::write(&model, b"mock").unwrap();
    let script = format!(
        "#!/bin/sh\ncat >/dev/null\nsleep {sleep_secs}\ndd if=/dev/zero bs=1920000 count=1 2>/dev/null\n"
    );
    std::fs::write(&helper, script).unwrap();
    let mut perms = std::fs::metadata(&helper).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&helper, perms).unwrap();
    (helper, model)
}

fn encode_bmp_24(width: u32, height: u32, rgb: &[u8]) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let row_bytes = w * 3;
    let padded_row = (row_bytes + 3) & !3;
    let pixel_bytes = padded_row * h;
    let file_size = 54 + pixel_bytes;
    let mut out = Vec::with_capacity(file_size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(file_size as u32).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&(height as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&24u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    let pad = padded_row - row_bytes;
    for y in (0..h).rev() {
        let row = &rgb[y * row_bytes..(y + 1) * row_bytes];
        for px in row.as_chunks::<3>().0 {
            out.push(px[2]);
            out.push(px[1]);
            out.push(px[0]);
        }
        out.resize(out.len() + pad, 0);
    }
    out
}

#[test]
fn page_revisions_single_page_edit_vs_structural_and_undo_zero_collision() {
    let w = common::worker();
    let doc = w.new_document(612.0, 792.0, 4).unwrap();
    assert_eq!(doc.revision, 0);
    assert_eq!(doc.page_revisions, vec![0, 0, 0, 0]);

    // Single-page edit on page 1 only bumps page 1.
    let edited = w
        .add_note(
            doc.id,
            1,
            doc.revision,
            NoteSpec {
                point: (72.0, 72.0),
                contents: "page 1 note".into(),
                color: [255, 220, 80],
            },
        )
        .unwrap()
        .info;
    assert_eq!(edited.revision, 1);
    assert_eq!(edited.page_revisions, vec![0, 1, 0, 0]);

    // Rotate page 2 only bumps page 2.
    let rotated = w.rotate_pages(doc.id, vec![2], 1).unwrap();
    assert_eq!(rotated.revision, 2);
    assert_eq!(rotated.page_revisions, vec![0, 1, 2, 0]);

    // Structural delete on page 0 bumps all remaining pages to 3 (no collision with 1 or 2).
    let deleted = w.delete_pages(doc.id, vec![0]).unwrap();
    assert_eq!(deleted.revision, 3);
    assert_eq!(deleted.page_revisions, vec![3, 3, 3]);

    // Undo restores 4 pages and bumps all pages to 4 (never repeats 0, 1, 2, or 3).
    let undone = w.undo(doc.id).unwrap();
    assert_eq!(undone.revision, 4);
    assert_eq!(undone.page_revisions, vec![4, 4, 4, 4]);

    // Redo bumps all pages to 5.
    let redone = w.redo(doc.id).unwrap();
    assert_eq!(redone.revision, 5);
    assert_eq!(redone.page_revisions, vec![5, 5, 5]);

    // Insert blank bumps all pages to 6.
    let inserted = w.insert_blank_page(doc.id, 1, 612.0, 792.0).unwrap();
    assert_eq!(inserted.revision, 6);
    assert_eq!(inserted.page_revisions, vec![6, 6, 6, 6]);

    // Move pages bumps all pages to 7.
    let moved = w.move_pages(doc.id, vec![2], 0).unwrap();
    assert_eq!(moved.revision, 7);
    assert_eq!(moved.page_revisions, vec![7, 7, 7, 7]);

    w.close(doc.id).unwrap();
}

#[test]
fn full_page_cache_and_high_zoom_fallback_pixel_parity() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;

    // Normal zoom (2.0x -> 1224x1584 <= 16 MP): uses full-page raster cache.
    let full_png = w
        .render_tile(TileRequest {
            doc: d,
            page: 0,
            scale: 2.0,
            x: 0,
            y: 0,
            w: 1224,
            h: 1584,
        })
        .unwrap();
    let full = image::load_from_memory(&full_png).unwrap().to_rgba8();
    let mut stitched = RgbaImage::new(1224, 1584);
    for (x, y) in [(0, 0), (612, 0), (0, 792), (612, 792)] {
        let tile_png = w
            .render_tile(TileRequest {
                doc: d,
                page: 0,
                scale: 2.0,
                x,
                y,
                w: 612,
                h: 792,
            })
            .unwrap();
        let tile = image::load_from_memory(&tile_png).unwrap().to_rgba8();
        image::imageops::replace(&mut stitched, &tile, x as i64, y as i64);
    }
    let max_diff = full
        .pixels()
        .zip(stitched.pixels())
        .flat_map(|(a, b)| a.0.iter().zip(b.0.iter()).map(|(p, q)| p.abs_diff(*q)))
        .max()
        .unwrap();
    assert_eq!(max_diff, 0, "full-page cache slice must match full render");

    // High zoom (8.0x -> 4896x6336 = 31.0 MP > 16 MP): triggers clipped raster_region fallback.
    let hi_req = TileRequest {
        doc: d,
        page: 0,
        scale: 8.0,
        x: 500,
        y: 600,
        w: 512,
        h: 512,
    };
    let hi_png = w.render_tile(hi_req).unwrap();
    let hi_img = image::load_from_memory(&hi_png).unwrap().to_rgb8();
    assert_eq!(hi_img.dimensions(), (512, 512));
    let hi_raw = w.render_tile_raw(hi_req).unwrap().into_rgb_image().unwrap();
    assert_eq!(hi_img, hi_raw);

    w.close(d).unwrap();
}

#[test]
fn page_handle_lru_survives_many_page_switches_and_structural_ops() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = build_dense_pdf(dir.path(), "twenty.pdf", 20);
    let w = common::worker();
    let doc = w.open(path, None).unwrap();
    assert_eq!(doc.pages.len(), 20);

    // Exceed PAGE_HANDLE_CACHE_CAP (16) to exercise LRU eviction and reuse.
    for p in (0..20u32).chain(0..5u32) {
        let raw = w
            .render_tile_raw(TileRequest {
                doc: doc.id,
                page: p,
                scale: 1.0,
                x: 0,
                y: 0,
                w: 300,
                h: 300,
            })
            .unwrap();
        assert_eq!((raw.width, raw.height), (300, 300));
    }

    // Structural & mutation ops must cleanly invalidate page_cache without PAGE_INDEX_CACHE issues.
    w.move_pages(doc.id, vec![19], 0).unwrap();
    w.rotate_pages(doc.id, vec![0, 1], 1).unwrap();
    w.delete_pages(doc.id, vec![10]).unwrap();
    w.undo(doc.id).unwrap();
    w.redo(doc.id).unwrap();

    let after = w.info(doc.id).unwrap();
    for p in 0..after.pages.len() as u32 {
        let thumb = w.render_thumbnail_raw(doc.id, p, 120).unwrap();
        assert!(thumb.width == 120 || thumb.height == 120);
    }
    w.close(doc.id).unwrap();
}

#[test]
fn priority_preemption_visible_beats_prefetch_and_stale_gen_cancels() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = build_dense_pdf(dir.path(), "prio_10p.pdf", 10);
    let w = common::worker();
    let doc = w.open(path, None).unwrap();

    // 1. Stale generation cancellation pre-queue / in-queue.
    let gen_atom = Arc::new(AtomicU64::new(5));
    for p in 0..10u32 {
        let res = w.render_tile_raw_with_priority(
            TileRequest {
                doc: doc.id,
                page: p,
                scale: 1.5,
                x: 0,
                y: 0,
                w: 512,
                h: 512,
            },
            DocWorker::PRIORITY_PREFETCH,
            Some((Arc::clone(&gen_atom), 4)),
        );
        assert!(matches!(res, Err(CoreError::Cancelled)));
    }

    // 2. Priority preemption: hold worker with a heavy high-zoom 2048x2048 render (>16MP fallback),
    //    enqueue 10 prefetch tiles while blocked, then enqueue 1 visible tile; visible must finish
    //    ahead of the tail prefetch tiles.
    let finish_order = Arc::new(std::sync::Mutex::new(Vec::<&'static str>::new()));
    let w_hold = w.clone();
    let doc_id = doc.id;
    let hold_handle = std::thread::spawn(move || {
        for _ in 0..2 {
            let _ = w_hold.render_tile_raw(TileRequest {
                doc: doc_id,
                page: 0,
                scale: 12.0,
                x: 0,
                y: 0,
                w: 2048,
                h: 2048,
            });
        }
    });
    std::thread::sleep(Duration::from_millis(15));

    let mut prefetch_handles = Vec::new();
    for p in 0..10u32 {
        let wc = w.clone();
        let order = Arc::clone(&finish_order);
        let ga = Arc::clone(&gen_atom);
        prefetch_handles.push(std::thread::spawn(move || {
            let res = wc.render_tile_raw_with_priority(
                TileRequest {
                    doc: doc_id,
                    page: p,
                    scale: 2.0,
                    x: 0,
                    y: 0,
                    w: 1224,
                    h: 1584,
                },
                DocWorker::PRIORITY_PREFETCH,
                Some((ga, 5)),
            );
            assert!(res.is_ok());
            order.lock().unwrap().push("prefetch");
        }));
    }
    std::thread::sleep(Duration::from_millis(10));
    let wv = w.clone();
    let order_v = Arc::clone(&finish_order);
    let ga_v = Arc::clone(&gen_atom);
    let vis_handle = std::thread::spawn(move || {
        let res = wv.render_tile_raw_with_priority(
            TileRequest {
                doc: doc_id,
                page: 9,
                scale: 1.0,
                x: 0,
                y: 0,
                w: 256,
                h: 256,
            },
            DocWorker::PRIORITY_VISIBLE,
            Some((ga_v, 5)),
        );
        assert!(res.is_ok());
        order_v.lock().unwrap().push("visible");
    });

    hold_handle.join().unwrap();
    vis_handle.join().unwrap();
    for h in prefetch_handles {
        h.join().unwrap();
    }
    let order = finish_order.lock().unwrap();
    let vis_pos = order.iter().position(|&x| x == "visible").unwrap();
    assert!(
        vis_pos < order.len() - 1,
        "visible tile should preempt queued prefetch tiles, order={order:?}"
    );
    w.close(doc.id).unwrap();
}

#[cfg(unix)]
#[test]
fn reconstruct_scan_line_unblocks_worker_during_helper_subprocess() {
    let dir = tempfile::TempDir::new().unwrap();
    let (helper1, model1, started1, proceed1) = create_gated_inpaint_helper(dir.path(), "ok");
    let (helper2, model2, started2, proceed2) = create_gated_inpaint_helper(dir.path(), "cancel");

    let w = common::worker();
    let doc = w.new_document(240.0, 300.0, 1).unwrap();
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
    let doc = w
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
    let source = w.scan_edit_pages(doc.id, doc.revision).unwrap().source;
    let token = Arc::new(AtomicBool::new(false));
    let ocr_line = ::ocr::OcrLine {
        text: "Hello".into(),
        confidence: 0.99,
        quad: ::ocr::OcrQuad {
            top_left: [0.18, 0.27],
            top_right: [0.36, 0.27],
            bottom_left: [0.18, 0.315],
            bottom_right: [0.36, 0.315],
        },
        words: Vec::new(),
    };
    let target = w
        .prepare_scan_lines(doc.id, source, 0, vec![ocr_line.clone()], token.clone())
        .unwrap()
        .remove(0);
    assert!(target.info().reconstruct_background);

    let w_bg = w.clone();
    let doc_id = doc.id;
    let target_bg = target.clone();
    let token_bg = token.clone();
    let bg_done = Arc::new(AtomicBool::new(false));
    let bg_done_2 = Arc::clone(&bg_done);
    let handle = std::thread::spawn(move || {
        let res = w_bg.reconstruct_scan_line(doc_id, target_bg, helper1, model1, token_bg);
        bg_done_2.store(true, Ordering::SeqCst);
        res
    });

    // Wait deterministically until the helper subprocess is actively executing off-worker.
    let deadline = Instant::now() + Duration::from_secs(5);
    while !started1.exists() {
        assert!(Instant::now() < deadline, "helper1 never started");
        std::thread::sleep(Duration::from_millis(5));
    }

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
        .unwrap();
    let info = w.info(doc.id).unwrap();
    assert_eq!(info.id, doc.id);
    assert!(!tile.is_empty());
    assert!(
        !bg_done.load(Ordering::SeqCst),
        "render_tile + info completed while helper subprocess was still gated"
    );

    std::fs::write(&proceed1, b"go").unwrap();
    let recon_png = handle.join().unwrap().unwrap();
    assert!(image::load_from_memory(&recon_png).is_ok());

    // Cancellation while subprocess is running returns CoreError::Cancelled.
    let cancel_token = Arc::new(AtomicBool::new(false));
    let ct_bg = Arc::clone(&cancel_token);
    let w_cancel = w.clone();
    let t2 = w
        .prepare_scan_lines(
            doc.id,
            source,
            0,
            vec![ocr_line],
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap()
        .remove(0);
    let h2 = std::thread::spawn(move || {
        w_cancel.reconstruct_scan_line(doc_id, t2, helper2, model2, ct_bg)
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    while !started2.exists() {
        assert!(Instant::now() < deadline, "helper2 never started");
        std::thread::sleep(Duration::from_millis(5));
    }
    cancel_token.store(true, Ordering::SeqCst);
    std::fs::write(&proceed2, b"go").unwrap();
    assert!(matches!(h2.join().unwrap(), Err(CoreError::Cancelled)));

    w.close(doc.id).unwrap();
}

#[test]
fn raw_tile_and_thumbnail_apis_match_png_encoders() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;

    let req = TileRequest {
        doc: d,
        page: 0,
        scale: 1.5,
        x: 64,
        y: 64,
        w: 256,
        h: 256,
    };
    let raw_tile = w.render_tile_raw(req).unwrap();
    let png_tile = w.render_tile(req).unwrap();
    let decoded_tile = image::load_from_memory(&png_tile).unwrap().to_rgb8();
    assert_eq!(raw_tile.into_rgb_image().unwrap(), decoded_tile);

    let raw_thumb = w.render_thumbnail_raw(d, 1, 160).unwrap();
    let png_thumb = w.render_thumbnail(d, 1, 160).unwrap();
    let decoded_thumb = image::load_from_memory(&png_thumb).unwrap().to_rgb8();
    assert_eq!(raw_thumb.into_rgb_image().unwrap(), decoded_thumb);

    w.close(d).unwrap();
}

#[test]
#[ignore]
fn bench_m2_grid_page_switches_and_codecs() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = build_dense_pdf(dir.path(), "dense_10p.pdf", 10);
    let w = common::worker();
    let info = w.open(path, None).unwrap();
    let doc = info.id;

    // 16-tile grid (4x4 of 306x396) at 2.0x on page 0
    let mut tiles = Vec::new();
    for row in 0..4u32 {
        for col in 0..4u32 {
            tiles.push(TileRequest {
                doc,
                page: 0,
                scale: 2.0,
                x: col * 306,
                y: row * 396,
                w: 306,
                h: 396,
            });
        }
    }

    let t_cold = Instant::now();
    let mut raw_tiles = Vec::with_capacity(16);
    for &req in &tiles {
        let raw = w.render_tile_raw(req).unwrap();
        let mut png = Vec::new();
        PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::NoFilter)
            .write_image(&raw.rgb, raw.width, raw.height, ExtendedColorType::Rgb8)
            .unwrap();
        raw_tiles.push(raw);
    }
    let cold_16_tiles = t_cold.elapsed();

    let t_warm = Instant::now();
    for &req in &tiles {
        let bytes = w.render_tile(req).unwrap();
        assert!(!bytes.is_empty());
    }
    let warm_16_tiles = t_warm.elapsed();

    // Uncached per-tile rasterization + Adaptive PNG baseline simulation (16 distinct scales so full-page cache misses each time)
    let t_uncached = Instant::now();
    for (idx, &req) in tiles.iter().enumerate() {
        let mut r = req;
        r.scale = 2.0 + (idx as f32) * 0.002;
        let raw = w.render_tile_raw(r).unwrap();
        let img = RgbImage::from_raw(raw.width, raw.height, raw.rgb).unwrap();
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, ImageFormat::Png).unwrap();
        assert!(!out.get_ref().is_empty());
    }
    let baseline_sim_16_tiles = t_uncached.elapsed();

    // Codec comparison on the 16 raw tiles: Baseline Adaptive PNG vs Fast PNG vs 24-bit BGR BMP
    let t_adaptive = Instant::now();
    let mut adaptive_bytes = 0usize;
    for raw in &raw_tiles {
        let img = RgbImage::from_raw(raw.width, raw.height, raw.rgb.clone()).unwrap();
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, ImageFormat::Png).unwrap();
        adaptive_bytes += out.get_ref().len();
    }
    let adaptive_png_16 = t_adaptive.elapsed();

    let t_fast = Instant::now();
    let mut fast_bytes = 0usize;
    for raw in &raw_tiles {
        let mut out = Vec::new();
        PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::NoFilter)
            .write_image(&raw.rgb, raw.width, raw.height, ExtendedColorType::Rgb8)
            .unwrap();
        fast_bytes += out.len();
    }
    let fast_png_16 = t_fast.elapsed();

    let t_bmp = Instant::now();
    let mut bmp_bytes = 0usize;
    for raw in &raw_tiles {
        let out = encode_bmp_24(raw.width, raw.height, &raw.rgb);
        bmp_bytes += out.len();
    }
    let bmp_16 = t_bmp.elapsed();

    // 10 page switches x 2 passes (4 tiles per page at 1.5x)
    let t_switches = Instant::now();
    for _pass in 0..2 {
        for page in 0..10u32 {
            for row in 0..2u32 {
                for col in 0..2u32 {
                    let bytes = w
                        .render_tile(TileRequest {
                            doc,
                            page,
                            scale: 1.5,
                            x: col * 459,
                            y: row * 594,
                            w: 459,
                            h: 594,
                        })
                        .unwrap();
                    assert!(!bytes.is_empty());
                }
            }
        }
    }
    let ten_page_switches = t_switches.elapsed();

    // 10 thumbnails at 160px
    let t_thumbs = Instant::now();
    for page in 0..10u32 {
        let bytes = w.render_thumbnail(doc, page, 160).unwrap();
        assert!(!bytes.is_empty());
    }
    let ten_thumbs = t_thumbs.elapsed();

    println!(
        "[M2 GRID] baseline_uncached_adaptive_16={baseline_sim_16_tiles:?} m2_cold_16={cold_16_tiles:?} m2_warm_16={warm_16_tiles:?} ten_page_switches_2x4={ten_page_switches:?} ten_thumbs={ten_thumbs:?}"
    );
    println!(
        "[M2 CODEC 16x(306x396)] adaptive_png={adaptive_png_16:?} ({adaptive_bytes} B) fast_png={fast_png_16:?} ({fast_bytes} B) bgr_bmp={bmp_16:?} ({bmp_bytes} B)"
    );
    w.close(doc).unwrap();
}

#[cfg(unix)]
#[test]
#[ignore]
fn bench_m2_reconstruct_concurrency() {
    let dir = tempfile::TempDir::new().unwrap();
    let (helper, model) = create_mock_inpaint_helper(dir.path(), "0.35");

    let w = common::worker();
    let doc = w.new_document(240.0, 300.0, 1).unwrap();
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
    let doc = w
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
    let source = w.scan_edit_pages(doc.id, doc.revision).unwrap().source;
    let token = Arc::new(AtomicBool::new(false));
    let ocr_line = ::ocr::OcrLine {
        text: "Hello".into(),
        confidence: 0.99,
        quad: ::ocr::OcrQuad {
            top_left: [0.18, 0.27],
            top_right: [0.36, 0.27],
            bottom_left: [0.18, 0.315],
            bottom_right: [0.36, 0.315],
        },
        words: Vec::new(),
    };
    let target = w
        .prepare_scan_lines(doc.id, source, 0, vec![ocr_line], token.clone())
        .unwrap()
        .remove(0);
    assert!(target.info().reconstruct_background);

    let w_bg = w.clone();
    let doc_id = doc.id;
    let t_start = Instant::now();
    let handle = std::thread::spawn(move || {
        w_bg.reconstruct_scan_line(doc_id, target, helper, model, token)
    });

    std::thread::sleep(Duration::from_millis(40));
    let t_tile = Instant::now();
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
        .unwrap();
    let tile_elapsed = t_tile.elapsed();

    let t_info = Instant::now();
    let _info = w.info(doc.id).unwrap();
    let info_elapsed = t_info.elapsed();

    let recon_res = handle.join().unwrap().unwrap();
    let total_elapsed = t_start.elapsed();
    assert!(!tile.is_empty() && !recon_res.is_empty());
    println!(
        "[M2 RECONSTRUCT] tile_during_reconstruct={tile_elapsed:?} info_after_tile={info_elapsed:?} total={total_elapsed:?}"
    );
    w.close(doc.id).unwrap();
}

#[test]
#[ignore]
fn bench_m2_priority_preemption_and_cancellation() {
    let dir = tempfile::TempDir::new().unwrap();
    let path = build_dense_pdf(dir.path(), "prio_bench.pdf", 10);
    let w = common::worker();
    let doc = w.open(path, None).unwrap().id;
    let gen_atom = Arc::new(AtomicU64::new(1));

    // Hold worker briefly with a heavy high-zoom render so the 20 prefetch + 1 visible queue up together.
    let wh = w.clone();
    let hold = std::thread::spawn(move || {
        for _ in 0..2 {
            let _ = wh.render_tile_raw(TileRequest {
                doc,
                page: 0,
                scale: 12.0,
                x: 0,
                y: 0,
                w: 2048,
                h: 2048,
            });
        }
    });
    std::thread::sleep(Duration::from_millis(15));

    let mut handles = Vec::new();
    for i in 0..20u32 {
        let wc = w.clone();
        let ga = Arc::clone(&gen_atom);
        let page = i % 10;
        handles.push(std::thread::spawn(move || {
            let _ = wc.render_tile_raw_with_priority(
                TileRequest {
                    doc,
                    page,
                    scale: 2.0,
                    x: 0,
                    y: 0,
                    w: 1224,
                    h: 1584,
                },
                DocWorker::PRIORITY_PREFETCH,
                Some((ga, 1)),
            );
        }));
    }
    std::thread::sleep(Duration::from_millis(5));

    let t_vis = Instant::now();
    let vis = w
        .render_tile_raw_with_priority(
            TileRequest {
                doc,
                page: 0,
                scale: 1.0,
                x: 0,
                y: 0,
                w: 512,
                h: 512,
            },
            DocWorker::PRIORITY_VISIBLE,
            Some((Arc::clone(&gen_atom), 1)),
        )
        .unwrap();
    let vis_elapsed = t_vis.elapsed();
    assert_eq!(vis.width, 512);

    hold.join().unwrap();
    for h in handles {
        h.join().unwrap();
    }

    // Stale generation cancellation benchmark (20 stale requests)
    gen_atom.store(2, Ordering::Release);
    let t_cancel = Instant::now();
    for i in 0..20u32 {
        let res = w.render_tile_raw_with_priority(
            TileRequest {
                doc,
                page: i % 10,
                scale: 2.0,
                x: 0,
                y: 0,
                w: 1224,
                h: 1584,
            },
            DocWorker::PRIORITY_VISIBLE,
            Some((Arc::clone(&gen_atom), 1)),
        );
        assert!(matches!(res, Err(CoreError::Cancelled)));
    }
    let cancel_20 = t_cancel.elapsed();

    println!(
        "[M2 PRIORITY] visible_preempted_20_prefetch={vis_elapsed:?} cancel_20_stale={cancel_20:?}"
    );
    w.close(doc).unwrap();
}
