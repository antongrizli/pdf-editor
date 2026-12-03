#![allow(dead_code)]

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{atomic::AtomicBool, Arc, OnceLock};
use std::time::Duration;

use image::{ImageFormat, Rgb, RgbImage, RgbaImage};
use lopdf::{dictionary, Document, Object, Stream};
use ocr::{OcrLine, OcrQuad, OcrWord};
use pdf_core::{DocId, DocInfo, DocWorker, NoteSpec, OcrPageResult, RectPt, TileRequest};
use serde_json::{json, Value};
use tempfile::TempDir;

/// Process-wide worker: PDFium must not be initialized repeatedly in one process.
pub fn worker() -> DocWorker {
    static WORKER: OnceLock<DocWorker> = OnceLock::new();
    WORKER
        .get_or_init(|| {
            let dir = std::env::var_os("PDFIUM_LIB_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/pdfium/lib")
                });
            DocWorker::spawn(&dir).expect("spawn pdfium worker")
        })
        .clone()
}

pub fn is_strict_mode() -> bool {
    std::env::var("PDF_EDITOR_E2E_STRICT").as_deref() == Ok("1")
}

pub fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(name)
}

pub fn copy_to_temp(name: &str, new_name: &str) -> (TempDir, PathBuf) {
    let dir = TempDir::new().expect("tempdir");
    let dest = dir.path().join(new_name);
    std::fs::copy(fixture(name), &dest).expect("copy fixture");
    (dir, dest)
}

/// Extracts `pageRevisions` from serialized `DocInfo` JSON without depending on
/// compile-time struct fields added by concurrent milestones.
pub fn page_revisions(info: &DocInfo) -> Option<Vec<u64>> {
    let value = serde_json::to_value(info).ok()?;
    let arr = value.get("pageRevisions")?.as_array()?;
    arr.iter().map(Value::as_u64).collect()
}

pub fn para_doc(text: &str) -> Value {
    if text.is_empty() {
        return json!({"type": "doc", "content": [{"type": "paragraph"}]});
    }
    json!({
        "type": "doc",
        "content": [{
            "type": "paragraph",
            "content": [{ "type": "text", "text": text }]
        }]
    })
}

pub fn para_doc_styled(text: &str, font_family: &str, size_pt: f32) -> Value {
    if text.is_empty() {
        return json!({"type": "doc", "content": [{"type": "paragraph"}]});
    }
    json!({
        "type": "doc",
        "content": [{
            "type": "paragraph",
            "content": [{
                "type": "text",
                "text": text,
                "marks": [{
                    "type": "textStyle",
                    "attrs": { "fontFamily": font_family, "fontSize": format!("{size_pt}pt") }
                }]
            }]
        }]
    })
}

pub fn rect(x: f32, y: f32, w: f32, h: f32) -> RectPt {
    RectPt { x, y, w, h }
}

fn pdf_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            _ => out.push(ch),
        }
    }
    out
}

/// Builds a `pages`-page mixed text + vector PDF via `lopdf` with optional `/Rotate` cycling.
pub fn make_lopdf_mixed_pdf(dir: &Path, name: &str, pages: usize, with_rotations: bool) -> PathBuf {
    let mut pdf = Document::with_version("1.7");
    let pages_id = pdf.new_object_id();
    let font = pdf.add_object(
        dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" },
    );
    let mut kids = Vec::with_capacity(pages);
    for i in 0..pages {
        let stream = format!(
            "q 0.2 0.4 0.8 rg 72 600 120 40 re f Q\n\
             q 0.8 0.2 0.2 RG 2 w 72 540 240 0 re S Q\n\
             BT /F 14 Tf 72 700 Td (Page {i} alpha marker_{i}) Tj ET"
        );
        let contents = pdf.add_object(Stream::new(dictionary! {}, stream.into_bytes()));
        let mut page = dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F" => font } },
            "Contents" => contents,
        };
        if with_rotations {
            let rot = [0, 90, 180, 270][i % 4];
            page.set("Rotate", rot);
        }
        kids.push(Object::Reference(pdf.add_object(page)));
    }
    pdf.set_object(
        pages_id,
        dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => pages as i64 },
    );
    let root = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    pdf.trailer.set("Root", root);
    let path = dir.join(name);
    pdf.save(&path).expect("save make_lopdf_mixed_pdf");
    path
}

