mod e2e_common;

use std::sync::{
    atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    Arc,
};
use std::time::{Duration, Instant};

use image::RgbaImage;
use pdf_core::{
    CoreError, DocInfo, DocWorker, NoteSpec, OcrPageResult, TileRequest, MAX_NEW_DOCUMENT_PAGES,
    MAX_PAGE_PT, MAX_SCALE, MAX_TILE_PX, MIN_PAGE_PT,
};
use tempfile::TempDir;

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

fn assert_page_revisions_isolated(before: &DocInfo, after: &DocInfo, edited: &[u32]) {
    let after_revs =
        e2e_common::page_revisions(after).expect("DocInfo::pageRevisions must be present");
    let before_revs =
        e2e_common::page_revisions(before).expect("DocInfo::pageRevisions must be present");
    assert_eq!(
        after_revs.len(),
        after.pages.len(),
        "pageRevisions length must match pages.len()"
    );
    assert_eq!(before_revs.len(), after_revs.len());
    for (page_idx, &after_rev) in after_revs.iter().enumerate() {
        if edited.contains(&(page_idx as u32)) {
            assert!(
                after_rev > before_revs[page_idx],
                "edited page {page_idx} revision did not bump: {} -> {after_rev}",
                before_revs[page_idx],
            );
        } else {
            assert_eq!(
                after_rev, before_revs[page_idx],
                "unaffected page {page_idx} revision changed: {} -> {after_rev}",
                before_revs[page_idx],
            );
        }
    }
}

fn assert_page_revisions_structural(before: &DocInfo, after: &DocInfo) {
    let after_revs = e2e_common::page_revisions(after)
        .expect("DocInfo::pageRevisions must be present on structural ops");
    let before_revs = e2e_common::page_revisions(before)
        .expect("DocInfo::pageRevisions must be present on structural ops");
    assert_eq!(after_revs.len(), after.pages.len());
    assert!(
        after.revision > before.revision,
        "structural op did not bump document revision: {} -> {}",
        before.revision,
        after.revision
    );
    assert!(
        after_revs.iter().all(|&r| r == after.revision),
        "structural op must set all pageRevisions to doc revision {}: before={before_revs:?} after={after_revs:?}",
        after.revision
    );
}

// ============================================================================
// F1: Cargo Dev Profile / Codec & lopdf Throughput & Validation
// ============================================================================

#[test]
fn f1_t1_multipage_lopdf_open_save_reopen_roundtrip() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let src = e2e_common::multi_page_text_vector_pdf(dir.path(), "mp20.pdf", 20, true);
    let doc = w.open(src, None).unwrap();
    assert_eq!(doc.pages.len(), 20);
    let out = dir.path().join("mp20_saved.pdf");
    w.save_as(doc.id, out.clone()).unwrap();
    w.close(doc.id).unwrap();

    let reopened = w.open(out, None).unwrap();
    assert_eq!(reopened.pages.len(), 20);
    let hits = w.search(reopened.id, "marker_19".into()).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].page, 19);
    w.close(reopened.id).unwrap();
}

#[test]
fn f1_t1_high_res_png_scan_place_and_render_roundtrip() {
    let w = e2e_common::worker();
    let doc = e2e_common::high_dpi_scan_doc(&w, 1);
    let png = w.render_tile(tile(doc.id, 0, 1.0, 0, 0, 612, 792)).unwrap();
    assert!(e2e_common::is_png_bytes(&png));
    assert_eq!(e2e_common::png_dims(&png), (612, 792));
    assert!(e2e_common::dark_pixel_count(&png) > 100);
    w.close(doc.id).unwrap();
}

#[test]
fn f1_t1_jpeg_passthrough_scan_place_and_save() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let doc = w.new_document(612.0, 792.0, 1).unwrap();
    let jpg = e2e_common::make_scan_jpeg(800, 1000, [242, 238, 228]);
    let edited = w
        .place_image(
            doc.id,
            0,
            doc.revision,
            e2e_common::rect(0.0, 0.0, 612.0, 792.0),
            jpg,
        )
        .unwrap()
        .info;
    let out = dir.path().join("jpeg_scan.pdf");
    w.save_as(edited.id, out.clone()).unwrap();
    w.close(edited.id).unwrap();

    let reopened = w.open(out, None).unwrap();
    let png = w
        .render_tile(tile(reopened.id, 0, 1.0, 0, 0, 612, 792))
        .unwrap();
    assert_eq!(e2e_common::png_dims(&png), (612, 792));
    assert!(e2e_common::dark_pixel_count(&png) > 50);
    w.close(reopened.id).unwrap();
}

#[test]
fn f1_t1_flate_stream_search_and_render() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("text_blocks.pdf"), None)
        .unwrap();
    assert!(!doc.pages.is_empty());
    let blocks = w.text_blocks(doc.id, 0).unwrap();
    assert!(!blocks.is_empty());
    let png = w.render_tile(tile(doc.id, 0, 1.0, 0, 0, 512, 512)).unwrap();
    assert!(e2e_common::is_png_bytes(&png));
    assert!(e2e_common::dark_pixel_count(&png) > 0);
    w.close(doc.id).unwrap();
}

#[test]
fn f1_t1_cargo_dev_profile_opt_level_contract() {
    let manifest_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../Cargo.toml");
    let toml_text = std::fs::read_to_string(&manifest_path).expect("read workspace Cargo.toml");
    for pkg in ["image", "miniz_oxide", "flate2", "png", "lopdf"] {
        let header = format!("[profile.dev.package.{pkg}]");
        let idx = toml_text
            .find(&header)
            .unwrap_or_else(|| panic!("Cargo.toml missing {header}"));
        let after_header = &toml_text[idx + header.len()..];
        let end = after_header
            .find("\n[")
            .map(|rel| idx + header.len() + rel)
            .unwrap_or(toml_text.len());
        let section = &toml_text[idx..end];
        assert!(
            section.contains("opt-level = 3"),
            "expected opt-level = 3 under {header}, found: {section}"
        );
    }
}

#[test]
fn f1_t2_corrupt_and_truncated_pdfs_rejected() {
    let w = e2e_common::worker();
    assert!(matches!(
        w.open(e2e_common::fixture("not_a_pdf.pdf"), None),
        Err(CoreError::InvalidPdf(_))
    ));
    assert!(matches!(
        w.open(e2e_common::fixture("truncated.pdf"), None),
        Err(CoreError::InvalidPdf(_))
    ));
    assert!(matches!(
        w.open(
            std::path::PathBuf::from("/nonexistent/e2e/missing.pdf"),
            None
        ),
        Err(CoreError::Io(_))
    ));
}

#[test]
fn f1_t2_invalid_image_bytes_rejected_unchanged() {
    let w = e2e_common::worker();
    let doc = w.new_document(612.0, 792.0, 1).unwrap();
    let res = w.place_image(
        doc.id,
        0,
        doc.revision,
        e2e_common::rect(10.0, 10.0, 100.0, 100.0),
        b"not-an-image".to_vec(),
    );
    assert!(matches!(res, Err(CoreError::InvalidRequest(_))));
    let after = w.info(doc.id).unwrap();
    assert_eq!(after.revision, doc.revision);
    assert!(!after.dirty);
    w.close(doc.id).unwrap();
}

#[test]
fn f1_t2_page_size_bounds_enforced() {
    let w = e2e_common::worker();
    let min_doc = w.new_document(MIN_PAGE_PT, MIN_PAGE_PT, 1).unwrap();
    w.close(min_doc.id).unwrap();
    let max_doc = w.new_document(MAX_PAGE_PT, MAX_PAGE_PT, 1).unwrap();
    w.close(max_doc.id).unwrap();

    for (width, height) in [
        (MIN_PAGE_PT - 0.5, 100.0),
        (100.0, MAX_PAGE_PT + 1.0),
        (f32::NAN, 100.0),
        (100.0, f32::INFINITY),
    ] {
        assert!(matches!(
            w.new_document(width, height, 1),
            Err(CoreError::InvalidRequest(_))
        ));
    }
}

#[test]
fn f1_t2_new_document_max_pages_boundary() {
    let w = e2e_common::worker();
    let ok = w
        .new_document(612.0, 792.0, MAX_NEW_DOCUMENT_PAGES)
        .unwrap();
    assert_eq!(ok.pages.len(), MAX_NEW_DOCUMENT_PAGES as usize);
    w.close(ok.id).unwrap();

    assert!(matches!(
        w.new_document(612.0, 792.0, 0),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        w.new_document(612.0, 792.0, MAX_NEW_DOCUMENT_PAGES + 1),
        Err(CoreError::InvalidRequest(_))
    ));
}

