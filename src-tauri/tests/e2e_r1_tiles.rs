//! `src-tauri` crate integration tests for tile/document/OCR JSON contracts and `DocWorker` boundary.
//!
//! ## Public Export & M6 Activation Check (`src-tauri/src/lib.rs`)
//! Currently `src-tauri/src/lib.rs` keeps `mod state;` and `mod tile_protocol;` private (only
//! `pub fn run()` is exported from `pdf_editor_app_lib`). To avoid modifying `src-tauri/src/lib.rs`
//! outside E2E ownership, direct unit-boundary tests for `tile_protocol` and `state` are
//! documented here for M6 activation once `src-tauri/src/lib.rs` exports `pub mod tile_protocol;`
//! and `pub mod state;`:
//!
//! 1. **`tile_protocol::handle_request` & `tile_protocol::build_response` (F4 / F3 / F5)**:
//!    - `GET /tile/{doc}/{page}/{scale_milli}/{x}/{y}/{w}/{h}.png?r={rev}` -> HTTP `200`,
//!      `Content-Type: image/png`, `Cache-Control: private, max-age=3600, immutable`, valid PNG bytes.
//!    - `GET /tile/{doc}/{page}/{scale_milli}/{x}/{y}/{w}/{h}.bmp?r={rev}` -> HTTP `200`,
//!      `Content-Type: image/bmp`, `Cache-Control: private, max-age=3600, immutable`, valid 24-bit
//!      bottom-up BGR BMP (`BM` header, 4-byte row padding).
//!    - Error responses (`400` malformed path/query/priority, `404` `UnknownDoc` / `PageOutOfRange`,
//!      `499` stale `&gen=` cancellation) -> `Cache-Control: no-store`.
//! 2. **`tile_protocol::TileCache` (F4)**:
//!    - Requests without `?r=` bypass the cache; requests with `?r=` populate and hit LRU cache.
//!    - LRU byte budget eviction (`with_capacity`), 8 MiB `MAX_SINGLE_CACHE_ENTRY_BYTES` skip, and
//!      `evict_doc(doc_id)` clearing (including lazy eviction on `CoreError::UnknownDoc`).
//! 3. **`tile_protocol::TileGenRegistry` (F5)**:
//!    - `advance_and_check(doc_id, req_gen)` returns `is_already_stale == true` (`499`) for older
//!      generations, tracks `MAX_TRACKED_GEN_DOCS = 256`, and clears on `evict_doc`.
//! 4. **`state::AppState` (F4 / F5)**:
//!    - Verify `AppState` fields (`worker`, `tile_cache: TileCache::default()`,
//!      `tile_gen: TileGenRegistry::default()`) initialize cleanly with expected defaults.
//! 5. **M4 Activation (`ocr_availability` / `scan_eligibility`)**:
//!    - Activate `ScanEligibility` and `PDF_EDITOR_FORCE_VISION_UNAVAILABLE=1` assertions once M4 lands.

use std::io::Cursor;
use std::path::PathBuf;
use std::sync::OnceLock;

use image::{ImageFormat, Rgb, RgbImage};
use ocr::{OcrLine, OcrQuad, OcrWord};
use pdf_core::{DocWorker, RectPt, TileRequest};

fn worker() -> DocWorker {
    static WORKER: OnceLock<DocWorker> = OnceLock::new();
    WORKER
        .get_or_init(|| {
            let dir = std::env::var_os("PDFIUM_LIB_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../vendor/pdfium/lib")
                });
            DocWorker::spawn(&dir).expect("spawn pdfium worker for src-tauri integration tests")
        })
        .clone()
}

fn fixture_three_pages() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../crates/pdf-core/tests/fixtures/three_pages.pdf")
}

#[cfg(target_os = "macos")]
fn temp_dir() -> tempfile::TempDir {
    tempfile::TempDir::new().expect("create tempfile::TempDir")
}

#[cfg(not(target_os = "macos"))]
struct FallbackTempDir(PathBuf);

#[cfg(not(target_os = "macos"))]
impl FallbackTempDir {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}

#[cfg(not(target_os = "macos"))]
impl Drop for FallbackTempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(not(target_os = "macos"))]
fn temp_dir() -> FallbackTempDir {
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "pdf-editor-tauri-tiles-{}-{seq}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    FallbackTempDir(dir)
}

