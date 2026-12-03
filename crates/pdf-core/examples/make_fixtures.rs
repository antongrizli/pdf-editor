//! Generates `tests/fixtures/three_pages.pdf`.
//! Usage: make_fixtures <pdfium-lib-dir> <output.pdf>

use pdfium_render::prelude::*;

fn main() {
    let mut args = std::env::args().skip(1);
    let lib_dir = args
        .next()
        .expect("usage: make_fixtures <pdfium-lib-dir> <output.pdf>");
    let out = args
        .next()
        .expect("usage: make_fixtures <pdfium-lib-dir> <output.pdf>");

    let bindings = Pdfium::bind_to_library(Pdfium::pdfium_platform_library_name_at_path(&lib_dir))
        .expect("bind pdfium");
    let pdfium = Pdfium::new(bindings);
    let mut doc = pdfium.create_new_pdf().expect("new pdf");
    let font = doc.fonts_mut().helvetica();

    // (width, height, rotate 90?, text)
    let specs = [
        (612.0, 792.0, false, "Page one alpha"),
        (842.0, 595.0, false, "Page two beta"),
        (612.0, 792.0, true, "Page three Alpha beta"),
    ];
    for (w, h, rotate, text) in specs {
        let mut page = doc
            .pages_mut()
            .create_page_at_end(PdfPagePaperSize::new_custom(
                PdfPoints::new(w),
                PdfPoints::new(h),
            ))
            .expect("page");
        // 72pt from the top-left; PDF origin is bottom-left.
        page.objects_mut()
            .create_text_object(
                PdfPoints::new(72.0),
                PdfPoints::new(h - 72.0),
                text,
                font,
                PdfPoints::new(18.0),
            )
            .expect("text");
        if rotate {
            page.set_rotation(PdfPageRenderRotation::Degrees90);
        }
    }
    doc.save_to_file(&out).expect("save");
}