#[test]
fn f1_t2_encrypted_pdf_auth_and_save_roundtrip() {
    let w = e2e_common::worker();
    assert!(matches!(
        w.open(e2e_common::fixture("encrypted.pdf"), None),
        Err(CoreError::PasswordRequired)
    ));
    assert!(matches!(
        w.open(e2e_common::fixture("encrypted.pdf"), Some("wrong".into())),
        Err(CoreError::WrongPassword)
    ));
    let doc = w
        .open(e2e_common::fixture("encrypted.pdf"), Some("secret".into()))
        .unwrap();
    assert!(doc.encrypted);
    let png = w.render_tile(tile(doc.id, 0, 1.0, 0, 0, 512, 512)).unwrap();
    assert!(e2e_common::is_png_bytes(&png));

    let dir = TempDir::new().unwrap();
    let out = dir.path().join("encrypted_copy.pdf");
    let outcome = w.save_as(doc.id, out.clone()).unwrap();
    assert!(!outcome.encryption_dropped);
    w.close(doc.id).unwrap();

    assert!(matches!(
        w.open(out.clone(), None),
        Err(CoreError::PasswordRequired)
    ));
    let reopened = w.open(out, Some("secret".into())).unwrap();
    assert!(reopened.encrypted);
    assert_eq!(reopened.pages.len(), 3);
    w.close(reopened.id).unwrap();
}

// ============================================================================
// F2: PDFium Page/Raster Caching + Tile Sizing + High-Zoom Clipped Fallback
// ============================================================================

#[test]
fn f2_t1_repeated_tile_renders_are_pixel_identical() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    let first =
        e2e_common::decode_png(&w.render_tile(tile(doc.id, 0, 1.5, 0, 0, 512, 512)).unwrap());
    let second =
        e2e_common::decode_png(&w.render_tile(tile(doc.id, 0, 1.5, 0, 0, 512, 512)).unwrap());
    assert_eq!(first, second);
    w.close(doc.id).unwrap();
}

#[test]
fn f2_t1_tiled_grid_composes_to_full_page_render() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    let full = e2e_common::render_full_page(&w, doc.id, 0, 2.0);
    assert_eq!(full.dimensions(), (1224, 1584));

    let mut stitched = RgbaImage::new(1224, 1584);
    for y in [0, 512, 1024, 1536] {
        for x in [0, 512, 1024] {
            let png = w.render_tile(tile(doc.id, 0, 2.0, x, y, 512, 512)).unwrap();
            let part = e2e_common::decode_png(&png);
            image::imageops::replace(&mut stitched, &part, i64::from(x), i64::from(y));
        }
    }
    assert!(e2e_common::max_channel_diff(&full, &stitched) <= 2);
    w.close(doc.id).unwrap();
}

#[test]
fn f2_t1_rotated_and_cropped_pages_render_consistently() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let pdf = e2e_common::make_lopdf_mixed_pdf(dir.path(), "rot.pdf", 4, true);
    let doc = w.open(pdf, None).unwrap();
    for (page_idx, expected_dims) in [
        (0, (612, 792)),
        (1, (792, 612)),
        (2, (612, 792)),
        (3, (792, 612)),
    ] {
        let full = e2e_common::render_full_page(&w, doc.id, page_idx, 1.0);
        assert_eq!(full.dimensions(), expected_dims);
        let top_left = e2e_common::decode_png(
            &w.render_tile(tile(doc.id, page_idx, 1.0, 0, 0, 256, 256))
                .unwrap(),
        );
        let cropped = image::imageops::crop_imm(&full, 0, 0, 256, 256).to_image();
        assert!(e2e_common::max_channel_diff(&top_left, &cropped) <= 2);
    }
    w.close(doc.id).unwrap();

    // Genuine /CropBox [72 100 500 700] (428 x 600 pt) combined with /Rotate 0/90/180/270
    let crop = [72_i64, 100, 500, 700];
    let mut blue_quadrants = Vec::new();
    for rotate in [0_i64, 90, 180, 270] {
        let crop_pdf = e2e_common::cropped_rotated_pdf(
            dir.path(),
            &format!("crop_rot_{rotate}.pdf"),
            rotate,
            crop,
        );
        let cdoc = w.open(crop_pdf, None).unwrap();
        let expected_dims = if rotate % 180 == 0 {
            (428, 600)
        } else {
            (600, 428)
        };
        let full = e2e_common::render_full_page(&w, cdoc.id, 0, 1.0);
        assert_eq!(full.dimensions(), expected_dims);
        let sub_tile = e2e_common::decode_png(
            &w.render_tile(tile(cdoc.id, 0, 1.0, 40, 40, 200, 200))
                .unwrap(),
        );
        let expected_sub = image::imageops::crop_imm(&full, 40, 40, 200, 200).to_image();
        assert!(e2e_common::max_channel_diff(&sub_tile, &expected_sub) <= 2);
        // Verify red square drawn at (10,10) in MediaBox outside CropBox never leaks into rendered page
        let has_red_leak = full
            .pixels()
            .any(|p| p.0[0] > 200 && p.0[1] < 60 && p.0[2] < 60);
        assert!(
            !has_red_leak,
            "content outside CropBox leaked into rotate={rotate}"
        );

        // Verify both asymmetric interior CropBox shapes (blue box + green stripe) actually render
        // and the blue box's centroid shifts into a distinct quadrant for each rotation.
        let mut blue_count = 0_u64;
        let mut blue_sum_x = 0_u64;
        let mut blue_sum_y = 0_u64;
        let mut green_count = 0_u64;
        for (x, y, p) in full.enumerate_pixels() {
            if p.0[2] > 180 && p.0[0] < 60 && p.0[1] < 120 {
                blue_count += 1;
                blue_sum_x += u64::from(x);
                blue_sum_y += u64::from(y);
            } else if p.0[1] > 140 && p.0[0] < 60 && p.0[2] < 100 {
                green_count += 1;
            }
        }
        assert!(
            blue_count >= 3000,
            "expected blue box inside CropBox for rotate={rotate}, got {blue_count} px"
        );
        assert!(
            green_count >= 1200,
            "expected green stripe inside CropBox for rotate={rotate}, got {green_count} px"
        );
        let cx = (blue_sum_x as f64) / (blue_count as f64);
        let cy = (blue_sum_y as f64) / (blue_count as f64);
        let (w_px, h_px) = expected_dims;
        blue_quadrants.push((cx < f64::from(w_px) * 0.5, cy < f64::from(h_px) * 0.5));
        w.close(cdoc.id).unwrap();
    }
    assert_eq!(
        blue_quadrants,
        vec![(true, false), (true, true), (false, true), (false, false)],
        "blue box quadrant did not rotate cleanly across 0/90/180/270: {blue_quadrants:?}"
    );
}

#[test]
fn f2_t1_multi_page_lru_switching_preserves_distinctness() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let pdf = e2e_common::make_lopdf_mixed_pdf(dir.path(), "lru12.pdf", 12, false);
    let doc = w.open(pdf, None).unwrap();
    let mut rendered = Vec::new();
    for p in 0..12 {
        let img = e2e_common::render_full_page(&w, doc.id, p, 1.0);
        rendered.push(img);
    }
    // Re-visit pages in reverse order (stresses any small page-handle/raster LRU)
    for p in (0..12).rev() {
        let again = e2e_common::render_full_page(&w, doc.id, p, 1.0);
        assert_eq!(again, rendered[p as usize], "page {p} changed on re-visit");
    }
    assert_ne!(rendered[0], rendered[1]);
    w.close(doc.id).unwrap();
}

#[test]
fn f2_t1_high_zoom_clipped_tile_renders_accurately() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    // scale = 8.0 => 4896 x 6336 px (above 16 MP full-page raster pixel cap)
    let tile_a_bytes = w
        .render_tile(tile(doc.id, 0, 8.0, 500, 400, 512, 512))
        .unwrap();
    assert!(
        e2e_common::dark_pixel_count(&tile_a_bytes) > 0,
        "high-zoom clipped tile must contain non-blank rendered content"
    );
    let tile_a = e2e_common::decode_png(&tile_a_bytes);
    let tile_b = e2e_common::decode_png(
        &w.render_tile(tile(doc.id, 0, 8.0, 500, 400, 512, 512))
            .unwrap(),
    );
    assert_eq!(tile_a.dimensions(), (512, 512));
    assert_eq!(tile_a, tile_b);
    let mut stitched = RgbaImage::new(512, 512);
    for dy in [0_u32, 256] {
        for dx in [0_u32, 256] {
            let sub = e2e_common::decode_png(
                &w.render_tile(tile(doc.id, 0, 8.0, 500 + dx, 400 + dy, 256, 256))
                    .unwrap(),
            );
            image::imageops::replace(&mut stitched, &sub, i64::from(dx), i64::from(dy));
        }
    }
    assert!(e2e_common::max_channel_diff(&tile_a, &stitched) <= 2);
    w.close(doc.id).unwrap();
}