fn is_strict_mode() -> bool {
    std::env::var("PDF_EDITOR_E2E_STRICT").as_deref() == Ok("1")
}

fn tiny_png() -> Vec<u8> {
    let img = RgbImage::from_pixel(16, 16, Rgb([30, 90, 180]));
    let mut png = Cursor::new(Vec::new());
    img.write_to(&mut png, ImageFormat::Png).unwrap();
    png.into_inner()
}

#[test]
fn tile_request_and_doc_info_json_contracts() {
    let req: TileRequest = serde_json::from_value(serde_json::json!({
        "doc": 7,
        "page": 2,
        "scale": 1.5,
        "x": 512,
        "y": 0,
        "w": 512,
        "h": 256
    }))
    .expect("deserialize camelCase TileRequest");
    assert_eq!(req.doc.0, 7);
    assert_eq!(req.page, 2);
    assert!((req.scale - 1.5).abs() < 1e-6);
    assert_eq!((req.x, req.y, req.w, req.h), (512, 0, 512, 256));

    let w = worker();
    let info = w.open(fixture_three_pages(), None).unwrap();
    let json = serde_json::to_value(&info).unwrap();
    assert_eq!(json["id"], info.id.0);
    assert_eq!(json["title"], "three_pages.pdf");
    assert_eq!(json["revision"], info.revision);
    assert_eq!(json["dirty"], false);
    assert_eq!(json["canUndo"], false);
    assert_eq!(json["canRedo"], false);

    let pages = json["pages"].as_array().expect("pages array");
    assert_eq!(pages.len(), 3);
    assert_eq!(pages[0]["widthPt"], 612.0);
    assert_eq!(pages[0]["heightPt"], 792.0);
    assert_eq!(pages[0]["rotationDeg"], 0);
    assert_eq!(pages[2]["rotationDeg"], 90);

    let before_revs: Vec<u64> = json["pageRevisions"]
        .as_array()
        .expect("DocInfo.pageRevisions must be serialized")
        .iter()
        .map(|v| v.as_u64().expect("pageRevisions element u64"))
        .collect();
    assert_eq!(before_revs.len(), 3);

    // Single-page edit on page 1 must isolate pageRevisions to ONLY page 1 in serialized DocInfo JSON.
    let edited = w
        .place_image(
            info.id,
            1,
            info.revision,
            RectPt {
                x: 36.0,
                y: 36.0,
                w: 72.0,
                h: 72.0,
            },
            tiny_png(),
        )
        .unwrap()
        .info;
    let after_json = serde_json::to_value(&edited).unwrap();
    assert!(
        after_json["revision"].as_u64().unwrap() > info.revision,
        "document revision must increment after place_image"
    );
    let after_revs: Vec<u64> = after_json["pageRevisions"]
        .as_array()
        .expect("edited DocInfo.pageRevisions must be serialized")
        .iter()
        .map(|v| v.as_u64().expect("pageRevisions element u64"))
        .collect();
    assert_eq!(after_revs.len(), 3);
    assert_eq!(
        after_revs[0], before_revs[0],
        "unedited page 0 revision changed: {} -> {}",
        before_revs[0], after_revs[0]
    );
    assert!(
        after_revs[1] > before_revs[1],
        "edited page 1 revision did not increment: {} -> {}",
        before_revs[1],
        after_revs[1]
    );
    assert_eq!(
        after_revs[2], before_revs[2],
        "unedited page 2 revision changed: {} -> {}",
        before_revs[2], after_revs[2]
    );

    if is_strict_mode() {
        assert_eq!(after_revs[1], edited.revision);
    }
    w.close(info.id).unwrap();
}