/// Alias kept for compatibility with shared E2E helpers.
pub fn multi_page_text_vector_pdf(
    dir: &Path,
    name: &str,
    pages: usize,
    with_rotations: bool,
) -> PathBuf {
    make_lopdf_mixed_pdf(dir, name, pages, with_rotations)
}

/// Builds a single-page PDF with `/MediaBox [0 0 612 792]`, explicit `/CropBox`, and `/Rotate`,
/// drawing asymmetric colored shapes inside and outside the CropBox so rotation + cropping parity
/// can be verified directly against rendered tiles.
pub fn cropped_rotated_pdf(dir: &Path, name: &str, rotate: i64, crop: [i64; 4]) -> PathBuf {
    let mut pdf = Document::with_version("1.7");
    let pages_id = pdf.new_object_id();
    let font = pdf.add_object(
        dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" },
    );
    let cx = crop[0];
    let cy = crop[1];
    let cw = (crop[2] - crop[0]).max(40);
    let ch = (crop[3] - crop[1]).max(40);
    let stream = format!(
        "% Outer red border near MediaBox origin (outside typical CropBox)\n\
         q 0.9 0.1 0.1 rg 10 10 40 40 re f Q\n\
         % Asymmetric blue box in bottom-left of CropBox\n\
         q 0.1 0.3 0.85 rg {} {} 80 50 re f Q\n\
         % Asymmetric green stripe near top-right of CropBox\n\
         q 0.1 0.7 0.25 rg {} {} 60 30 re f Q\n\
         BT /F 14 Tf {} {} Td (Cropped Rotate {rotate}) Tj ET",
        cx + 12,
        cy + 12,
        cx + cw - 72,
        cy + ch - 42,
        cx + 20,
        cy + ch / 2,
    );
    let contents = pdf.add_object(Stream::new(dictionary! {}, stream.into_bytes()));
    let page = pdf.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "CropBox" => vec![crop[0].into(), crop[1].into(), crop[2].into(), crop[3].into()],
        "Rotate" => rotate,
        "Resources" => dictionary! { "Font" => dictionary! { "F" => font } },
        "Contents" => contents,
    });
    pdf.set_object(
        pages_id,
        dictionary! { "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1 },
    );
    let root = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    pdf.trailer.set("Root", root);
    let path = dir.join(name);
    pdf.save(&path).expect("save cropped_rotated_pdf");
    path
}

/// Builds a synthetic scan PNG with either uniform `paper` or high-contrast stripes (`patterned`)
/// and dark ink bars at each row in `bar_rows`.
pub fn make_scan_png(
    px_w: u32,
    px_h: u32,
    paper: [u8; 3],
    patterned: bool,
    bar_rows: &[u32],
) -> Vec<u8> {
    let mut img = RgbImage::from_fn(px_w, px_h, |x, _y| {
        if patterned {
            if (x / 7) % 2 == 0 {
                Rgb([238, 226, 180])
            } else {
                Rgb([170, 213, 230])
            }
        } else {
            Rgb(paper)
        }
    });
    let bar_h = (px_h / 60).max(4);
    let x0 = (px_w / 7).min(px_w.saturating_sub(1));
    let x1 = (px_w / 2).max(x0 + 1).min(px_w);
    for &row in bar_rows {
        let y0 = row.min(px_h);
        let y1 = (row + bar_h).min(px_h);
        for y in y0..y1 {
            for x in x0..x1 {
                img.put_pixel(x, y, Rgb([30, 30, 30]));
            }
        }
    }
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png)
        .expect("encode scan png");
    out.into_inner()
}

/// Builds a clean DeviceRGB JPEG for JPEG passthrough tests.
pub fn make_scan_jpeg(px_w: u32, px_h: u32, paper: [u8; 3]) -> Vec<u8> {
    let mut img = RgbImage::from_pixel(px_w, px_h, Rgb(paper));
    let bar_h = (px_h / 40).max(4);
    let x0 = px_w / 8;
    let x1 = px_w / 2;
    let y0 = px_h / 3;
    let y1 = (y0 + bar_h).min(px_h);
    for y in y0..y1 {
        for x in x0..x1 {
            img.put_pixel(x, y, Rgb([25, 25, 25]));
        }
    }
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Jpeg)
        .expect("encode scan jpeg");
    out.into_inner()
}

