//! Generates `tests/fixtures/text_blocks.pdf` and `tests/fixtures/latin_subset.pdf`.
//! Usage: make_text_fixtures <pdfium-lib-dir> <out-dir>
//!
//! Positions in the tables below are x and baseline in points from the displayed top-left.

use std::collections::BTreeSet;
use std::path::Path;

use fonts::{bundled, FontClass};
use pdfium_render::prelude::*;

const W: f32 = 612.0;
const H: f32 = 792.0;

fn main() {
    let mut args = std::env::args().skip(1);
    let usage = "usage: make_text_fixtures <pdfium-lib-dir> <out-dir>";
    let lib_dir = args.next().expect(usage);
    let out_dir = args.next().expect(usage);
    let out_dir = Path::new(&out_dir);

    let bindings = Pdfium::bind_to_library(Pdfium::pdfium_platform_library_name_at_path(&lib_dir))
        .expect("bind pdfium");
    let pdfium = Pdfium::new(bindings);
    text_blocks(&pdfium, &out_dir.join("text_blocks.pdf"));
    latin_subset(&pdfium, &out_dir.join("latin_subset.pdf"));
}

fn width(class: FontClass, bold: bool, italic: bool, text: &str, size: f32) -> f32 {
    let face = bundled(class, bold, italic);
    text.chars()
        .map(|ch| face.advance_em(ch).expect("bundled glyph"))
        .sum::<f32>()
        * size
}

/// Every Latin and Cyrillic character the editor supports that the face has, so the
/// embedded programs stay small but later edits can still reuse them.
fn repertoire(class: FontClass, bold: bool, italic: bool) -> BTreeSet<char> {
    let face = bundled(class, bold, italic);
    let ranges = [
        0x20..=0x7e,
        0xa0..=0xff,
        0x300..=0x30f,
        0x400..=0x45f,
        0x490..=0x491,
        0x2010..=0x2026,
        0x2116..=0x2116,
        0x20ac..=0x20ac,
        0xfb01..=0xfb02,
    ];
    let all: BTreeSet<char> = ranges
        .into_iter()
        .flatten()
        .filter_map(char::from_u32)
        .collect();
    let missing: BTreeSet<char> = face.missing(&all).into_iter().collect();
    all.difference(&missing).copied().collect()
}

fn new_page<'a>(doc: &mut PdfDocument<'a>) -> PdfPage<'a> {
    doc.pages_mut()
        .create_page_at_end(PdfPagePaperSize::new_custom(
            PdfPoints::new(W),
            PdfPoints::new(H),
        ))
        .expect("page")
}

/// Places `text` with its origin at displayed (x, baseline) on an unrotated page.
fn put<'a>(
    page: &mut PdfPage<'a>,
    font: PdfFontToken,
    size: f32,
    text: &str,
    x: f32,
    baseline: f32,
) -> PdfPageObject<'a> {
    page.objects_mut()
        .create_text_object(
            PdfPoints::new(x),
            PdfPoints::new(H - baseline),
            text,
            font,
            PdfPoints::new(size),
        )
        .expect("text")
}