#[test]
fn worker_tile_and_thumbnail_png_and_raw_roundtrip_at_tauri_boundary() {
    let w = worker();
    let info = w.open(fixture_three_pages(), None).unwrap();

    let tile_req = TileRequest {
        doc: info.id,
        page: 0,
        scale: 1.0,
        x: 0,
        y: 0,
        w: 612,
        h: 792,
    };
    let tile_bytes = w.render_tile(tile_req).unwrap();
    assert!(tile_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    let tile_img = image::load_from_memory(&tile_bytes).unwrap();
    assert_eq!((tile_img.width(), tile_img.height()), (612, 792));

    let raw_tile = w
        .render_tile_raw_with_priority(tile_req, DocWorker::PRIORITY_VISIBLE, None)
        .unwrap();
    assert_eq!((raw_tile.width, raw_tile.height), (612, 792));
    assert_eq!(raw_tile.rgb.len(), 612 * 792 * 3);

    let thumb_bytes = w.render_thumbnail(info.id, 1, 160).unwrap();
    assert!(thumb_bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    let thumb_img = image::load_from_memory(&thumb_bytes).unwrap();
    assert_eq!((thumb_img.width(), thumb_img.height()), (160, 113));

    let raw_thumb = w
        .render_thumbnail_raw_with_priority(info.id, 1, 160, DocWorker::PRIORITY_THUMBNAIL, None)
        .unwrap();
    assert_eq!((raw_thumb.width, raw_thumb.height), (160, 113));
    assert_eq!(raw_thumb.rgb.len(), 160 * 113 * 3);

    w.close(info.id).unwrap();
}

#[test]
fn place_image_png_save_as_and_reopen_in_temp_dir() {
    let w = worker();
    let doc = w.new_document(400.0, 400.0, 1).unwrap();

    let mut img = RgbImage::from_pixel(120, 120, Rgb([235, 225, 200]));
    for y in 40..80 {
        for x in 20..100 {
            img.put_pixel(x, y, Rgb([20, 30, 40]));
        }
    }
    let mut png = Cursor::new(Vec::new());
    img.write_to(&mut png, ImageFormat::Png).unwrap();

    let placed = w
        .place_image(
            doc.id,
            0,
            doc.revision,
            RectPt {
                x: 0.0,
                y: 0.0,
                w: 400.0,
                h: 400.0,
            },
            png.into_inner(),
        )
        .unwrap()
        .info;
    assert_eq!(placed.revision, doc.revision + 1);

    let dir = temp_dir();
    let out = dir.path().join("saved_tile_roundtrip.pdf");
    w.save_as(placed.id, out.clone()).unwrap();
    w.close(placed.id).unwrap();

    let reopened = w.open(out, None).unwrap();
    let rendered = w
        .render_tile(TileRequest {
            doc: reopened.id,
            page: 0,
            scale: 1.0,
            x: 0,
            y: 0,
            w: 400,
            h: 400,
        })
        .unwrap();
    let decoded = image::load_from_memory(&rendered).unwrap().to_luma8();
    assert_eq!(decoded.dimensions(), (400, 400));
    let dark_px = decoded.pixels().filter(|p| p.0[0] < 100).count();
    assert!(dark_px > 500, "expected dark bar pixels, got {dark_px}");
    w.close(reopened.id).unwrap();
}

#[test]
fn ocr_line_and_text_block_json_serialization_roundtrip() {
    let line = OcrLine {
        text: "Total 42.00".into(),
        confidence: 0.98,
        quad: OcrQuad {
            top_left: [0.1, 0.2],
            top_right: [0.5, 0.2],
            bottom_left: [0.1, 0.25],
            bottom_right: [0.5, 0.25],
        },
        words: vec![OcrWord {
            byte_range: 0..5,
            quad: OcrQuad {
                top_left: [0.1, 0.2],
                top_right: [0.3, 0.2],
                bottom_left: [0.1, 0.25],
                bottom_right: [0.3, 0.25],
            },
        }],
    };
    let encoded = serde_json::to_string(&line).unwrap();
    let decoded: OcrLine = serde_json::from_str(&encoded).unwrap();
    assert_eq!(decoded, line);

    let w = worker();
    let info = w.open(fixture_three_pages(), None).unwrap();
    let blocks = w.text_blocks(info.id, 0).unwrap();
    assert!(!blocks.is_empty());
    let blocks_json = serde_json::to_value(&blocks).unwrap();
    let first = &blocks_json.as_array().unwrap()[0];
    assert!(first.get("id").is_some());
    assert!(first.get("editable").is_some());
    assert!(first.get("reasons").is_some());
    assert!(first.get("lineHeightPt").is_some());
    w.close(info.id).unwrap();
}