pub fn scan_doc_with_dims(
    w: &DocWorker,
    width_pt: f32,
    height_pt: f32,
    px_w: u32,
    px_h: u32,
    pages: u32,
) -> DocInfo {
    scan_doc_with_paper(w, width_pt, height_pt, px_w, px_h, pages, [242, 238, 228])
}

pub fn scan_doc_with_paper(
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
        .expect("new scan doc");
    let bar_rows = [(px_h / 4).max(1), (px_h / 2).max(2)];
    let png = make_scan_png(px_w, px_h, paper, false, &bar_rows);
    let r = rect(0.0, 0.0, width_pt, height_pt);
    for page in 0..pages {
        info = w
            .place_image(info.id, page, info.revision, r, png.clone())
            .expect("place scan image")
            .info;
    }
    info
}

/// Creates a multi-page scanned PDF, saves it to a RAII `TempDir`, and returns `(TempDir, PathBuf, DocInfo)`
/// with `DocInfo` open in `w`.
pub fn make_scanned_pdf(
    w: &DocWorker,
    pages: u32,
    w_pt: f32,
    h_pt: f32,
    img_w: u32,
    img_h: u32,
    paper: [u8; 3],
) -> (TempDir, PathBuf, DocInfo) {
    let dir = TempDir::new().expect("tempdir for scanned pdf");
    let info = scan_doc_with_paper(w, w_pt, h_pt, img_w, img_h, pages, paper);
    let path = dir.path().join("scanned.pdf");
    w.save_as(info.id, path.clone()).expect("save scanned pdf");
    let updated = w.info(info.id).expect("info after save");
    (dir, path, updated)
}

pub fn low_dpi_scan_doc(w: &DocWorker, pages: u32) -> DocInfo {
    scan_doc_with_dims(w, 240.0, 300.0, 144, 180, pages)
}

pub fn high_dpi_scan_doc(w: &DocWorker, pages: u32) -> DocInfo {
    scan_doc_with_dims(w, 612.0, 792.0, 2550, 3300, pages)
}

/// 3-page mixed PDF: page 0 native text + sticky note, page 1 300-DPI scan, page 2 rotated 90 deg native text.
pub fn mixed_document_pdf(w: &DocWorker, dir: &Path, name: &str) -> PathBuf {
    let mut info = w.new_document(612.0, 792.0, 3).expect("new mixed doc");
    info = w
        .insert_text_block(
            info.id,
            0,
            info.revision,
            rect(72.0, 72.0, 400.0, 60.0),
            para_doc("Mixed page zero native text"),
        )
        .expect("insert text p0")
        .info;
    info = w
        .add_note(
            info.id,
            0,
            info.revision,
            NoteSpec {
                point: (72.0, 180.0),
                contents: "Reviewer note".into(),
                color: [255, 220, 80],
            },
        )
        .expect("add note p0")
        .info;
    let scan_png = make_scan_png(2550, 3300, [240, 236, 225], false, &[800, 1400]);
    info = w
        .place_image(
            info.id,
            1,
            info.revision,
            rect(0.0, 0.0, 612.0, 792.0),
            scan_png,
        )
        .expect("place scan p1")
        .info;
    info = w
        .insert_text_block(
            info.id,
            2,
            info.revision,
            rect(72.0, 72.0, 400.0, 60.0),
            para_doc("Mixed page two rotated text"),
        )
        .expect("insert text p2")
        .info;
    w.rotate_pages(info.id, vec![2], 1).expect("rotate p2");
    let path = dir.join(name);
    w.save_as(info.id, path.clone()).expect("save mixed doc");
    w.close(info.id).expect("close mixed doc");
    path
}

pub fn ocr_line(text: &str, y_top: f32, y_bottom: f32) -> OcrLine {
    OcrLine {
        text: text.to_owned(),
        confidence: 1.0,
        quad: OcrQuad {
            top_left: [0.13, y_top],
            top_right: [0.43, y_top],
            bottom_left: [0.13, y_bottom],
            bottom_right: [0.43, y_bottom],
        },
        words: Vec::new(),
    }
}