#[test]
fn f2_t2_cache_invalidated_on_edit_undo_redo() {
    let w = e2e_common::worker();
    let doc = w.new_document(612.0, 792.0, 1).unwrap();
    let before = e2e_common::render_full_page(&w, doc.id, 0, 1.0);
    let edited = w
        .insert_text_block(
            doc.id,
            0,
            doc.revision,
            e2e_common::rect(72.0, 72.0, 300.0, 40.0),
            e2e_common::para_doc("Cache invalidation check"),
        )
        .unwrap()
        .info;
    let after_edit = e2e_common::render_full_page(&w, edited.id, 0, 1.0);
    assert_ne!(before, after_edit);

    w.undo(edited.id).unwrap();
    let after_undo = e2e_common::render_full_page(&w, edited.id, 0, 1.0);
    assert_eq!(before, after_undo);

    w.redo(edited.id).unwrap();
    let after_redo = e2e_common::render_full_page(&w, edited.id, 0, 1.0);
    assert_eq!(after_edit, after_redo);
    w.close(doc.id).unwrap();
}

#[test]
fn f2_t2_edge_overhang_tiles_clipped_to_page_bounds() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    let png = w
        .render_tile(tile(doc.id, 0, 1.0, 512, 512, 512, 512))
        .unwrap();
    assert_eq!(e2e_common::png_dims(&png), (100, 280));
    w.close(doc.id).unwrap();
}

#[test]
fn f2_t2_scale_and_tile_size_boundaries() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    let max_tile = w
        .render_tile(tile(doc.id, 0, MAX_SCALE, 0, 0, MAX_TILE_PX, MAX_TILE_PX))
        .unwrap();
    assert_eq!(e2e_common::png_dims(&max_tile), (MAX_TILE_PX, MAX_TILE_PX));

    for bad in [
        tile(doc.id, 0, 0.0, 0, 0, 64, 64),
        tile(doc.id, 0, -1.0, 0, 0, 64, 64),
        tile(doc.id, 0, MAX_SCALE + 0.1, 0, 0, 64, 64),
        tile(doc.id, 0, f32::NAN, 0, 0, 64, 64),
        tile(doc.id, 0, 1.0, 0, 0, 0, 64),
        tile(doc.id, 0, 1.0, 0, 0, 64, 0),
        tile(doc.id, 0, 1.0, 0, 0, MAX_TILE_PX + 1, 64),
    ] {
        assert!(matches!(
            w.render_tile(bad),
            Err(CoreError::InvalidRequest(_))
        ));
    }
    w.close(doc.id).unwrap();
}

#[test]
fn f2_t2_tile_origin_outside_page_or_bad_page_rejected() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    assert!(matches!(
        w.render_tile(tile(doc.id, 0, 1.0, 612, 0, 64, 64)),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        w.render_tile(tile(doc.id, 0, 1.0, 0, 792, 64, 64)),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        w.render_tile(tile(doc.id, 3, 1.0, 0, 0, 64, 64)),
        Err(CoreError::PageOutOfRange { page: 3, count: 3 })
    ));
    w.close(doc.id).unwrap();
}

#[test]
fn f2_t2_closed_or_unknown_doc_rejected() {
    let w = e2e_common::worker();
    let doc = w.new_document(612.0, 792.0, 1).unwrap();
    let id = doc.id;
    w.close(id).unwrap();
    assert!(matches!(
        w.render_tile(tile(id, 0, 1.0, 0, 0, 64, 64)),
        Err(CoreError::UnknownDoc(_))
    ));
    assert!(matches!(
        w.render_thumbnail(id, 0, 160),
        Err(CoreError::UnknownDoc(_))
    ));
}

// ============================================================================
// F3: Off-Worker Parallel Image Encoding
// ============================================================================

#[test]
fn f3_t1_tile_and_thumbnail_produce_valid_pngs() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    let req = tile(doc.id, 0, 1.0, 0, 0, 612, 792);
    let tile_png = w.render_tile(req).unwrap();
    let tile_raw = w.render_tile_raw(req).unwrap().into_rgb_image().unwrap();
    let thumb_png = w.render_thumbnail(doc.id, 0, 160).unwrap();
    let thumb_raw = w
        .render_thumbnail_raw(doc.id, 0, 160)
        .unwrap()
        .into_rgb_image()
        .unwrap();
    assert!(e2e_common::is_png_bytes(&tile_png));
    assert!(e2e_common::is_png_bytes(&thumb_png));
    assert_eq!(e2e_common::png_dims(&tile_png), (612, 792));
    assert_eq!(e2e_common::png_dims(&thumb_png), (124, 160));
    assert_eq!(
        image::load_from_memory(&tile_png).unwrap().to_rgb8(),
        tile_raw
    );
    assert_eq!(
        image::load_from_memory(&thumb_png).unwrap().to_rgb8(),
        thumb_raw
    );
    w.close(doc.id).unwrap();
}

#[test]
fn f3_t1_concurrent_threads_render_tiles_and_thumbnails_in_parallel() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let pdf = e2e_common::multi_page_text_vector_pdf(dir.path(), "par.pdf", 6, false);
    let doc = w.open(pdf, None).unwrap();

    let expected_tiles: Vec<RgbaImage> = (0..6)
        .map(|p| e2e_common::render_full_page(&w, doc.id, p, 1.0))
        .collect();

    std::thread::scope(|s| {
        let mut handles = Vec::new();
        for p in 0..6u32 {
            let wc = w.clone();
            let id = doc.id;
            handles.push(s.spawn(move || {
                let t = wc.render_tile(tile(id, p, 1.0, 0, 0, 612, 792)).unwrap();
                let th = wc.render_thumbnail(id, p, 160).unwrap();
                (p, t, th)
            }));
        }
        for h in handles {
            let (p, t, th) = h.join().unwrap();
            assert!(e2e_common::is_png_bytes(&t));
            assert!(e2e_common::is_png_bytes(&th));
            assert_eq!(e2e_common::decode_png(&t), expected_tiles[p as usize]);
            assert_eq!(e2e_common::png_dims(&th), (124, 160));
        }
    });

    w.close(doc.id).unwrap();
}

#[test]
fn f3_t1_thumbnail_longest_side_portrait_landscape_square() {
    let w = e2e_common::worker();
    let portrait = w.new_document(600.0, 900.0, 1).unwrap();
    let landscape = w.new_document(900.0, 600.0, 1).unwrap();
    let square = w.new_document(500.0, 500.0, 1).unwrap();

    assert_eq!(
        e2e_common::png_dims(&w.render_thumbnail(portrait.id, 0, 150).unwrap()),
        (100, 150)
    );
    assert_eq!(
        e2e_common::png_dims(&w.render_thumbnail(landscape.id, 0, 150).unwrap()),
        (150, 100)
    );
    assert_eq!(
        e2e_common::png_dims(&w.render_thumbnail(square.id, 0, 150).unwrap()),
        (150, 150)
    );

    w.close(portrait.id).unwrap();
    w.close(landscape.id).unwrap();
    w.close(square.id).unwrap();
}

#[test]
fn f3_t1_mixed_scan_vector_text_encodes_accurately() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let pdf = e2e_common::mixed_document_pdf(&w, dir.path(), "mixed.pdf");
    let doc = w.open(pdf, None).unwrap();
    for page in 0..3u32 {
        let thumb = w.render_thumbnail(doc.id, page, 160).unwrap();
        assert!(e2e_common::is_png_bytes(&thumb));
        assert!(e2e_common::dark_pixel_count(&thumb) > 0);
    }
    w.close(doc.id).unwrap();
}

#[test]
fn f3_t1_two_open_docs_render_concurrently_without_crosstalk() {
    let w = e2e_common::worker();
    let a = w.new_document(400.0, 400.0, 1).unwrap();
    let b = w.new_document(400.0, 400.0, 1).unwrap();
    let a = w
        .insert_text_block(
            a.id,
            0,
            a.revision,
            e2e_common::rect(40.0, 40.0, 300.0, 60.0),
            e2e_common::para_doc("Document Alpha Only"),
        )
        .unwrap()
        .info;
    let b = w
        .insert_text_block(
            b.id,
            0,
            b.revision,
            e2e_common::rect(40.0, 220.0, 300.0, 60.0),
            e2e_common::para_doc("Document Beta Only"),
        )
        .unwrap()
        .info;

    let expected_a = e2e_common::render_full_page(&w, a.id, 0, 1.0);
    let expected_b = e2e_common::render_full_page(&w, b.id, 0, 1.0);
    assert_ne!(expected_a, expected_b);

    std::thread::scope(|s| {
        let h1 = s.spawn(|| {
            for _ in 0..4 {
                assert_eq!(e2e_common::render_full_page(&w, a.id, 0, 1.0), expected_a);
            }
        });
        let h2 = s.spawn(|| {
            for _ in 0..4 {
                assert_eq!(e2e_common::render_full_page(&w, b.id, 0, 1.0), expected_b);
            }
        });
        h1.join().unwrap();
        h2.join().unwrap();
    });

    w.close(a.id).unwrap();
    w.close(b.id).unwrap();
}

