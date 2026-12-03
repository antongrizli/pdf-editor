mod common;

use std::io::Cursor;
use std::sync::{atomic::AtomicBool, Arc};

use image::{ImageFormat, Rgb, RgbImage};
use ocr::{OcrLine, OcrQuad, OcrWord};
use pdf_core::{CoreError, DocId, DocInfo, DocWorker, OcrPageResult, RectPt};

fn bitmap() -> Vec<u8> {
    let mut png = Cursor::new(Vec::new());
    RgbImage::from_pixel(32, 24, Rgb([235, 222, 191]))
        .write_to(&mut png, ImageFormat::Png)
        .unwrap();
    png.into_inner()
}

fn quad(x: f32, right: f32) -> OcrQuad {
    OcrQuad {
        top_left: [x, 0.25],
        top_right: [right, 0.25],
        bottom_left: [x, 0.30],
        bottom_right: [right, 0.30],
    }
}

fn line() -> OcrLine {
    let first = "Рахунок";
    let text = "Рахунок 0417".to_owned();
    let second = first.len() + 1;
    let end = text.len();
    OcrLine {
        text,
        confidence: 1.0,
        quad: quad(0.1, 0.39),
        words: vec![
            OcrWord {
                byte_range: 0..first.len(),
                quad: quad(0.1, 0.27),
            },
            OcrWord {
                byte_range: second..end,
                quad: quad(0.30, 0.39),
            },
        ],
    }
}

fn scan(w: &DocWorker, pages: u32) -> DocInfo {
    let mut info = w.new_document(240.0, 300.0, pages).unwrap();
    let rect = RectPt {
        x: 0.,
        y: 0.,
        w: 240.,
        h: 300.,
    };
    for page in 0..pages {
        info = w
            .place_image(info.id, page, info.revision, rect, bitmap())
            .unwrap()
            .info;
    }
    info
}

fn batch(
    w: &DocWorker,
    doc: &DocInfo,
    pages: Vec<OcrPageResult>,
    cancel: bool,
) -> Result<DocInfo, CoreError> {
    let token = w.ocr_pages(doc.id, doc.revision).unwrap().source;
    w.commit_searchable(doc.id, token, pages, Arc::new(AtomicBool::new(cancel)))
}

fn pixels(w: &DocWorker, id: DocId, page: u32) -> image::RgbaImage {
    common::render_page(w, id, page, 1.0)
}

#[test]
fn searchable_layer_keeps_characters_outside_the_bundled_font() {
    let worker = common::worker();
    let doc = scan(&worker, 1);
    let before = pixels(&worker, doc.id, 0);
    let mut recognized = line();
    recognized.text = "Invoice ▶ 漢 0417".into();
    recognized.words.clear();
    batch(
        &worker,
        &doc,
        vec![OcrPageResult {
            page: 0,
            lines: vec![recognized],
        }],
        false,
    )
    .unwrap();
    for character in ["▶", "漢"] {
        assert_eq!(worker.search(doc.id, character.into()).unwrap()[0].page, 0);
    }
    assert_eq!(pixels(&worker, doc.id, 0), before);
    worker.close(doc.id).unwrap();
}