pub fn ocr_line_with_words(text: &str, y_top: f32, y_bottom: f32) -> OcrLine {
    let total_len = text.len().max(1) as f32;
    let x_start = 0.13_f32;
    let x_span = 0.30_f32;
    let mut words = Vec::new();
    let mut byte_idx = 0usize;
    for part in text.split(' ') {
        let start = byte_idx;
        let end = start + part.len();
        if !part.is_empty() {
            let left = x_start + (start as f32 / total_len) * x_span;
            let right = x_start + (end as f32 / total_len) * x_span;
            words.push(OcrWord {
                byte_range: start..end,
                quad: OcrQuad {
                    top_left: [left, y_top],
                    top_right: [right, y_top],
                    bottom_left: [left, y_bottom],
                    bottom_right: [right, y_bottom],
                },
            });
        }
        byte_idx = end + 1;
    }
    OcrLine {
        text: text.to_owned(),
        confidence: 1.0,
        quad: OcrQuad {
            top_left: [0.13, y_top],
            top_right: [0.43, y_top],
            bottom_left: [0.13, y_bottom],
            bottom_right: [0.43, y_bottom],
        },
        words,
    }
}

pub fn tinted_multiline_scan(
    w: &DocWorker,
    paper: [u8; 3],
    patterned: bool,
) -> (DocInfo, Vec<OcrLine>) {
    let info = w.new_document(240.0, 300.0, 1).expect("new tinted scan");
    let png = make_scan_png(480, 600, paper, patterned, &[171, 351]);
    let placed = w
        .place_image(info.id, 0, info.revision, rect(0.0, 0.0, 240.0, 300.0), png)
        .expect("place tinted scan")
        .info;
    let lines = vec![
        ocr_line("Рахунок 0417", 0.27, 0.32),
        ocr_line("Total 1200", 0.57, 0.62),
    ];
    (placed, lines)
}

pub fn overlapping_scan_lines_doc(w: &DocWorker) -> (DocInfo, Vec<OcrLine>, Vec<OcrLine>) {
    let info = w.new_document(240.0, 300.0, 1).expect("new overlap scan");
    let png = make_scan_png(480, 600, [229, 215, 184], false, &[171, 351]);
    let placed = w
        .place_image(info.id, 0, info.revision, rect(0.0, 0.0, 240.0, 300.0), png)
        .expect("place overlap scan")
        .info;
    let separable = vec![
        ocr_line("Line A", 0.27, 0.32),
        ocr_line("Line B", 0.317, 0.367),
    ];
    let colliding = vec![
        ocr_line("Line A", 0.27, 0.32),
        ocr_line("Line B", 0.30, 0.35),
    ];
    (placed, separable, colliding)
}

pub fn overprinted_native_pdf(dir: &Path, name: &str, text: &str, dx: f32) -> PathBuf {
    let mut pdf = Document::with_version("1.7");
    let pages_id = pdf.new_object_id();
    let font = pdf.add_object(
        dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" },
    );
    let escaped = pdf_literal(text);
    let stream = format!(
        "BT /F 12 Tf 72 700 Td ({escaped}) Tj ET\n\
         BT /F 12 Tf {:.2} 700 Td ({escaped}) Tj ET",
        72.0 + dx
    );
    let contents = pdf.add_object(Stream::new(dictionary! {}, stream.into_bytes()));
    let page = pdf.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F" => font } },
        "Contents" => contents,
    });
    pdf.set_object(
        pages_id,
        dictionary! { "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1 },
    );
    let root = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    pdf.trailer.set("Root", root);
    let path = dir.join(name);
    pdf.save(&path).expect("save overprinted pdf");
    path
}

pub fn multilingual_pdf(w: &DocWorker, dir: &Path, name: &str) -> PathBuf {
    let mut info = w.new_document(612.0, 792.0, 2).expect("new multilingual");
    info = w
        .insert_text_block(
            info.id,
            0,
            info.revision,
            rect(50.0, 50.0, 500.0, 120.0),
            para_doc_styled(
                "Invoice 0417 — Счёт за услуги — Рахунок за послуги ЇЄІҐ",
                "Noto Sans",
                12.0,
            ),
        )
        .expect("insert multilingual native")
        .info;
    let scan_png = make_scan_png(480, 600, [242, 238, 228], false, &[160, 240, 320]);
    info = w
        .place_image(
            info.id,
            1,
            info.revision,
            rect(0.0, 0.0, 612.0, 792.0),
            scan_png,
        )
        .expect("place scan p1")
        .info;
    let source = w
        .ocr_pages(info.id, info.revision)
        .expect("ocr_pages")
        .source;
    info = w
        .commit_searchable(
            info.id,
            source,
            vec![OcrPageResult {
                page: 1,
                lines: vec![
                    ocr_line("فاتورة ٠٤١٧", 0.25, 0.30),
                    ocr_line("חשבונית 0417", 0.40, 0.45),
                    ocr_line("請求書 漢字 0417", 0.55, 0.60),
                ],
            }],
            Arc::new(AtomicBool::new(false)),
        )
        .expect("commit_searchable rtl+cjk");
    let path = dir.join(name);
    w.save_as(info.id, path.clone()).expect("save multilingual");
    w.close(info.id).expect("close multilingual");
    path
}