#[test]
fn f3_t2_thumbnail_max_px_boundaries() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    assert_eq!(
        e2e_common::png_dims(&w.render_thumbnail(doc.id, 0, 1).unwrap()),
        (1, 1)
    );
    let max_thumb = w.render_thumbnail(doc.id, 0, MAX_TILE_PX).unwrap();
    assert_eq!(e2e_common::png_dims(&max_thumb).1, MAX_TILE_PX);

    assert!(matches!(
        w.render_thumbnail(doc.id, 0, 0),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        w.render_thumbnail(doc.id, 0, MAX_TILE_PX + 1),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        w.render_thumbnail(doc.id, 9, 160),
        Err(CoreError::PageOutOfRange { page: 9, count: 3 })
    ));
    w.close(doc.id).unwrap();
}

#[test]
fn f3_t2_min_page_size_and_1x1_tile_encode() {
    let w = e2e_common::worker();
    let doc = w.new_document(MIN_PAGE_PT, MIN_PAGE_PT, 1).unwrap();
    let tile_png = w.render_tile(tile(doc.id, 0, 1.0, 0, 0, 1, 1)).unwrap();
    assert_eq!(e2e_common::png_dims(&tile_png), (1, 1));
    let thumb_png = w.render_thumbnail(doc.id, 0, 1).unwrap();
    assert_eq!(e2e_common::png_dims(&thumb_png), (1, 1));
    w.close(doc.id).unwrap();
}

#[test]
fn f3_t2_high_entropy_patterned_scan_encodes_cleanly() {
    let w = e2e_common::worker();
    let (doc, _) = e2e_common::tinted_multiline_scan(&w, [238, 226, 180], true);
    let png = w.render_tile(tile(doc.id, 0, 2.0, 0, 0, 480, 600)).unwrap();
    assert!(e2e_common::is_png_bytes(&png));
    assert_eq!(e2e_common::png_dims(&png), (480, 600));
    w.close(doc.id).unwrap();
}

#[test]
fn f3_t2_closing_sibling_doc_does_not_affect_active_renders() {
    let w = e2e_common::worker();
    let a = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    let b = w.new_document(300.0, 300.0, 1).unwrap();
    let before = e2e_common::render_full_page(&w, a.id, 0, 1.0);
    w.close(b.id).unwrap();
    let after = e2e_common::render_full_page(&w, a.id, 0, 1.0);
    assert_eq!(before, after);
    w.close(a.id).unwrap();
}

#[test]
fn f3_t2_unicode_filepath_render_and_save() {
    let (dir, src) = e2e_common::copy_to_temp("three_pages.pdf", "Рахунок_тест_01.pdf");
    let w = e2e_common::worker();
    let doc = w.open(src, None).unwrap();
    let png = w.render_thumbnail(doc.id, 0, 160).unwrap();
    assert!(e2e_common::is_png_bytes(&png));
    assert_eq!(e2e_common::png_dims(&png), (124, 160));

    let saved = dir.path().join("Збережений_рахунок_02.pdf");
    w.save_as(doc.id, saved.clone()).unwrap();
    w.close(doc.id).unwrap();

    let reopened = w.open(saved, None).unwrap();
    assert_eq!(reopened.pages.len(), doc.pages.len());
    let reopened_png = w.render_thumbnail(reopened.id, 0, 160).unwrap();
    assert!(e2e_common::is_png_bytes(&reopened_png));
    assert_eq!(e2e_common::png_dims(&reopened_png), (124, 160));
    assert!(
        e2e_common::max_channel_diff(
            &e2e_common::decode_png(&png),
            &e2e_common::decode_png(&reopened_png),
        ) <= 2
    );
    w.close(reopened.id).unwrap();
}

// ============================================================================
// F4: Client & Backend Tile Caching & Key Isolation
// ============================================================================

#[test]
fn f4_t1_identical_tile_requests_consistent() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    let req = tile(doc.id, 0, 1.25, 10, 20, 300, 300);
    let a = e2e_common::decode_png(&w.render_tile(req).unwrap());
    let b = e2e_common::decode_png(&w.render_tile(req).unwrap());
    assert_eq!(a, b);
    w.close(doc.id).unwrap();
}

#[test]
fn f4_t1_identical_thumbnail_requests_consistent() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    let a = e2e_common::decode_png(&w.render_thumbnail(doc.id, 1, 200).unwrap());
    let b = e2e_common::decode_png(&w.render_thumbnail(doc.id, 1, 200).unwrap());
    assert_eq!(a, b);
    w.close(doc.id).unwrap();
}

#[test]
fn f4_t1_distinct_scales_do_not_collide() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    let s1 = w.render_tile(tile(doc.id, 0, 1.0, 0, 0, 256, 256)).unwrap();
    let s2 = w.render_tile(tile(doc.id, 0, 2.0, 0, 0, 256, 256)).unwrap();
    assert_ne!(e2e_common::decode_png(&s1), e2e_common::decode_png(&s2));
    w.close(doc.id).unwrap();
}

#[test]
fn f4_t1_distinct_pages_do_not_collide() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    let p0 = e2e_common::decode_png(&w.render_thumbnail(doc.id, 0, 160).unwrap());
    let p1 = e2e_common::decode_png(&w.render_thumbnail(doc.id, 1, 160).unwrap());
    assert_ne!(p0.dimensions(), p1.dimensions());
    w.close(doc.id).unwrap();

    // Equal-sized pages (612 x 792) with distinct content must also produce distinct pixels
    let dir = TempDir::new().unwrap();
    let eq_pdf = e2e_common::make_lopdf_mixed_pdf(dir.path(), "two_equal.pdf", 2, false);
    let eq_doc = w.open(eq_pdf, None).unwrap();
    let th0 = e2e_common::decode_png(&w.render_thumbnail(eq_doc.id, 0, 160).unwrap());
    let th1 = e2e_common::decode_png(&w.render_thumbnail(eq_doc.id, 1, 160).unwrap());
    assert_eq!(th0.dimensions(), th1.dimensions());
    assert_ne!(
        th0, th1,
        "equal-sized thumbnails for distinct pages collided"
    );
    let t0 = e2e_common::decode_png(
        &w.render_tile(tile(eq_doc.id, 0, 1.0, 0, 0, 612, 792))
            .unwrap(),
    );
    let t1 = e2e_common::decode_png(
        &w.render_tile(tile(eq_doc.id, 1, 1.0, 0, 0, 612, 792))
            .unwrap(),
    );
    assert_eq!(t0.dimensions(), t1.dimensions());
    assert_ne!(t0, t1, "equal-sized tiles for distinct pages collided");
    w.close(eq_doc.id).unwrap();
}

#[test]
fn f4_t1_reopened_doc_does_not_hit_stale_closed_doc_cache() {
    let w = e2e_common::worker();
    let doc_a = w.new_document(400.0, 400.0, 1).unwrap();
    let doc_a = w
        .insert_text_block(
            doc_a.id,
            0,
            doc_a.revision,
            e2e_common::rect(40.0, 40.0, 300.0, 60.0),
            e2e_common::para_doc("First Session Doc"),
        )
        .unwrap()
        .info;
    let img_a = e2e_common::render_full_page(&w, doc_a.id, 0, 1.0);
    w.close(doc_a.id).unwrap();

    let doc_b = w.new_document(400.0, 400.0, 1).unwrap();
    let img_b = e2e_common::render_full_page(&w, doc_b.id, 0, 1.0);
    assert_ne!(img_a, img_b);
    w.close(doc_b.id).unwrap();
}

#[test]
fn f4_t2_many_distinct_tiles_and_thumbnails_bounded() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let pdf = e2e_common::multi_page_text_vector_pdf(dir.path(), "many.pdf", 25, false);
    let doc = w.open(pdf, None).unwrap();
    for p in 0..25u32 {
        let th = w.render_thumbnail(doc.id, p, 120).unwrap();
        assert_eq!(e2e_common::png_dims(&th).1, 120);
        let t = w.render_tile(tile(doc.id, p, 1.0, 0, 0, 256, 256)).unwrap();
        assert_eq!(e2e_common::png_dims(&t), (256, 256));
    }
    w.close(doc.id).unwrap();
}