#[test]
fn searchable_layer_preserves_pixels_and_is_one_undo_step() {
    let w = common::worker();
    let doc = scan(&w, 2);
    let before = [pixels(&w, doc.id, 0), pixels(&w, doc.id, 1)];
    let mut fallback = line();
    fallback.text = "Invoice 0417".into();
    fallback.words.clear();
    let after = batch(
        &w,
        &doc,
        vec![
            OcrPageResult {
                page: 0,
                lines: vec![line()],
            },
            OcrPageResult {
                page: 1,
                lines: vec![fallback],
            },
        ],
        false,
    )
    .unwrap();
    assert_eq!(after.revision, doc.revision + 1);
    assert_eq!(w.search(doc.id, "Рахунок 0417".into()).unwrap()[0].page, 0);
    assert_eq!(w.search(doc.id, "Invoice 0417".into()).unwrap()[0].page, 1);
    for page in 0..2 {
        assert_eq!(pixels(&w, doc.id, page), before[page as usize]);
    }
    assert!(w
        .ocr_pages(doc.id, after.revision)
        .unwrap()
        .pages
        .iter()
        .all(|page| !page.eligible));
    let repeated = batch(
        &w,
        &after,
        vec![OcrPageResult {
            page: 0,
            lines: vec![line()],
        }],
        false,
    )
    .unwrap();
    assert_eq!(repeated.revision, after.revision);
    w.undo(doc.id).unwrap();
    assert!(w.search(doc.id, "0417".into()).unwrap().is_empty());
    w.redo(doc.id).unwrap();
    assert_eq!(w.search(doc.id, "0417".into()).unwrap().len(), 2);

    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("searchable.pdf");
    w.save_as(doc.id, path.clone()).unwrap();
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
    let extraction = std::process::Command::new("pdftotext")
        .arg(&path)
        .arg("-")
        .output()
        .or_else(|_| {
            std::process::Command::new("gs")
                .args([
                    "-q",
                    "-dBATCH",
                    "-dNOPAUSE",
                    "-sDEVICE=txtwrite",
                    "-sOutputFile=-",
                ])
                .arg(&path)
                .output()
        });
    if let Ok(extraction) = extraction {
        assert!(
            extraction.status.success(),
            "{}",
            String::from_utf8_lossy(&extraction.stderr)
        );
        let text = String::from_utf8_lossy(&extraction.stdout);
        assert!(
            text.split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .contains("Рахунок 0417"),
            "{text}"
        );
    }
    let reopened = w.open(path, None).unwrap();
    assert_eq!(
        w.search(reopened.id, "Рахунок 0417".into()).unwrap().len(),
        1
    );
}

#[test]
fn malformed_later_page_and_cancellation_keep_the_original_revision() {
    let w = common::worker();
    let doc = scan(&w, 2);
    let mut broken = line();
    broken.words[0].quad = quad(0.3, 0.3);
    assert!(batch(
        &w,
        &doc,
        vec![
            OcrPageResult {
                page: 0,
                lines: vec![line()]
            },
            OcrPageResult {
                page: 1,
                lines: vec![broken]
            },
        ],
        false
    )
    .is_err());
    assert!(w.search(doc.id, "0417".into()).unwrap().is_empty());
    assert_eq!(doc.revision, w.info(doc.id).unwrap().revision);
    assert!(matches!(
        batch(
            &w,
            &doc,
            vec![OcrPageResult {
                page: 0,
                lines: vec![line()]
            }],
            true
        ),
        Err(CoreError::Cancelled)
    ));
    assert_eq!(doc.revision, w.info(doc.id).unwrap().revision);
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "requires English and Cyrillic Apple Vision models on this host"]
fn vision_scan_becomes_searchable_after_reopening() {
    use ocr::{OcrEngine, VisionEngine};

    let w = common::worker();
    let original = w.new_document(595.0, 842.0, 1).unwrap();
    let rect = RectPt {
        x: 0.,
        y: 0.,
        w: 595.,
        h: 842.,
    };
    let source_png = include_bytes!("../../ocr/tests/fixtures/mixed.png").to_vec();
    let doc = w
        .place_image(original.id, 0, original.revision, rect, source_png)
        .unwrap()
        .info;
    let token = w.ocr_pages(doc.id, doc.revision).unwrap().source;
    let raster = w.ocr_raster(doc.id, token, 0).unwrap();
    let languages = ["en-US", "ru-RU", "uk-UA"].map(str::to_owned);
    let lines = std::thread::spawn(move || VisionEngine.recognize(&raster.pixels, &languages))
        .join()
        .unwrap()
        .unwrap();
    assert_eq!(lines.len(), 3);
    w.commit_searchable(
        doc.id,
        token,
        vec![OcrPageResult { page: 0, lines }],
        Arc::new(AtomicBool::new(false)),
    )
    .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("vision-ocr.pdf");
    w.save_as(doc.id, path.clone()).unwrap();
    let reopened = w.open(path, None).unwrap();
    for phrase in [
        "Invoice number 0417",
        "Счёт за услуги",
        "Рахунок за послуги",
    ] {
        assert_eq!(
            w.search(reopened.id, phrase.into()).unwrap().len(),
            1,
            "{phrase}"
        );
    }
}