#[cfg(unix)]
pub fn make_mock_inpaint_helper(dir: &Path, sleep_ms: u64) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt;

    let model = dir.join("dummy.mlmodelc");
    if !model.exists() {
        std::fs::write(&model, b"model").expect("write dummy model");
    }
    let helper = dir.join(format!("inpaint_helper_{sleep_ms}.sh"));
    let sleep_cmd = if sleep_ms > 0 {
        format!("sleep {:.3}\n", sleep_ms as f64 / 1000.0)
    } else {
        String::new()
    };
    let script = format!("#!/bin/sh\ncat >/dev/null\n{sleep_cmd}head -c 1920000 /dev/zero\n");
    std::fs::write(&helper, script).expect("write helper");
    let mut perms = std::fs::metadata(&helper)
        .expect("stat helper")
        .permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&helper, perms).expect("chmod helper");
    (helper, model)
}

#[cfg(unix)]
pub fn make_gated_inpaint_helper(dir: &Path, tag: &str) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt;

    let model = dir.join(format!("dummy_{tag}.mlmodelc"));
    if !model.exists() {
        std::fs::write(&model, b"model").expect("write dummy model");
    }
    let helper = dir.join(format!("inpaint_gated_{tag}.sh"));
    let started = dir.join(format!("started_{tag}"));
    let proceed = dir.join(format!("proceed_{tag}"));
    let script = format!(
        "#!/bin/sh\ncat >/dev/null\n: > '{}'\ni=0\nwhile [ ! -f '{}' ] && [ $i -lt 500 ]; do\n  sleep 0.01\n  i=$((i+1))\ndone\nhead -c 1920000 /dev/zero\n",
        started.display(),
        proceed.display(),
    );
    std::fs::write(&helper, script).expect("write gated helper");
    let mut perms = std::fs::metadata(&helper)
        .expect("stat helper")
        .permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&helper, perms).expect("chmod helper");
    (helper, model, started, proceed)
}

#[cfg(unix)]
pub fn synthetic_inpaint_helper(dir: &Path, sleep_ms: u64) -> (PathBuf, PathBuf) {
    make_mock_inpaint_helper(dir, sleep_ms)
}

#[cfg(unix)]
pub fn synthetic_failing_inpaint_helper(
    dir: &Path,
    name: &str,
    exit_code: i32,
    stdout_bytes: usize,
) -> (PathBuf, PathBuf) {
    use std::os::unix::fs::PermissionsExt;

    let model = dir.join("dummy.mlmodelc");
    if !model.exists() {
        std::fs::write(&model, b"model").expect("write dummy model");
    }
    let helper = dir.join(name);
    let script =
        format!("#!/bin/sh\ncat >/dev/null\nhead -c {stdout_bytes} /dev/zero\nexit {exit_code}\n");
    std::fs::write(&helper, script).expect("write failing helper");
    let mut perms = std::fs::metadata(&helper)
        .expect("stat helper")
        .permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&helper, perms).expect("chmod helper");
    (helper, model)
}

pub fn is_png_bytes(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
}

pub fn decode_png(bytes: &[u8]) -> RgbaImage {
    image::load_from_memory(bytes)
        .expect("decode png")
        .to_rgba8()
}

pub fn png_dims(bytes: &[u8]) -> (u32, u32) {
    let img = image::load_from_memory(bytes).expect("decode png");
    (img.width(), img.height())
}

pub fn dark_pixel_count(bytes: &[u8]) -> usize {
    let img = image::load_from_memory(bytes)
        .expect("decode png")
        .to_luma8();
    img.pixels().filter(|p| p.0[0] < 128).count()
}