#[test]
fn f4_t2_annotation_and_text_edit_immediately_visible_in_renders() {
    let w = e2e_common::worker();
    let doc = w.new_document(612.0, 792.0, 1).unwrap();
    let baseline = e2e_common::render_full_page(&w, doc.id, 0, 1.0);
    let noted = w
        .add_note(
            doc.id,
            0,
            doc.revision,
            NoteSpec {
                point: (100.0, 100.0),
                contents: "Note visible".into(),
                color: [255, 200, 0],
            },
        )
        .unwrap()
        .info;
    let after_note = e2e_common::render_full_page(&w, noted.id, 0, 1.0);
    assert_ne!(baseline, after_note);

    let texted = w
        .insert_text_block(
            noted.id,
            0,
            noted.revision,
            e2e_common::rect(100.0, 200.0, 300.0, 50.0),
            e2e_common::para_doc("Text visible"),
        )
        .unwrap()
        .info;
    let after_text = e2e_common::render_full_page(&w, texted.id, 0, 1.0);
    assert_ne!(after_note, after_text);
    w.close(texted.id).unwrap();
}

#[test]
fn f4_t2_fractional_scale_values_produce_exact_dimensions() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    for scale in [0.37_f32, 1.333_f32, 2.5_f32] {
        let exp_w = (612.0 * scale).ceil() as u32;
        let exp_h = (792.0 * scale).ceil() as u32;
        let img = e2e_common::render_full_page(&w, doc.id, 0, scale);
        assert_eq!(img.dimensions(), (exp_w, exp_h));
    }
    w.close(doc.id).unwrap();
}

#[test]
fn f4_t2_save_as_preserves_render_consistency() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let doc = w.new_document(612.0, 792.0, 1).unwrap();
    let edited = w
        .insert_text_block(
            doc.id,
            0,
            doc.revision,
            e2e_common::rect(72.0, 72.0, 300.0, 40.0),
            e2e_common::para_doc("Saved render match"),
        )
        .unwrap()
        .info;
    let before_save = e2e_common::render_full_page(&w, edited.id, 0, 1.0);
    let out = dir.path().join("saved_match.pdf");
    w.save_as(edited.id, out.clone()).unwrap();
    let after_save = e2e_common::render_full_page(&w, edited.id, 0, 1.0);
    assert_eq!(before_save, after_save);
    w.close(edited.id).unwrap();

    let reopened = w.open(out, None).unwrap();
    let after_reopen = e2e_common::render_full_page(&w, reopened.id, 0, 1.0);
    assert!(e2e_common::max_channel_diff(&before_save, &after_reopen) <= 2);
    w.close(reopened.id).unwrap();
}

#[test]
fn f4_t2_failed_tile_request_does_not_poison_subsequent_valid_tile() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    assert!(w.render_tile(tile(doc.id, 0, 0.0, 0, 0, 64, 64)).is_err());
    assert!(w.render_tile(tile(doc.id, 99, 1.0, 0, 0, 64, 64)).is_err());
    let ok = w.render_tile(tile(doc.id, 0, 1.0, 0, 0, 512, 512)).unwrap();
    assert_eq!(e2e_common::png_dims(&ok), (512, 512));
    w.close(doc.id).unwrap();
}

// ============================================================================
// F5: Priority Scheduling, Concurrency & Cancellation
// ============================================================================

#[test]
fn f5_t1_concurrent_tile_and_thumbnail_burst_completes() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let pdf = e2e_common::multi_page_text_vector_pdf(dir.path(), "burst.pdf", 12, false);
    let doc = w.open(pdf, None).unwrap();

    std::thread::scope(|s| {
        let mut handles = Vec::new();
        for p in 0..12u32 {
            let wc = w.clone();
            let id = doc.id;
            handles.push(s.spawn(move || {
                let th = wc.render_thumbnail(id, p, 160).unwrap();
                let tl = wc.render_tile(tile(id, p, 1.0, 0, 0, 512, 512)).unwrap();
                assert!(e2e_common::is_png_bytes(&th));
                assert!(e2e_common::is_png_bytes(&tl));
            }));
        }
        for h in handles {
            h.join().unwrap();
        }
    });
    w.close(doc.id).unwrap();
}

#[test]
fn f5_t1_interleaved_info_search_render_succeed() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    std::thread::scope(|s| {
        let h_info = s.spawn(|| {
            for _ in 0..10 {
                assert_eq!(w.info(doc.id).unwrap().pages.len(), 3);
            }
        });
        let h_search = s.spawn(|| {
            for _ in 0..5 {
                assert_eq!(w.search(doc.id, "alpha".into()).unwrap().len(), 2);
            }
        });
        let h_render = s.spawn(|| {
            for p in 0..3u32 {
                let png = w.render_tile(tile(doc.id, p, 1.0, 0, 0, 256, 256)).unwrap();
                assert_eq!(e2e_common::png_dims(&png), (256, 256));
            }
        });
        h_info.join().unwrap();
        h_search.join().unwrap();
        h_render.join().unwrap();
    });
    w.close(doc.id).unwrap();
}