fn text_blocks(pdfium: &Pdfium, out: &Path) {
    let mut doc = pdfium.create_new_pdf().expect("new pdf");
    let load = |doc: &mut PdfDocument, class, bold, italic| {
        let program = bundled(class, bold, italic)
            .subset(&repertoire(class, bold, italic))
            .expect("subset noto");
        doc.fonts_mut()
            .load_true_type_from_bytes(&program, true)
            .expect("load noto")
    };
    let sans = load(&mut doc, FontClass::Sans, false, false);
    let sans_bold = load(&mut doc, FontClass::Sans, true, false);
    let sans_italic = load(&mut doc, FontClass::Sans, false, true);
    let serif = load(&mut doc, FontClass::Serif, false, false);
    let helvetica = doc.fonts_mut().helvetica();

    // Page 0.
    let mut page = new_page(&mut doc);
    put(&mut page, sans_bold, 20.0, "Quarterly Report", 72.0, 90.0);
    // B1: every line is split into two text objects at a word boundary.
    let space = width(FontClass::Serif, false, false, " ", 11.0);
    for (first, second, baseline) in [
        ("The quick brown fox jumps", "over the lazy dog and", 130.0),
        ("keeps running across the", "wide green field until", 144.0),
        ("the sun", "sets.", 158.0),
    ] {
        put(&mut page, serif, 11.0, first, 72.0, baseline);
        let x = 72.0 + width(FontClass::Serif, false, false, first, 11.0) + space;
        put(&mut page, serif, 11.0, second, x, baseline);
    }
    put(
        &mut page,
        sans,
        12.0,
        "Съешь же ещё этих мягких",
        72.0,
        200.0,
    );
    put(
        &mut page,
        sans,
        12.0,
        "французских булок, да выпей чаю.",
        72.0,
        215.0,
    );
    let caption = "Centered caption";
    let caption_x = 306.0 - width(FontClass::Sans, false, true, caption, 10.0) / 2.0;
    put(&mut page, sans_italic, 10.0, caption, caption_x, 250.0);
    for baseline in [300.0, 314.0] {
        put(&mut page, sans, 11.0, "Left column text", 72.0, baseline);
        put(&mut page, sans, 11.0, "Right column text", 340.0, baseline);
    }
    for (x, cells) in [
        (72.0, ["Name", "Apple", "Pear"]),
        (200.0, ["Qty", "3", "5"]),
        (330.0, ["Price", "1.20", "0.80"]),
    ] {
        for (cell, baseline) in cells.into_iter().zip([360.0, 374.0, 388.0]) {
            put(&mut page, sans, 11.0, cell, x, baseline);
        }
    }
    let mut rotated = put(&mut page, sans, 12.0, "Rotated note", 0.0, H);
    rotated
        .rotate_counter_clockwise_degrees(45.0)
        .and_then(|()| rotated.translate(PdfPoints::new(400.0), PdfPoints::new(H - 500.0)))
        .expect("rotate");
    let mut hidden = put(&mut page, sans, 12.0, "hidden ocr", 72.0, 560.0);
    hidden
        .as_text_object_mut()
        .expect("text object")
        .set_render_mode(PdfPageTextRenderMode::Invisible)
        .expect("render mode");
    let covered = "Covered words";
    put(&mut page, sans, 12.0, covered, 72.0, 620.0);
    let half = width(FontClass::Sans, false, false, covered, 12.0) / 2.0;
    page.objects_mut()
        .create_path_object_rect(
            PdfRect::new_from_values(H - 624.0, 70.0, H - 608.0, 72.0 + half),
            None,
            None,
            Some(PdfColor::new(128, 128, 128, 255)),
        )
        .expect("cover");
    let gapped = format!("Alpha{}Beta", " ".repeat(40));
    put(&mut page, sans, 10.0, &gapped, 72.0, 680.0);

    // Page 1: /Rotate 90 with an offset CropBox. Displayed (dx, dy) is user (36 + dy, 36 + dx).
    let mut page = new_page(&mut doc);
    page.boundaries_mut()
        .set_crop(PdfRect::new_from_values(36.0, 36.0, 756.0, 576.0))
        .expect("crop");
    page.set_rotation(PdfPageRenderRotation::Degrees90);
    let (dx, dy) = (72.0, 72.0);
    let mut upright = page
        .objects_mut()
        .create_text_object(
            PdfPoints::ZERO,
            PdfPoints::ZERO,
            "Rotated page text",
            sans,
            PdfPoints::new(12.0),
        )
        .expect("text");
    upright
        .apply_matrix(PdfMatrix::new(0.0, 1.0, -1.0, 0.0, 36.0 + dy, 36.0 + dx))
        .expect("matrix");
    page.objects_mut()
        .create_text_object(
            PdfPoints::new(300.0),
            PdfPoints::new(400.0),
            "Sideways",
            sans,
            PdfPoints::new(12.0),
        )
        .expect("text");

    // Page 2: ligatures and a decomposed combining mark.
    let mut page = new_page(&mut doc);
    put(
        &mut page,
        sans,
        12.0,
        "\u{fb01}nal \u{fb02}ow \u{0438}\u{0306}",
        72.0,
        100.0,
    );

    // Page 3: a simple (non-embedded) Type1 font.
    let mut page = new_page(&mut doc);
    put(
        &mut page,
        helvetica,
        12.0,
        "Plain Helvetica paragraph for tier one.",
        72.0,
        100.0,
    );

    doc.save_to_file(out).expect("save text_blocks");
}

fn latin_subset(pdfium: &Pdfium, out: &Path) {
    let text = "Hello World";
    let chars: BTreeSet<char> = text.chars().collect();
    let subset = bundled(FontClass::Sans, false, false)
        .subset(&chars)
        .expect("subset");
    let mut doc = pdfium.create_new_pdf().expect("new pdf");
    let font = doc
        .fonts_mut()
        .load_true_type_from_bytes(&subset, true)
        .expect("load subset");
    let mut page = new_page(&mut doc);
    put(&mut page, font, 14.0, text, 72.0, 100.0);
    doc.save_to_file(out).expect("save latin_subset");
}