pub fn render_full_page(w: &DocWorker, doc: DocId, page: u32, scale: f32) -> RgbaImage {
    let info = w.info(doc).expect("doc info");
    let p = &info.pages[page as usize];
    let png = w
        .render_tile(TileRequest {
            doc,
            page,
            scale,
            x: 0,
            y: 0,
            w: (p.width_pt * scale).ceil() as u32,
            h: (p.height_pt * scale).ceil() as u32,
        })
        .expect("render full page");
    decode_png(&png)
}

pub fn max_channel_diff(a: &RgbaImage, b: &RgbaImage) -> u8 {
    assert_eq!(a.dimensions(), b.dimensions());
    a.pixels()
        .zip(b.pixels())
        .flat_map(|(pa, pb)| pa.0.iter().zip(pb.0.iter()).map(|(x, y)| x.abs_diff(*y)))
        .max()
        .unwrap_or(0)
}

pub fn pixel_at(img: &RgbaImage, scale: f32, x_pt: f32, y_pt: f32) -> [u8; 3] {
    let p = img
        .get_pixel((x_pt * scale) as u32, (y_pt * scale) as u32)
        .0;
    [p[0], p[1], p[2]]
}

pub fn assert_same_outside(a: &RgbaImage, b: &RgbaImage, scale: f32, regions: &[RectPt], pad: f32) {
    assert_eq!(a.dimensions(), b.dimensions());
    for (x, y, p) in a.enumerate_pixels() {
        let (xp, yp) = (x as f32 / scale, y as f32 / scale);
        let inside = regions.iter().any(|r| {
            xp >= r.x - pad && xp <= r.x + r.w + pad && yp >= r.y - pad && yp <= r.y + r.h + pad
        });
        if !inside {
            let q = b.get_pixel(x, y);
            assert!(
                p.0.iter().zip(q.0).all(|(m, n)| m.abs_diff(n) <= 2),
                "pixel {x},{y} changed outside regions: {p:?} -> {q:?}"
            );
        }
    }
}

#[derive(Clone, Debug)]
pub struct BenchStats {
    pub samples_ms: Vec<f64>,
    pub min_ms: f64,
    pub median_ms: f64,
    pub mean_ms: f64,
    pub p95_ms: f64,
}

impl BenchStats {
    pub fn build_profile() -> &'static str {
        if cfg!(debug_assertions) {
            "dev"
        } else {
            "release"
        }
    }

    pub fn from_durations(durations: &[Duration]) -> Self {
        let samples_ms: Vec<f64> = durations.iter().map(|d| d.as_secs_f64() * 1000.0).collect();
        Self::from_ms(&samples_ms)
    }

    pub fn from_ms(samples: &[f64]) -> Self {
        if samples.is_empty() {
            return Self {
                samples_ms: Vec::new(),
                min_ms: 0.0,
                median_ms: 0.0,
                mean_ms: 0.0,
                p95_ms: 0.0,
            };
        }
        let mut sorted = samples.to_vec();
        sorted.sort_by(f64::total_cmp);
        let n = sorted.len();
        let min_ms = sorted[0];
        let median_ms = if n % 2 == 1 {
            sorted[n / 2]
        } else {
            (sorted[n / 2 - 1] + sorted[n / 2]) * 0.5
        };
        let mean_ms = sorted.iter().sum::<f64>() / (n as f64);
        let p95_rank = ((n as f64) * 0.95).ceil() as usize;
        let p95_idx = p95_rank.saturating_sub(1).min(n - 1);
        let p95_ms = sorted[p95_idx];
        Self {
            samples_ms: samples.to_vec(),
            min_ms,
            median_ms,
            mean_ms,
            p95_ms,
        }
    }

    pub fn format_summary(&self, label: &str) -> String {
        format!(
            "{label}[profile={} n={} min={:.2}ms median={:.2}ms mean={:.2}ms p95={:.2}ms]",
            Self::build_profile(),
            self.samples_ms.len(),
            self.min_ms,
            self.median_ms,
            self.mean_ms,
            self.p95_ms
        )
    }

    pub fn to_json(&self) -> Value {
        json!({
            "profile": Self::build_profile(),
            "n": self.samples_ms.len(),
            "min_ms": self.min_ms,
            "median_ms": self.median_ms,
            "mean_ms": self.mean_ms,
            "p95_ms": self.p95_ms,
            "samples_ms": self.samples_ms,
        })
    }
}