#[test]
fn f5_t1_visible_tiles_under_thumbnail_burst() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let pdf = e2e_common::make_lopdf_mixed_pdf(dir.path(), "thumb_burst.pdf", 30, false);
    let doc = w.open(pdf, None).unwrap();
    let heavy_doc = e2e_common::scan_doc_with_dims(&w, 612.0, 792.0, 1275, 1650, 4);

    // 1. Concurrent thumbnail burst + visible priority preemption ordering check:
    //    Occupy the single worker with one heavy PRIORITY_BACKGROUND render, queue 24
    //    PRIORITY_THUMBNAIL requests ahead in time, then submit PRIORITY_VISIBLE and assert
    //    it preempts the queued thumbnail burst (impossible under FIFO).
    //    Retry up to 3 attempts in case a concurrent test in the parallel suite injects a
    //    Scheduler epoch barrier (Open/Close/Edit) between the thumbnail burst and PRIORITY_VISIBLE.
    let gen = Arc::new(AtomicU64::new(1));
    let mut preempted_thumbs_after_vis = 0usize;
    for attempt in 0..3 {
        let completion_seq = Arc::new(AtomicUsize::new(0));
        let (vis_order, thumb_orders) = std::thread::scope(|s| {
            let bg_entered = Arc::new(AtomicBool::new(false));
            let bg_entered_c = Arc::clone(&bg_entered);
            let wc_bg = w.clone();
            let hid_bg = heavy_doc.id;
            let blocker_scale = 6.0 + 0.1 * (attempt as f32);
            let blocker = s.spawn(move || {
                bg_entered_c.store(true, Ordering::Release);
                let _ = wc_bg.render_tile_raw_with_priority(
                    tile(hid_bg, 0, blocker_scale, 0, 0, 4096, 4096),
                    DocWorker::PRIORITY_BACKGROUND,
                    None,
                );
            });
            let deadline = Instant::now() + Duration::from_secs(5);
            while !bg_entered.load(Ordering::Acquire) {
                assert!(Instant::now() < deadline);
                std::thread::yield_now();
            }
            std::thread::sleep(Duration::from_millis(2));

            let thumbs_entered = Arc::new(AtomicUsize::new(0));
            let mut thumb_handles = Vec::with_capacity(24);
            for i in 0..24u32 {
                let wc = w.clone();
                let hid = heavy_doc.id;
                let gen_c = Arc::clone(&gen);
                let entered = Arc::clone(&thumbs_entered);
                let seq = Arc::clone(&completion_seq);
                thumb_handles.push(s.spawn(move || {
                    entered.fetch_add(1, Ordering::Release);
                    let raw = wc
                        .render_thumbnail_raw_with_priority(
                            hid,
                            i % 4,
                            1024,
                            DocWorker::PRIORITY_THUMBNAIL,
                            Some((gen_c, 1)),
                        )
                        .unwrap();
                    assert_eq!(raw.height, 1024);
                    seq.fetch_add(1, Ordering::SeqCst)
                }));
            }
            while thumbs_entered.load(Ordering::Acquire) < 24 {
                assert!(Instant::now() < deadline);
                std::thread::yield_now();
            }
            // Brief yield so all 24 PRIORITY_THUMBNAIL requests enter Scheduler::heap before PRIORITY_VISIBLE.
            std::thread::sleep(Duration::from_millis(1));

            let raw = w
                .render_tile_raw_with_priority(
                    tile(doc.id, attempt as u32, 1.0, 0, 0, 512, 512),
                    DocWorker::PRIORITY_VISIBLE,
                    Some((Arc::clone(&gen), 1)),
                )
                .unwrap();
            assert_eq!((raw.width, raw.height), (512, 512));
            let vis_seq = completion_seq.fetch_add(1, Ordering::SeqCst);

            let mut t_seqs = Vec::with_capacity(24);
            for h in thumb_handles {
                t_seqs.push(h.join().unwrap());
            }
            blocker.join().unwrap();
            (vis_seq, t_seqs)
        });
        preempted_thumbs_after_vis = thumb_orders.iter().filter(|&&o| o > vis_order).count();
        if preempted_thumbs_after_vis >= 8 {
            break;
        }
    }
    assert!(
        preempted_thumbs_after_vis >= 8,
        "PRIORITY_VISIBLE tile failed to preempt queued PRIORITY_THUMBNAIL burst (thumbs_after_vis={preempted_thumbs_after_vis})"
    );

    // 2. Fast-path stale generation cancellation via render_tile_raw_with_priority
    gen.store(2, Ordering::Release);
    let stale_res = w.render_tile_raw_with_priority(
        tile(doc.id, 0, 1.0, 0, 0, 256, 256),
        DocWorker::PRIORITY_VISIBLE,
        Some((Arc::clone(&gen), 1)),
    );
    assert!(matches!(stale_res, Err(CoreError::Cancelled)));

    // 3. Genuine in-queue stale-generation cancellation while worker is saturated with heavy renders
    let queue_gen = Arc::new(AtomicU64::new(1));
    std::thread::scope(|s| {
        let bg_started = Arc::new(AtomicUsize::new(0));
        let mut bg_handles = Vec::new();
        for p in 0..4u32 {
            let wc = w.clone();
            let hid = heavy_doc.id;
            let started = Arc::clone(&bg_started);
            bg_handles.push(s.spawn(move || {
                started.fetch_add(1, Ordering::Release);
                // First request uses PRIORITY_BACKGROUND to occupy the worker; thumbnails (priority 2)
                // stay ahead of PRIORITY_PREFETCH (priority 3) in the heap.
                if p == 0 {
                    let _ = wc.render_tile_raw_with_priority(
                        tile(hid, p, 4.0, 0, 0, 1024, 1024),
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
        while bg_started.load(Ordering::Acquire) < 4 {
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
                    tile(did, p % 30, 2.0, 0, 0, 512, 512),
                    DocWorker::PRIORITY_PREFETCH,
                    Some((qg, 1)),
                )
            }));
        }
        while prefetch_entered.load(Ordering::Acquire) < 6 {
            assert!(Instant::now() < deadline);
            std::thread::yield_now();
        }
        // Let the PRIORITY_PREFETCH commands enter Scheduler::heap while worker is busy
        std::thread::sleep(Duration::from_millis(5));
        queue_gen.store(2, Ordering::Release);

        let mut cancelled_count = 0usize;
        for h in prefetch_handles {
            match h.join().unwrap() {
                Err(CoreError::Cancelled) => cancelled_count += 1,
                Ok(_) => {}
                Err(other) => {
                    panic!("unexpected error during queued stale-gen cancellation: {other:?}")
                }
            }
        }
        assert!(
            cancelled_count >= 1,
            "expected at least one queued PRIORITY_PREFETCH request to return Cancelled after gen bump"
        );
        for h in bg_handles {
            h.join().unwrap();
        }
    });
    w.close(heavy_doc.id).unwrap();

    let current_res = w
        .render_tile_raw_with_priority(
            tile(doc.id, 0, 1.0, 0, 0, 256, 256),
            DocWorker::PRIORITY_VISIBLE,
            Some((Arc::clone(&gen), 2)),
        )
        .unwrap();
    assert_eq!((current_res.width, current_res.height), (256, 256));
    let bg_res = w
        .render_tile_raw_with_priority(
            tile(doc.id, 1, 1.0, 0, 0, 256, 256),
            DocWorker::PRIORITY_BACKGROUND,
            None,
        )
        .unwrap();
    assert_eq!((bg_res.width, bg_res.height), (256, 256));

    w.close(doc.id).unwrap();
}

#[test]
fn f5_t1_worker_clone_across_scoped_threads() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    std::thread::scope(|s| {
        let handles: Vec<_> = (0..4)
            .map(|i| {
                let wc = w.clone();
                let id = doc.id;
                s.spawn(move || {
                    let png = wc
                        .render_tile(tile(id, (i % 3) as u32, 1.0, 0, 0, 128, 128))
                        .unwrap();
                    e2e_common::png_dims(&png)
                })
            })
            .collect();
        for h in handles {
            assert_eq!(h.join().unwrap(), (128, 128));
        }
    });
    w.close(doc.id).unwrap();
}

#[test]
fn f5_t1_cancelled_ocr_or_scan_leaves_worker_healthy() {
    let w = e2e_common::worker();
    let (doc, lines) = e2e_common::tinted_multiline_scan(&w, [229, 215, 184], false);
    let source = w.scan_edit_pages(doc.id, doc.revision).unwrap().source;
    let cancelled = Arc::new(AtomicBool::new(true));
    let res = w.prepare_scan_lines(doc.id, source, 0, lines, cancelled);
    assert!(matches!(res, Err(CoreError::Cancelled)));
    let png = w.render_tile(tile(doc.id, 0, 1.0, 0, 0, 240, 300)).unwrap();
    assert_eq!(e2e_common::png_dims(&png), (240, 300));
    w.close(doc.id).unwrap();
}

#[test]
fn f5_t2_invalid_requests_in_burst_do_not_starve_valid_tiles() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    std::thread::scope(|s| {
        let bad = s.spawn(|| {
            for p in 10..20u32 {
                assert!(w.render_tile(tile(doc.id, p, 1.0, 0, 0, 64, 64)).is_err());
            }
        });
        let good = s.spawn(|| {
            for _ in 0..5 {
                let png = w.render_tile(tile(doc.id, 0, 1.0, 0, 0, 256, 256)).unwrap();
                assert_eq!(e2e_common::png_dims(&png), (256, 256));
            }
        });
        bad.join().unwrap();
        good.join().unwrap();
    });
    w.close(doc.id).unwrap();
}

#[test]
fn f5_t2_close_during_concurrent_renders_no_panic() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let pdf = e2e_common::multi_page_text_vector_pdf(dir.path(), "close_race.pdf", 8, false);
    let doc = w.open(pdf, None).unwrap();

    std::thread::scope(|s| {
        let id = doc.id;
        let wc = w.clone();
        let renderer = s.spawn(move || {
            for p in 0..8u32 {
                match wc.render_tile(tile(id, p, 1.0, 0, 0, 512, 512)) {
                    Ok(bytes) => assert!(e2e_common::is_png_bytes(&bytes)),
                    Err(CoreError::UnknownDoc(_) | CoreError::Cancelled) => break,
                    Err(other) => panic!("unexpected error during concurrent close: {other:?}"),
                }
            }
        });
        let closer = s.spawn(|| {
            std::thread::sleep(Duration::from_millis(5));
            w.close(doc.id).unwrap();
        });
        renderer.join().unwrap();
        closer.join().unwrap();
    });

    assert!(matches!(w.info(doc.id), Err(CoreError::UnknownDoc(_))));
}

#[test]
fn f5_t2_cancelled_commit_searchable_keeps_worker_and_doc_clean() {
    let w = e2e_common::worker();
    let doc = e2e_common::low_dpi_scan_doc(&w, 1);
    let token = w.ocr_pages(doc.id, doc.revision).unwrap().source;
    let res = w.commit_searchable(
        doc.id,
        token,
        vec![OcrPageResult {
            page: 0,
            lines: vec![e2e_common::ocr_line("Cancelled line", 0.25, 0.30)],
        }],
        Arc::new(AtomicBool::new(true)),
    );
    assert!(matches!(res, Err(CoreError::Cancelled)));
    assert_eq!(w.info(doc.id).unwrap().revision, doc.revision);
    assert!(w.search(doc.id, "Cancelled".into()).unwrap().is_empty());
    let png = w.render_thumbnail(doc.id, 0, 120).unwrap();
    assert!(e2e_common::is_png_bytes(&png));
    w.close(doc.id).unwrap();
}

#[test]
fn f5_t2_rapid_zoom_sequence_ends_consistent() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    for scale in [0.5_f32, 1.0, 2.0, 4.0, 1.5] {
        let png = w
            .render_tile(tile(doc.id, 0, scale, 0, 0, 256, 256))
            .unwrap();
        assert_eq!(e2e_common::png_dims(&png), (256, 256));
    }
    let final_a =
        e2e_common::decode_png(&w.render_tile(tile(doc.id, 0, 1.5, 0, 0, 256, 256)).unwrap());
    let final_b =
        e2e_common::decode_png(&w.render_tile(tile(doc.id, 0, 1.5, 0, 0, 256, 256)).unwrap());
    assert_eq!(final_a, final_b);
    w.close(doc.id).unwrap();
}