#[test]
fn rotated_crop_retains_ocr_selection_geometry() {
    let w = common::worker();
    let doc = scan(&w, 1);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rotated-scan.pdf");
    w.save_as(doc.id, path.clone()).unwrap();
    let mut pdf = lopdf::Document::load(&path).unwrap();
    let page = *pdf.get_pages().values().next().unwrap();
    let dict = pdf.get_dictionary_mut(page).unwrap();
    dict.set("Rotate", 90);
    dict.set(
        "CropBox",
        vec![10.into(), 20.into(), 230.into(), 280.into()],
    );
    pdf.save(&path).unwrap();
    let doc = w.open(path, None).unwrap();

    let mut recognized = line();
    recognized.words.clear();
    let edge = OcrLine {
        text: "Edge text".into(),
        confidence: 1.0,
        quad: quad(0.83, 0.97),
        words: Vec::new(),
    };
    let before = pixels(&w, doc.id, 0);
    batch(
        &w,
        &doc,
        vec![OcrPageResult {
            page: 0,
            lines: vec![recognized, edge],
        }],
        false,
    )
    .unwrap();
    assert_eq!(before, pixels(&w, doc.id, 0));
    let edge_hit = w.search(doc.id, "Edge text".into()).unwrap();
    assert_eq!(edge_hit.len(), 1);
    assert!(edge_hit[0].rects[0].x > 210.0);
    let hits = w.search(doc.id, "Рахунок 0417".into()).unwrap();
    assert_eq!(hits.len(), 1);
    let rect = hits[0].rects[0];
    assert!((25.0..=32.0).contains(&rect.x), "{rect:?}");
    assert!((50.0..=68.0).contains(&rect.y), "{rect:?}");
    let middle = rect.y + rect.h / 2.0;
    let picked = w
        .select_text(
            doc.id,
            0,
            (rect.x + 1.0, middle),
            (rect.x + rect.w - 1.0, middle),
        )
        .unwrap();
    assert_eq!(picked.text, "Рахунок 0417");
}

#[test]
fn a_batch_embeds_one_font() {
    let w = common::worker();
    let doc = scan(&w, 3);
    let texts = ["Alpha 101", "Бета 202", "Gamma 303"];
    let pages = texts
        .iter()
        .enumerate()
        .map(|(page, text)| {
            let mut recognized = line();
            recognized.text = (*text).into();
            recognized.words.clear();
            OcrPageResult {
                page: page as u32,
                lines: vec![recognized],
            }
        })
        .collect();
    batch(&w, &doc, pages, false).unwrap();
    for (page, text) in texts.iter().enumerate() {
        assert_eq!(
            w.search(doc.id, (*text).into()).unwrap()[0].page,
            page as u32
        );
    }
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("one-font.pdf");
    w.save_as(doc.id, path.clone()).unwrap();
    let saved = lopdf::Document::load(&path).unwrap();
    let fonts = saved
        .objects
        .values()
        .filter(|object| {
            object.as_dict().is_ok_and(|dict| {
                dict.get(b"Subtype")
                    .and_then(lopdf::Object::as_name)
                    .is_ok_and(|name| name == b"Type0")
            })
        })
        .count();
    assert_eq!(fonts, 1);
    for page in saved.page_iter() {
        assert_eq!(saved.get_page_fonts(page).unwrap().len(), 1);
    }
}
