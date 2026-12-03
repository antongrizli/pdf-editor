#![allow(dead_code)]

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use lopdf::{dictionary, Object, Stream};
use pdf_core::DocWorker;
use tempfile::TempDir;

/// Process-wide worker: PDFium must not be initialised repeatedly in one process.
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

/// Letter page: "Hello world" with its baseline at y=700 and "Second line" at y=680 (Helvetica 12,
/// left edge x=72), optionally rotated and/or cropped.
pub fn text_lines_fixture(dir: &Path, rotate: i64, crop: Option<[i64; 4]>) -> PathBuf {
    use lopdf::{dictionary, Document, Object, Stream};
    let mut pdf = Document::with_version("1.7");
    let pages = pdf.new_object_id();
    let font = pdf.add_object(
        dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" },
    );
    let contents = pdf.add_object(Stream::new(
        dictionary! {},
        b"BT /F 12 Tf 72 700 Td (Hello world) Tj 0 -20 Td (Second line) Tj ET".to_vec(),
    ));
    let mut page = dictionary! {
        "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F" => font } },
        "Contents" => contents, "Rotate" => rotate,
    };
    if let Some([a, b, c, d]) = crop {
        page.set("CropBox", vec![a.into(), b.into(), c.into(), d.into()]);
    }
    let page = pdf.add_object(page);
    pdf.set_object(
        pages,
        dictionary! { "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1 },
    );
    let root = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    pdf.trailer.set("Root", root);
    let path = dir.join(format!("lines-{rotate}-{}.pdf", crop.is_some()));
    pdf.save(&path).unwrap();
    path
}

/// The whole page as an RGBA image at `scale` pixels per point.
pub fn render_page(w: &DocWorker, doc: pdf_core::DocId, page: u32, scale: f32) -> image::RgbaImage {
    let info = w.info(doc).unwrap();
    let size = &info.pages[page as usize];
    let png = w
        .render_tile(pdf_core::TileRequest {
            doc,
            page,
            scale,
            x: 0,
            y: 0,
            w: (size.width_pt * scale).ceil() as u32,
            h: (size.height_pt * scale).ceil() as u32,
        })
        .unwrap();
    image::load_from_memory(&png).unwrap().to_rgba8()
}

/// One page (letter, upright) with the given annotation objects in `/Annots`; `make` adds objects
/// to the document and returns the `/Annots` entries.
pub fn page_with_annots(
    dir: &Path,
    name: &str,
    make: impl FnOnce(&mut lopdf::Document) -> Object,
) -> PathBuf {
    let mut pdf = lopdf::Document::with_version("1.7");
    let pages = pdf.new_object_id();
    let font = pdf.add_object(
        dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" },
    );
    let contents = pdf.add_object(Stream::new(
        dictionary! {},
        b"BT /F 12 Tf 72 700 Td (Hello world) Tj ET".to_vec(),
    ));
    let annots = make(&mut pdf);
    let page = pdf.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F" => font } },
        "Contents" => contents, "Annots" => annots,
    });
    pdf.set_object(
        pages,
        dictionary! { "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1 },
    );
    let root = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    pdf.trailer.set("Root", root);
    let path = dir.join(name);
    pdf.save(&path).unwrap();
    path
}

/// RGB of the pixel at displayed point (`x`, `y`) in a render made at `scale`.
pub fn pixel_at(image: &image::RgbaImage, scale: f32, x: f32, y: f32) -> [u8; 3] {
    let p = image.get_pixel((x * scale) as u32, (y * scale) as u32).0;
    [p[0], p[1], p[2]]
}

/// Asserts every pixel more than `pad` points outside all `regions` is equal in both renders.
pub fn assert_same_outside(
    a: &image::RgbaImage,
    b: &image::RgbaImage,
    scale: f32,
    regions: &[pdf_core::RectPt],
    pad: f32,
) {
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
                "pixel {x},{y} changed outside the regions: {p:?} -> {q:?}"
            );
        }
    }
}

/// What a form fixture adds to its pages: the top-level `/Fields`, the widget annotations of each
/// page, extra `/AcroForm` keys and extra keys for every page dictionary.
pub struct FormParts {
    pub fields: Vec<lopdf::ObjectId>,
    pub annots: Vec<Vec<lopdf::ObjectId>>,
    pub acroform: lopdf::Dictionary,
    pub page: lopdf::Dictionary,
}

/// A document of `pages` letter pages with a form built by `make`.
pub fn form_pdf(
    dir: &Path,
    name: &str,
    pages: usize,
    make: impl FnOnce(&mut lopdf::Document) -> FormParts,
) -> PathBuf {
    let mut pdf = lopdf::Document::with_version("1.7");
    let pages_id = pdf.new_object_id();
    let font = pdf.add_object(
        dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" },
    );
    let parts = make(&mut pdf);
    let mut kids = Vec::new();
    for index in 0..pages {
        let contents = pdf.add_object(Stream::new(
            dictionary! {},
            b"BT /F 12 Tf 72 740 Td (Form) Tj ET".to_vec(),
        ));
        let mut page = dictionary! {
            "Type" => "Page", "Parent" => pages_id,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F" => font } },
            "Contents" => contents,
        };
        for (key, value) in parts.page.iter() {
            page.set(key.clone(), value.clone());
        }
        if let Some(list) = parts.annots.get(index).filter(|l| !l.is_empty()) {
            page.set(
                "Annots",
                list.iter()
                    .map(|id| Object::Reference(*id))
                    .collect::<Vec<_>>(),
            );
        }
        kids.push(Object::Reference(pdf.add_object(page)));
    }
    pdf.set_object(
        pages_id,
        dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => pages as i64 },
    );
    let mut form = dictionary! {
        "Fields" => parts.fields.iter().map(|id| Object::Reference(*id)).collect::<Vec<_>>(),
    };
    for (key, value) in parts.acroform.iter() {
        form.set(key.clone(), value.clone());
    }
    let root = pdf
        .add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id, "AcroForm" => form });
    pdf.trailer.set("Root", root);
    let path = dir.join(name);
    pdf.save(&path).unwrap();
    path
}