#[test]
fn f5_t2_high_concurrency_same_page_tile_stress() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    let baseline =
        e2e_common::decode_png(&w.render_tile(tile(doc.id, 0, 2.0, 0, 0, 512, 512)).unwrap());
    std::thread::scope(|s| {
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let wc = w.clone();
                let id = doc.id;
                let baseline_ref = &baseline;
                s.spawn(move || {
                    for _ in 0..4 {
                        let img = e2e_common::decode_png(
                            &wc.render_tile(tile(id, 0, 2.0, 0, 0, 512, 512)).unwrap(),
                        );
                        assert_eq!(img, *baseline_ref);
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
    });
    w.close(doc.id).unwrap();
}

// ============================================================================
// F6: Per-Page Revision Tracking & Invalidation Isolation
// ============================================================================

#[test]
fn f6_t1_single_page_rotate_isolates_pixels_and_page_revision() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    let p0_before = e2e_common::render_full_page(&w, doc.id, 0, 1.0);
    let p2_before = e2e_common::render_full_page(&w, doc.id, 2, 1.0);

    let after = w.rotate_pages(doc.id, vec![1], 1).unwrap();
    assert!(after.revision > doc.revision);
    assert_page_revisions_isolated(&doc, &after, &[1]);

    assert_eq!(e2e_common::render_full_page(&w, doc.id, 0, 1.0), p0_before);
    assert_eq!(e2e_common::render_full_page(&w, doc.id, 2, 1.0), p2_before);
    w.close(doc.id).unwrap();
}

#[test]
fn f6_t1_single_page_insert_text_isolates_pixels_and_page_revision() {
    let w = e2e_common::worker();
    let doc = w.new_document(612.0, 792.0, 3).unwrap();
    let p0_before = e2e_common::render_full_page(&w, doc.id, 0, 1.0);
    let p2_before = e2e_common::render_full_page(&w, doc.id, 2, 1.0);

    let after = w
        .insert_text_block(
            doc.id,
            1,
            doc.revision,
            e2e_common::rect(72.0, 72.0, 300.0, 40.0),
            e2e_common::para_doc("Only on page 1"),
        )
        .unwrap()
        .info;
    assert_eq!(after.revision, doc.revision + 1);
    assert_page_revisions_isolated(&doc, &after, &[1]);

    assert_eq!(e2e_common::render_full_page(&w, doc.id, 0, 1.0), p0_before);
    assert_eq!(e2e_common::render_full_page(&w, doc.id, 2, 1.0), p2_before);
    assert_ne!(e2e_common::render_full_page(&w, doc.id, 1, 1.0), p0_before);
    w.close(doc.id).unwrap();
}

#[test]
fn f6_t1_single_page_add_note_isolates_pixels_and_page_revision() {
    let w = e2e_common::worker();
    let doc = w.new_document(612.0, 792.0, 3).unwrap();
    let p1_before = e2e_common::render_full_page(&w, doc.id, 1, 1.0);
    let p2_before = e2e_common::render_full_page(&w, doc.id, 2, 1.0);

    let after = w
        .add_note(
            doc.id,
            0,
            doc.revision,
            NoteSpec {
                point: (90.0, 90.0),
                contents: "Page 0 sticky".into(),
                color: [255, 230, 80],
            },
        )
        .unwrap()
        .info;
    assert_eq!(after.revision, doc.revision + 1);
    assert_page_revisions_isolated(&doc, &after, &[0]);

    assert_eq!(e2e_common::render_full_page(&w, doc.id, 1, 1.0), p1_before);
    assert_eq!(e2e_common::render_full_page(&w, doc.id, 2, 1.0), p2_before);
    w.close(doc.id).unwrap();
}

#[test]
fn f6_t1_structural_move_and_insert_blank_update_page_revisions() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    let moved = w.move_pages(doc.id, vec![2], 0).unwrap();
    assert_eq!(moved.pages.len(), 3);
    assert_page_revisions_structural(&doc, &moved);

    let inserted = w.insert_blank_page(moved.id, 1, 612.0, 792.0).unwrap();
    assert_eq!(inserted.pages.len(), 4);
    assert_page_revisions_structural(&moved, &inserted);
    w.close(doc.id).unwrap();
}

#[test]
fn f6_t1_undo_and_redo_preserve_revision_and_page_revisions() {
    let w = e2e_common::worker();
    let doc = w.new_document(612.0, 792.0, 2).unwrap();
    let p0_before = e2e_common::render_full_page(&w, doc.id, 0, 1.0);
    let edited = w
        .insert_text_block(
            doc.id,
            0,
            doc.revision,
            e2e_common::rect(72.0, 72.0, 300.0, 40.0),
            e2e_common::para_doc("Undo redo page rev"),
        )
        .unwrap()
        .info;
    let p0_edited = e2e_common::render_full_page(&w, doc.id, 0, 1.0);
    assert_ne!(p0_before, p0_edited);

    let undone = w.undo(doc.id).unwrap();
    assert!(undone.revision > edited.revision);
    assert_page_revisions_structural(&edited, &undone);
    assert_eq!(e2e_common::render_full_page(&w, doc.id, 0, 1.0), p0_before);

    let redone = w.redo(doc.id).unwrap();
    assert!(redone.revision > undone.revision);
    assert_page_revisions_structural(&undone, &redone);
    assert_eq!(e2e_common::render_full_page(&w, doc.id, 0, 1.0), p0_edited);
    w.close(doc.id).unwrap();
}

#[test]
fn f6_t2_failed_edit_leaves_revisions_unchanged() {
    let w = e2e_common::worker();
    let doc = w.new_document(612.0, 792.0, 2).unwrap();
    let res = w.insert_text_block(
        doc.id,
        0,
        doc.revision + 99,
        e2e_common::rect(72.0, 72.0, 300.0, 40.0),
        e2e_common::para_doc("Stale"),
    );
    assert!(matches!(res, Err(CoreError::Stale)));
    let after = w.info(doc.id).unwrap();
    assert_eq!(after.revision, doc.revision);
    assert_eq!(
        e2e_common::page_revisions(&doc),
        e2e_common::page_revisions(&after)
    );
    w.close(doc.id).unwrap();
}

#[test]
fn f6_t2_noop_undo_redo_leaves_revisions_unchanged() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    let u = w.undo(doc.id).unwrap();
    let r = w.redo(doc.id).unwrap();
    assert_eq!(u.revision, doc.revision);
    assert_eq!(r.revision, doc.revision);
    assert_eq!(
        e2e_common::page_revisions(&doc),
        e2e_common::page_revisions(&r)
    );
    w.close(doc.id).unwrap();
}

#[test]
fn f6_t2_save_as_leaves_revisions_unchanged() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let doc = w.new_document(612.0, 792.0, 2).unwrap();
    let out = dir.path().join("save_rev.pdf");
    w.save_as(doc.id, out).unwrap();
    let after = w.info(doc.id).unwrap();
    assert_eq!(after.revision, doc.revision);
    assert_eq!(
        e2e_common::page_revisions(&doc),
        e2e_common::page_revisions(&after)
    );
    w.close(doc.id).unwrap();
}

#[test]
fn f6_t2_delete_page_shrinks_page_revisions_len() {
    let w = e2e_common::worker();
    let doc = w
        .open(e2e_common::fixture("three_pages.pdf"), None)
        .unwrap();
    let after = w.delete_pages(doc.id, vec![1]).unwrap();
    assert_eq!(after.pages.len(), 2);
    assert_page_revisions_structural(&doc, &after);
    w.close(doc.id).unwrap();
}

#[test]
fn f6_t2_multi_page_rotate_updates_only_selected_pages() {
    let w = e2e_common::worker();
    let doc = w.new_document(612.0, 792.0, 4).unwrap();
    let after = w.rotate_pages(doc.id, vec![0, 2], 1).unwrap();
    assert_eq!(after.pages[0].rotation_deg, 90);
    assert_eq!(after.pages[1].rotation_deg, 0);
    assert_eq!(after.pages[2].rotation_deg, 90);
    assert_eq!(after.pages[3].rotation_deg, 0);
    assert_page_revisions_isolated(&doc, &after, &[0, 2]);
    w.close(doc.id).unwrap();
}

// ============================================================================
// F7: Unblock ReconstructScanLine (off pdfium-worker thread)
// ============================================================================

#[cfg(unix)]
#[test]
fn f7_t1_reconstruct_scan_line_returns_valid_png() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let (helper, model) = e2e_common::synthetic_inpaint_helper(dir.path(), 0);
    let (doc, lines) = e2e_common::tinted_multiline_scan(&w, [238, 226, 180], true);
    let source = w.scan_edit_pages(doc.id, doc.revision).unwrap().source;
    let targets = w
        .prepare_scan_lines(doc.id, source, 0, lines, Arc::new(AtomicBool::new(false)))
        .unwrap();
    assert!(targets[0].info().reconstruct_background);

    let png = w
        .reconstruct_scan_line(
            doc.id,
            targets[0].clone(),
            helper,
            model,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert!(e2e_common::is_png_bytes(&png));
    let dims = e2e_common::png_dims(&png);
    assert!(dims.0 > 0 && dims.1 > 0);
    w.close(doc.id).unwrap();
}

#[cfg(unix)]
#[test]
fn f7_t1_reconstruct_caches_and_preserves_revision() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let (helper, model) = e2e_common::synthetic_inpaint_helper(dir.path(), 0);
    let (doc, lines) = e2e_common::tinted_multiline_scan(&w, [238, 226, 180], true);
    let source = w.scan_edit_pages(doc.id, doc.revision).unwrap().source;
    let targets = w
        .prepare_scan_lines(doc.id, source, 0, lines, Arc::new(AtomicBool::new(false)))
        .unwrap();
    let first = w
        .reconstruct_scan_line(
            doc.id,
            targets[0].clone(),
            helper.clone(),
            model.clone(),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert_eq!(w.info(doc.id).unwrap().revision, doc.revision);
    // Remove helper script before second call: cached OnceLock must return identical PNG
    std::fs::remove_file(&helper).unwrap();
    let second = w
        .reconstruct_scan_line(
            doc.id,
            targets[0].clone(),
            helper,
            model,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap();
    assert_eq!(first, second);
    w.close(doc.id).unwrap();
}

#[cfg(unix)]
#[test]
fn f7_t1_reconstruct_then_commit_updates_only_target_rect() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let (helper, model) = e2e_common::synthetic_inpaint_helper(dir.path(), 0);
    let (doc, lines) = e2e_common::tinted_multiline_scan(&w, [238, 226, 180], true);
    let before = e2e_common::render_full_page(&w, doc.id, 0, 2.0);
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
    w.reconstruct_scan_line(
        doc.id,
        target.clone(),
        helper,
        model,
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();
    let rect = target.info().rect;
    let edited = w
        .commit_scan_line(
            doc.id,
            target,
            e2e_common::para_doc(""),
            None,
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap()
        .info;
    assert_eq!(edited.revision, doc.revision + 1);
    let after = e2e_common::render_full_page(&w, doc.id, 0, 2.0);
    assert_ne!(before, after);
    e2e_common::assert_same_outside(&before, &after, 2.0, &[rect], 2.0);
    w.close(doc.id).unwrap();
}

#[cfg(unix)]
#[test]
fn f7_t1_concurrent_render_tile_during_300ms_reconstruct() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let (helper, model, started, proceed) =
        e2e_common::make_gated_inpaint_helper(dir.path(), "f7_t1");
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

    let recon_done = Arc::new(AtomicBool::new(false));
    std::thread::scope(|s| {
        let wc = w.clone();
        let id = doc.id;
        let t_clone = target.clone();
        let done_flag = Arc::clone(&recon_done);
        let reconstruct_handle = s.spawn(move || {
            let png = wc
                .reconstruct_scan_line(id, t_clone, helper, model, Arc::new(AtomicBool::new(false)))
                .unwrap();
            done_flag.store(true, Ordering::SeqCst);
            png
        });

        let deadline = Instant::now() + Duration::from_secs(5);
        while !started.exists() {
            assert!(Instant::now() < deadline, "gated helper never started");
            std::thread::sleep(Duration::from_millis(5));
        }

        // Worker thread must remain responsive while subprocess is blocked on `proceed`
        for _ in 0..3 {
            assert_eq!(w.info(doc.id).unwrap().pages.len(), 1);
            let tile_png = w.render_tile(tile(doc.id, 0, 1.0, 0, 0, 240, 300)).unwrap();
            assert_eq!(e2e_common::png_dims(&tile_png), (240, 300));
        }
        assert!(
            !recon_done.load(Ordering::SeqCst),
            "render_tile completed while reconstruct_scan_line was still in flight"
        );

        std::fs::write(&proceed, b"go").unwrap();
        let recon_png = reconstruct_handle.join().unwrap();
        assert!(e2e_common::is_png_bytes(&recon_png));
    });

    w.close(doc.id).unwrap();
}

#[cfg(unix)]
#[test]
#[ignore = "strict post-M2 latency SLA: run with --ignored"]
fn f7_sla_concurrent_render_tile_under_50ms_during_reconstruct() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let (helper, model) = e2e_common::make_mock_inpaint_helper(dir.path(), 300);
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

    // Warm up page tile path once before measuring concurrent SLA
    let _ = w.render_tile(tile(doc.id, 0, 1.0, 0, 0, 240, 300)).unwrap();

    let tile_elapsed = std::thread::scope(|s| {
        let wc = w.clone();
        let id = doc.id;
        let t_clone = target.clone();
        let reconstruct_handle = s.spawn(move || {
            wc.reconstruct_scan_line(id, t_clone, helper, model, Arc::new(AtomicBool::new(false)))
                .unwrap()
        });

        std::thread::sleep(Duration::from_millis(50));
        let mut samples = Vec::with_capacity(5);
        for _ in 0..5 {
            let start = Instant::now();
            let tile_png = w.render_tile(tile(doc.id, 0, 1.0, 0, 0, 240, 300)).unwrap();
            samples.push(start.elapsed());
            assert_eq!(e2e_common::png_dims(&tile_png), (240, 300));
        }
        samples.sort();
        let median = samples[samples.len() / 2];

        let recon_png = reconstruct_handle.join().unwrap();
        assert!(e2e_common::is_png_bytes(&recon_png));
        median
    });

    assert!(
        tile_elapsed < Duration::from_millis(50),
        "strict SLA requires render_tile during reconstruct_scan_line < 50ms, got {tile_elapsed:?}"
    );
    w.close(doc.id).unwrap();
}

#[test]
fn f7_t1_uniform_paper_line_refuses_reconstruct() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let (doc, lines) = e2e_common::tinted_multiline_scan(&w, [229, 215, 184], false);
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
    assert!(!target.info().reconstruct_background);
    let res = w.reconstruct_scan_line(
        doc.id,
        target,
        dir.path().join("unused_helper"),
        dir.path().join("unused_model"),
        Arc::new(AtomicBool::new(false)),
    );
    assert!(matches!(res, Err(CoreError::InvalidRequest(_))));
    w.close(doc.id).unwrap();
}

#[test]
fn f7_t2_pre_cancelled_reconstruct_returns_cancelled() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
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
    let res = w.reconstruct_scan_line(
        doc.id,
        target,
        dir.path().join("missing_helper"),
        dir.path().join("missing_model"),
        Arc::new(AtomicBool::new(true)),
    );
    assert!(matches!(res, Err(CoreError::Cancelled)));
    w.close(doc.id).unwrap();
}

#[cfg(unix)]
#[test]
fn f7_t2_nonzero_exit_helper_returns_invalid_request() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let (helper, model) =
        e2e_common::synthetic_failing_inpaint_helper(dir.path(), "fail_exit.sh", 2, 1920000);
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
    let res = w.reconstruct_scan_line(
        doc.id,
        target,
        helper,
        model,
        Arc::new(AtomicBool::new(false)),
    );
    assert!(matches!(res, Err(CoreError::InvalidRequest(_))));
    w.close(doc.id).unwrap();
}

#[cfg(unix)]
#[test]
fn f7_t2_wrong_stdout_size_helper_returns_invalid_request() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let (helper, model) =
        e2e_common::synthetic_failing_inpaint_helper(dir.path(), "short_out.sh", 0, 1024);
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
    let res = w.reconstruct_scan_line(
        doc.id,
        target,
        helper,
        model,
        Arc::new(AtomicBool::new(false)),
    );
    assert!(matches!(res, Err(CoreError::InvalidRequest(_))));
    w.close(doc.id).unwrap();
}

#[test]
fn f7_t2_missing_helper_returns_invalid_request() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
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
    let res = w.reconstruct_scan_line(
        doc.id,
        target,
        dir.path().join("does_not_exist"),
        dir.path().join("dummy.mlmodelc"),
        Arc::new(AtomicBool::new(false)),
    );
    assert!(matches!(res, Err(CoreError::InvalidRequest(_))));
    w.close(doc.id).unwrap();
}

#[cfg(unix)]
#[test]
fn f7_t2_stale_revision_returns_stale() {
    let w = e2e_common::worker();
    let dir = TempDir::new().unwrap();
    let (helper, model) = e2e_common::synthetic_inpaint_helper(dir.path(), 0);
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
    w.rotate_pages(doc.id, vec![0], 1).unwrap();
    let res = w.reconstruct_scan_line(
        doc.id,
        target,
        helper,
        model,
        Arc::new(AtomicBool::new(false)),
    );
    assert!(matches!(res, Err(CoreError::Stale)));
    w.close(doc.id).unwrap();
}
