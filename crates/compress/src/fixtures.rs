//! Deterministic PDF builders for tests (feature `test-fixtures`).

use flate2::{write::ZlibEncoder, Compression};
use image::{codecs::jpeg::JpegEncoder, ExtendedColorType};
use lopdf::{
    dictionary, Document, EncryptionState, EncryptionVersion, Object, ObjectId, Permissions, Stream,
};
use std::io::Write;

const LETTER_W: i64 = 612;
const LETTER_H: i64 = 792;

fn rng(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

fn zlib(data: &[u8]) -> Vec<u8> {
    let mut e = ZlibEncoder::new(Vec::new(), Compression::default());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

fn new_doc() -> (Document, ObjectId, ObjectId) {
    let mut doc = Document::with_version("1.4");
    doc.trailer.set(
        "ID",
        Object::Array(vec![
            Object::string_literal(b"0123456789abcdef"),
            Object::string_literal(b"fedcba9876543210"),
        ]),
    );
    let pages_id = doc.new_object_id();
    let font_id = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    (doc, pages_id, font_id)
}

fn finish(mut doc: Document, pages_id: ObjectId, kids: Vec<Object>) -> Vec<u8> {
    let count = kids.len() as i64;
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {"Type" => "Pages", "Kids" => kids, "Count" => count}),
    );
    let catalog = doc.add_object(dictionary! {"Type" => "Catalog", "Pages" => pages_id});
    let info = doc.add_object(dictionary! {
        "Title" => Object::string_literal("Fixture"),
        "Producer" => Object::string_literal("compress fixtures"),
    });
    doc.trailer.set("Root", catalog);
    doc.trailer.set("Info", info);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

fn add_page(
    doc: &mut Document,
    pages_id: ObjectId,
    resources: lopdf::Dictionary,
    content: String,
) -> Object {
    let contents = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
    Object::Reference(doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), LETTER_W.into(), LETTER_H.into()],
        "Resources" => resources,
        "Contents" => contents,
    }))
}

fn text_block(page: u32) -> String {
    let mut s = String::from("BT\n/F1 12 Tf\n14 TL\n72 720 Td\n");
    s.push_str(&format!("(Quarterly report page {page}) Tj T*\n"));
    for line in 0..40 {
        s.push_str(&format!(
            "(Line {line}: the quick brown fox jumps over the lazy dog) Tj T*\n"
        ));
    }
    s.push_str("ET\n");
    s
}

/// `pages` pages of Helvetica text containing `Quarterly`, uncompressed content streams.
pub fn text_pdf(pages: u32) -> Vec<u8> {
    let (mut doc, pages_id, font_id) = new_doc();
    let kids = (1..=pages)
        .map(|p| {
            let res = dictionary! {"Font" => dictionary! {"F1" => font_id}};
            add_page(&mut doc, pages_id, res, text_block(p))
        })
        .collect();
    finish(doc, pages_id, kids)
}

fn photo_jpeg(px: u32, seed: u64) -> Vec<u8> {
    let mut s = seed | 1;
    let mut rgb = Vec::with_capacity((px * px * 3) as usize);
    for y in 0..px {
        for x in 0..px {
            let n = (rng(&mut s) % 16) as u32;
            rgb.push(((x * 255 / px.max(1)) + n).min(255) as u8);
            rgb.push(((y * 255 / px.max(1)) + n).min(255) as u8);
            rgb.push((((x + y) * 127 / px.max(1)) + n).min(255) as u8);
        }
    }
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, 95)
        .encode(&rgb, px, px, ExtendedColorType::Rgb8)
        .unwrap();
    out
}

fn photo_image(doc: &mut Document, px: u32, seed: u64) -> ObjectId {
    let dict = dictionary! {
        "Type" => "XObject", "Subtype" => "Image",
        "Width" => px as i64, "Height" => px as i64,
        "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8,
        "Filter" => "DCTDecode",
    };
    doc.add_object(Stream::new(dict, photo_jpeg(px, seed)))
}

/// One RGB DCT image (quality 95, smooth noise) per page, full page on Letter.
pub fn photo_pdf(pages: u32, px: u32) -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let kids = (1..=pages)
        .map(|p| {
            let img = photo_image(&mut doc, px, 1000 + u64::from(p));
            let res = dictionary! {"XObject" => dictionary! {"Im0" => img}};
            let content = format!("q {LETTER_W} 0 0 {LETTER_H} 0 0 cm /Im0 Do Q\n");
            add_page(&mut doc, pages_id, res, content)
        })
        .collect();
    finish(doc, pages_id, kids)
}

/// One 8-bit gray Flate image per page at `dpi` on Letter, plus text.
pub fn scan_pdf(pages: u32, dpi: u32) -> Vec<u8> {
    let (mut doc, pages_id, font_id) = new_doc();
    let w = (dpi * 17 / 2) as usize;
    let h = (dpi * 11) as usize;
    let kids = (1..=pages)
        .map(|p| {
            let mut seed = 77 + u64::from(p);
            let mut px = Vec::with_capacity(w * h);
            for y in 0..h {
                for x in 0..w {
                    let ink = (y / (dpi as usize / 6).max(1)).is_multiple_of(3) && !(x / 7).is_multiple_of(5);
                    let base: u8 = if ink { 40 } else { 235 };
                    px.push(base.saturating_add((rng(&mut seed) % 6) as u8));
                }
            }
            let dict = dictionary! {
                "Type" => "XObject", "Subtype" => "Image",
                "Width" => w as i64, "Height" => h as i64,
                "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8,
                "Filter" => "FlateDecode",
            };
            let img = doc.add_object(Stream::new(dict, zlib(&px)));
            let res = dictionary! {
                "XObject" => dictionary! {"Im0" => img},
                "Font" => dictionary! {"F1" => font_id},
            };
            let content = format!(
                "q {LETTER_W} 0 0 {LETTER_H} 0 0 cm /Im0 Do Q\nBT /F1 10 Tf 72 40 Td (Scan page {p}) Tj ET\n"
            );
            add_page(&mut doc, pages_id, res, content)
        })
        .collect();
    finish(doc, pages_id, kids)
}

/// One page with text, a photo in the upper half and a vector rectangle.
pub fn mixed_pdf() -> Vec<u8> {
    let (mut doc, pages_id, font_id) = new_doc();
    let img = photo_image(&mut doc, 600, 4242);
    let res = dictionary! {
        "XObject" => dictionary! {"Im0" => img},
        "Font" => dictionary! {"F1" => font_id},
    };
    let content = "q 400 0 0 300 100 450 cm /Im0 Do Q\n\
        0.2 0.4 0.8 rg 100 100 300 80 re f\n\
        BT /F1 14 Tf 100 400 Td (Quarterly mixed content) Tj ET\n"
        .to_string();
    let page = add_page(&mut doc, pages_id, res, content);
    finish(doc, pages_id, vec![page])
}

fn modify(pdf: &[u8], f: impl FnOnce(&mut Document)) -> Vec<u8> {
    let mut doc = Document::load_mem(pdf).unwrap();
    f(&mut doc);
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

fn catalog_id(doc: &Document) -> ObjectId {
    doc.trailer.get(b"Root").unwrap().as_reference().unwrap()
}

/// Adds a catalog XMP packet; with `pdfa` it carries a `pdfaid:part` claim.
pub fn with_xmp(pdf: Vec<u8>, pdfa: bool) -> Vec<u8> {
    modify(&pdf, |doc| {
        let mut xmp = String::from("<?xpacket begin=\"\"?><x:xmpmeta xmlns:x=\"adobe:ns:meta/\">");
        if pdfa {
            xmp.push_str("<rdf:Description xmlns:pdfaid=\"http://www.aiim.org/pdfa/ns/id/\" pdfaid:part=\"1\" pdfaid:conformance=\"B\"/>");
        }
        for i in 0..200 {
            xmp.push_str(&format!("<!-- filler {i} padding padding padding -->"));
        }
        xmp.push_str("</x:xmpmeta><?xpacket end=\"w\"?>");
        let dict = dictionary! {"Type" => "Metadata", "Subtype" => "XML"};
        let id = doc.add_object(Stream::new(dict, xmp.into_bytes()));
        let root = catalog_id(doc);
        doc.get_dictionary_mut(root).unwrap().set("Metadata", id);
    })
}

/// Adds a (pseudo-random, incompressible) `/Thumb` image to every page.
pub fn with_thumbs(pdf: Vec<u8>) -> Vec<u8> {
    modify(&pdf, |doc| {
        let pages: Vec<ObjectId> = doc.get_pages().values().copied().collect();
        let mut seed = 99;
        for page in pages {
            let data: Vec<u8> = (0..20_000).map(|_| rng(&mut seed) as u8).collect();
            let dict = dictionary! {
                "Type" => "XObject", "Subtype" => "Image", "Width" => 100, "Height" => 200,
                "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8,
            };
            let id = doc.add_object(Stream::new(dict, data));
            doc.get_dictionary_mut(page).unwrap().set("Thumb", id);
        }
    })
}

/// Adds an unreferenced stream of `bytes` pseudo-random bytes.
pub fn with_orphan(pdf: Vec<u8>, bytes: usize) -> Vec<u8> {
    modify(&pdf, |doc| {
        let mut seed = 5;
        let data: Vec<u8> = (0..bytes).map(|_| rng(&mut seed) as u8).collect();
        doc.add_object(Stream::new(dictionary! {}, data));
    })
}

/// Encrypts with an owner password and an EMPTY user password (opens without a prompt).
pub fn encrypted_owner_only(pdf: Vec<u8>) -> Vec<u8> {
    let mut doc = Document::load_mem(&pdf).unwrap();
    let state = EncryptionState::try_from(EncryptionVersion::V2 {
        document: &doc,
        owner_password: "owner-secret",
        user_password: "",
        key_length: 128,
        permissions: Permissions::all(),
    })
    .unwrap();
    doc.encrypt(&state).unwrap();
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

/// Encrypts with a non-empty USER password (a prompt is needed to open it).
pub fn encrypted_user_password(pdf: Vec<u8>, user_password: &str) -> Vec<u8> {
    let mut doc = Document::load_mem(&pdf).unwrap();
    let state = EncryptionState::try_from(EncryptionVersion::V2 {
        document: &doc,
        owner_password: "owner-secret",
        user_password,
        key_length: 128,
        permissions: Permissions::all(),
    })
    .unwrap();
    doc.encrypt(&state).unwrap();
    let mut out = Vec::new();
    doc.save_to(&mut out).unwrap();
    out
}

fn tiny_image(doc: &mut Document) -> ObjectId {
    let dict = dictionary! {
        "Type" => "XObject", "Subtype" => "Image", "Width" => 4, "Height" => 4,
        "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8,
    };
    doc.add_object(Stream::new(
        dict,
        (0..16u8).map(|v| v * 16).collect::<Vec<u8>>(),
    ))
}

/// One page whose raw content stream is `content`, with image `/Im0` in its resources.
pub fn image_page_pdf(content: &str) -> Vec<u8> {
    image_page_bytes_pdf(content.as_bytes())
}

/// Like [`image_page_pdf`] with arbitrary (binary) content bytes.
pub fn image_page_bytes_pdf(content: &[u8]) -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let img = tiny_image(&mut doc);
    let res = dictionary! {"XObject" => dictionary! {"Im0" => img}};
    let contents = doc.add_object(Stream::new(dictionary! {}, content.to_vec()));
    let page = Object::Reference(doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), LETTER_W.into(), LETTER_H.into()],
        "Resources" => res,
        "Contents" => contents,
    }));
    finish(doc, pages_id, vec![page])
}

/// One image XObject drawn on page 1 at 2 x 2 in and on page 2 at 4 x 4 in.
pub fn shared_image_pdf() -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let img = tiny_image(&mut doc);
    let kids = [144, 288]
        .iter()
        .map(|pt| {
            let res = dictionary! {"XObject" => dictionary! {"Im0" => img}};
            add_page(
                &mut doc,
                pages_id,
                res,
                format!("q {pt} 0 0 {pt} 0 0 cm /Im0 Do Q\n"),
            )
        })
        .collect();
    finish(doc, pages_id, kids)
}

/// A 2 x 2 in image drawn inside a form XObject with `/Matrix [0.5 0 0 0.5 0 0]`.
pub fn form_image_pdf() -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let img = tiny_image(&mut doc);
    let form = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Matrix" => vec![0.5f32.into(), 0.into(), 0.into(), 0.5f32.into(), 0.into(), 0.into()],
            "Resources" => dictionary! {"XObject" => dictionary! {"Im0" => img}},
        },
        b"q 144 0 0 144 0 0 cm /Im0 Do Q\n".to_vec(),
    ));
    let res = dictionary! {"XObject" => dictionary! {"Fm0" => form}};
    let page = add_page(&mut doc, pages_id, res, "/Fm0 Do\n".into());
    finish(doc, pages_id, vec![page])
}

/// A 3 x 2 in image under a 90 degree rotation (`0 216 -144 0`).
pub fn rotated_image_pdf() -> Vec<u8> {
    image_page_pdf("q 0 216 -144 0 0 0 cm /Im0 Do Q\n")
}

/// A page with one inline image and one XObject image.
pub fn inline_image_pdf() -> Vec<u8> {
    let mut c = b"q 100 0 0 100 0 0 cm BI /W 2 /H 2 /BPC 8 /CS /G ID ".to_vec();
    c.extend_from_slice(&[0x10, 0x80, 0xF0, 0x30]);
    c.extend_from_slice(b"\nEI Q\nq 72 0 0 72 0 0 cm /Im0 Do Q\n");
    image_page_bytes_pdf(&c)
}

/// A form that draws an image and then itself.
pub fn cyclic_form_pdf() -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let img = tiny_image(&mut doc);
    let form_id = doc.new_object_id();
    let form = Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! {
                "XObject" => dictionary! {"Im0" => img, "Fm0" => form_id},
            },
        },
        b"q 144 0 0 144 0 0 cm /Im0 Do Q /Fm0 Do\n".to_vec(),
    );
    doc.objects.insert(form_id, Object::Stream(form));
    let res = dictionary! {"XObject" => dictionary! {"Fm0" => form_id}};
    let page = add_page(&mut doc, pages_id, res, "/Fm0 Do\n".into());
    finish(doc, pages_id, vec![page])
}

/// Like [`image_page_pdf`] but the page content is Flate with an INDIRECT `/DecodeParms`
/// (a predictor), which lopdf would ignore; the stream must be treated as unparsed.
pub fn indirect_parms_content_pdf() -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let img = tiny_image(&mut doc);
    let parms = doc.add_object(dictionary! {"Predictor" => 12, "Columns" => 8});
    let content = doc.add_object(Stream::new(
        dictionary! {"Filter" => "FlateDecode", "DecodeParms" => parms},
        zlib(b"q 144 0 0 144 0 0 cm /Im0 Do Q\n"),
    ));
    let res = dictionary! {"XObject" => dictionary! {"Im0" => img}};
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), LETTER_W.into(), LETTER_H.into()],
        "Resources" => res, "Contents" => content,
    });
    finish(doc, pages_id, vec![Object::Reference(page)])
}

/// A form that draws itself `fan` times, nested `levels` deep through distinct forms.
pub fn form_bomb_pdf(levels: u32, fan: u32) -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let img = tiny_image(&mut doc);
    let mut inner = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 10.into(), 10.into()],
            "Resources" => dictionary! {"XObject" => dictionary! {"Im0" => img}},
        },
        b"q 144 0 0 144 0 0 cm /Im0 Do Q\n".to_vec(),
    ));
    for _ in 0..levels {
        let body = "/F Do\n".repeat(fan as usize);
        inner = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Form",
                "BBox" => vec![0.into(), 0.into(), 10.into(), 10.into()],
                "Resources" => dictionary! {"XObject" => dictionary! {"F" => inner}},
            },
            body.into_bytes(),
        ));
    }
    let res = dictionary! {"XObject" => dictionary! {"F" => inner}};
    let page = add_page(&mut doc, pages_id, res, "/F Do\n".into());
    finish(doc, pages_id, vec![page])
}

/// Page 1 draws `/Im0` at 1 in (parses); page 2 has damaged content that shares `/Im0`.
pub fn shared_image_two_page_damaged_pdf() -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let img = tiny_image(&mut doc);
    let contents = [
        "q 72 0 0 72 0 0 cm /Im0 Do Q\n",
        "q 576 0 0 576 0 0 cm /Im0 Do Q\n) ] > >\n",
    ];
    let kids = contents
        .iter()
        .map(|c| {
            let res = dictionary! {"XObject" => dictionary! {"Im0" => img}};
            add_page(&mut doc, pages_id, res, (*c).to_string())
        })
        .collect();
    finish(doc, pages_id, kids)
}

/// Page 1 draws `/Im0` at 1 in; an annotation appearance stream (a Form) draws it at 6 in.
pub fn annotation_appearance_pdf() -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let img = tiny_image(&mut doc);
    let ap = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 500.into(), 500.into()],
            "Resources" => dictionary! {"XObject" => dictionary! {"Im0" => img}},
        },
        b"q 432 0 0 432 0 0 cm /Im0 Do Q\n".to_vec(),
    ));
    let annot = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Stamp",
        "Rect" => vec![0.into(), 0.into(), 500.into(), 500.into()],
        "AP" => dictionary! {"N" => ap},
    });
    let res = dictionary! {"XObject" => dictionary! {"Im0" => img}};
    let page = add_page(
        &mut doc,
        pages_id,
        res,
        "q 72 0 0 72 0 0 cm /Im0 Do Q\n".into(),
    );
    if let Object::Reference(id) = &page {
        doc.get_dictionary_mut(*id)
            .unwrap()
            .set("Annots", vec![Object::Reference(annot)]);
    }
    finish(doc, pages_id, vec![page])
}

/// A 1 in image on a page whose `/UserUnit` is `unit` (a real number object).
pub fn user_unit_pdf(unit: Object) -> Vec<u8> {
    modify(&image_page_pdf("q 72 0 0 72 0 0 cm /Im0 Do Q\n"), |doc| {
        let page = *doc.get_pages().values().next().unwrap();
        doc.get_dictionary_mut(page).unwrap().set("UserUnit", unit);
    })
}

/// [`form_image_pdf`] with a malformed form `/Matrix` (two numbers).
pub fn form_bad_matrix_pdf() -> Vec<u8> {
    modify(&form_image_pdf(), |doc| {
        for obj in doc.objects.values_mut() {
            if let Object::Stream(s) = obj {
                if s.dict.get(b"Matrix").is_ok() {
                    s.dict
                        .set("Matrix", vec![Object::Integer(1), Object::Integer(2)]);
                }
            }
        }
    })
}

/// One image page whose content is `unit` repeated `times` times, Flate compressed.
pub fn repeated_content_pdf(unit: &[u8], times: usize) -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let img = tiny_image(&mut doc);
    let mut raw = b"q 72 0 0 72 0 0 cm /Im0 Do Q\n".to_vec();
    for _ in 0..times {
        raw.extend_from_slice(unit);
    }
    let content = doc.add_object(Stream::new(
        dictionary! {"Filter" => "FlateDecode"},
        zlib(&raw),
    ));
    let res = dictionary! {"XObject" => dictionary! {"Im0" => img}};
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), LETTER_W.into(), LETTER_H.into()],
        "Resources" => res, "Contents" => content,
    });
    finish(doc, pages_id, vec![Object::Reference(page)])
}

fn form_stream(doc: &mut Document, res: lopdf::Dictionary, content: &[u8]) -> ObjectId {
    doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => res,
        },
        content.to_vec(),
    ))
}

const ONE_INCH: &str = "q 72 0 0 72 0 0 cm /Im0 Do Q\n";

/// Page draws `/Im0` at 1 in and a chain of `levels` nested forms; only the innermost
/// form draws `/Im0` (at 2 in), beyond the form depth cap when `levels` is large.
pub fn form_chain_pdf(levels: u32) -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let img = tiny_image(&mut doc);
    let mut inner = form_stream(
        &mut doc,
        dictionary! {"XObject" => dictionary! {"Im0" => img}},
        b"q 144 0 0 144 0 0 cm /Im0 Do Q\n",
    );
    for _ in 0..levels {
        inner = form_stream(
            &mut doc,
            dictionary! {"XObject" => dictionary! {"F" => inner}},
            b"/F Do\n",
        );
    }
    let res = dictionary! {"XObject" => dictionary! {"Im0" => img, "F" => inner}};
    let page = add_page(&mut doc, pages_id, res, format!("{ONE_INCH}/F Do\n"));
    finish(doc, pages_id, vec![page])
}

/// Page draws `/Im0` at 1 in; a tiling pattern in its resources draws it at 6 in.
pub fn pattern_pdf() -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let img = tiny_image(&mut doc);
    let pat = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "Pattern", "PatternType" => 1, "PaintType" => 1, "TilingType" => 1,
            "BBox" => vec![0.into(), 0.into(), 500.into(), 500.into()],
            "XStep" => 500, "YStep" => 500,
            "Resources" => dictionary! {"XObject" => dictionary! {"Im0" => img}},
        },
        b"q 432 0 0 432 0 0 cm /Im0 Do Q\n".to_vec(),
    ));
    let res = dictionary! {
        "XObject" => dictionary! {"Im0" => img},
        "Pattern" => dictionary! {"P1" => pat},
    };
    let page = add_page(
        &mut doc,
        pages_id,
        res,
        format!("{ONE_INCH}/Pattern cs /P1 scn 0 0 100 100 re f\n"),
    );
    finish(doc, pages_id, vec![page])
}

/// Page draws `/Im0` at 1 in and text in a Type 3 font whose glyph draws `/Im0` at 6 in.
/// `own_resources`: the font carries its own /Resources (direct dict) or inherits the page's.
pub fn type3_pdf(own_resources: bool) -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let img = tiny_image(&mut doc);
    let glyph = doc.add_object(Stream::new(
        dictionary! {},
        b"1000 0 d0 q 432 0 0 432 0 0 cm /Im0 Do Q\n".to_vec(),
    ));
    let mut font = dictionary! {
        "Type" => "Font", "Subtype" => "Type3",
        "FontBBox" => vec![0.into(), 0.into(), 1000.into(), 1000.into()],
        "FontMatrix" => vec![0.001f32.into(), 0.into(), 0.into(), 0.001f32.into(), 0.into(), 0.into()],
        "CharProcs" => dictionary! {"a" => glyph},
        "Encoding" => dictionary! {"Type" => "Encoding", "Differences" => vec![97.into(), Object::Name(b"a".to_vec())]},
        "FirstChar" => 97, "LastChar" => 97, "Widths" => vec![1000.into()],
    };
    if own_resources {
        font.set(
            "Resources",
            dictionary! {"XObject" => dictionary! {"Im0" => img}},
        );
    }
    let font_ref: Object = if own_resources {
        Object::Dictionary(font)
    } else {
        Object::Reference(doc.add_object(font))
    };
    let res = dictionary! {
        "XObject" => dictionary! {"Im0" => img},
        "Font" => dictionary! {"T3" => font_ref},
    };
    let page = add_page(
        &mut doc,
        pages_id,
        res,
        format!("{ONE_INCH}BT /T3 12 Tf 100 100 Td (a) Tj ET\n"),
    );
    finish(doc, pages_id, vec![page])
}

/// A form that draws `/Im0` at 1 in is both drawn by `Do` and used as an ExtGState soft
/// mask group (`/SMask << /G form >>`), where it renders under a different CTM.
pub fn smask_form_pdf() -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let img = tiny_image(&mut doc);
    let form = form_stream(
        &mut doc,
        dictionary! {"XObject" => dictionary! {"Im0" => img}},
        b"q 72 0 0 72 0 0 cm /Im0 Do Q\n",
    );
    let gs = doc.add_object(dictionary! {
        "Type" => "ExtGState",
        "SMask" => dictionary! {"Type" => "Mask", "S" => "Luminosity", "G" => form},
    });
    let res = dictionary! {
        "XObject" => dictionary! {"F" => form},
        "ExtGState" => dictionary! {"G1" => gs},
    };
    let page = add_page(
        &mut doc,
        pages_id,
        res,
        "/F Do q /G1 gs 0 0 50 50 re f Q\n".into(),
    );
    finish(doc, pages_id, vec![page])
}

/// `pages` pages, each with its own Flate content of `unit` repeated `times` times plus a
/// 1 in placement of the shared `/Im0`.
pub fn many_big_pages_pdf(pages: u32, unit: &[u8], times: usize) -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let img = tiny_image(&mut doc);
    let kids = (0..pages)
        .map(|_| {
            let mut raw = ONE_INCH.as_bytes().to_vec();
            for _ in 0..times {
                raw.extend_from_slice(unit);
            }
            let content = doc.add_object(Stream::new(
                dictionary! {"Filter" => "FlateDecode"},
                zlib(&raw),
            ));
            let res = dictionary! {"XObject" => dictionary! {"Im0" => img}};
            Object::Reference(doc.add_object(dictionary! {
                "Type" => "Page", "Parent" => pages_id,
                "MediaBox" => vec![0.into(), 0.into(), LETTER_W.into(), LETTER_H.into()],
                "Resources" => res, "Contents" => content,
            }))
        })
        .collect();
    finish(doc, pages_id, kids)
}

/// Like [`smask_form_pdf`] but `/SMask` is an indirect dictionary (`/SMask N 0 R`) whose
/// `/G` is itself reached through an indirect reference chain.
pub fn smask_indirect_pdf() -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let img = tiny_image(&mut doc);
    let form = form_stream(
        &mut doc,
        dictionary! {"XObject" => dictionary! {"Im0" => img}},
        b"q 72 0 0 72 0 0 cm /Im0 Do Q\n",
    );
    let g_alias = doc.add_object(Object::Reference(form));
    let mask = doc.add_object(dictionary! {"Type" => "Mask", "S" => "Luminosity", "G" => g_alias});
    let gs = doc.add_object(dictionary! {"Type" => "ExtGState", "SMask" => mask});
    let res = dictionary! {
        "XObject" => dictionary! {"F" => form},
        "ExtGState" => dictionary! {"G1" => gs},
    };
    let page = add_page(
        &mut doc,
        pages_id,
        res,
        "/F Do q /G1 gs 0 0 50 50 re f Q\n".into(),
    );
    finish(doc, pages_id, vec![page])
}

/// One image XObject for [`image_pdf`]. `data` is the stream content verbatim
/// (already encoded for `filter`; an empty `filter` means no `/Filter`). `extra`
/// entries override or add dictionary keys; an `Object::Stream` value, or any value under a
/// key starting with `@` (prefix dropped), is added to the document and referenced.
pub struct ImageSpec {
    pub filter: &'static str,
    pub color_space: Object,
    pub bpc: u8,
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
    pub extra: Vec<(&'static str, Object)>,
}

/// An RGB JPEG image spec (quality 90, smooth noise).
pub fn rgb_jpeg(w: u32, h: u32) -> ImageSpec {
    let mut s = 7u64;
    let rgb: Vec<u8> = (0..w * h * 3)
        .map(|i| ((i / 3 % w) * 255 / w.max(1)) as u8 / 2 + (rng(&mut s) % 16) as u8)
        .collect();
    let mut data = Vec::new();
    JpegEncoder::new_with_quality(&mut data, 90)
        .encode(&rgb, w, h, ExtendedColorType::Rgb8)
        .unwrap();
    ImageSpec {
        filter: "DCTDecode",
        color_space: "DeviceRGB".into(),
        bpc: 8,
        width: w,
        height: h,
        data,
        extra: vec![],
    }
}

/// A Flate image spec with `comps` (1 or 3) components of ramp data.
pub fn flate_image(comps: u32, w: u32, h: u32) -> ImageSpec {
    let raw: Vec<u8> = (0..w * h * comps).map(|i| (i % 251) as u8).collect();
    ImageSpec {
        filter: "FlateDecode",
        color_space: if comps == 1 {
            "DeviceGray"
        } else {
            "DeviceRGB"
        }
        .into(),
        bpc: 8,
        width: w,
        height: h,
        data: zlib(&raw),
        extra: vec![],
    }
}

/// zlib-compresses `data` (for building [`ImageSpec`]s by hand).
pub fn zlib_bytes(data: &[u8]) -> Vec<u8> {
    zlib(data)
}

/// One page drawing the spec's image at 1 x 1 in.
pub fn image_pdf(spec: ImageSpec) -> Vec<u8> {
    images_pdf(vec![spec])
}

/// One page drawing each spec's image (`/Im0`, `/Im1`, ...) at 1 x 1 in, side by side.
/// Each image gets a lower object id than the next spec's.
pub fn images_pdf(specs: Vec<ImageSpec>) -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let mut xobjects = lopdf::Dictionary::new();
    let mut content = String::new();
    for (i, spec) in specs.into_iter().enumerate() {
        let img = add_image(&mut doc, spec);
        xobjects.set(format!("Im{i}"), img);
        content.push_str(&format!("q 72 0 0 72 {} 0 cm /Im{i} Do Q\n", 80 * i));
    }
    let res = dictionary! {"XObject" => xobjects};
    let page = add_page(&mut doc, pages_id, res, content);
    finish(doc, pages_id, vec![page])
}

fn add_image(doc: &mut Document, spec: ImageSpec) -> ObjectId {
    // Streams nested in arrays (e.g. an ICC profile) become indirect references.
    let hoist = |doc: &mut Document, o: Object| match o {
        Object::Array(items) => Object::Array(
            items
                .into_iter()
                .map(|i| match i {
                    Object::Stream(s) => Object::Reference(doc.add_object(s)),
                    other => other,
                })
                .collect(),
        ),
        other => other,
    };
    let color_space = hoist(doc, spec.color_space);
    let mut dict = dictionary! {
        "Type" => "XObject", "Subtype" => "Image",
        "Width" => i64::from(spec.width), "Height" => i64::from(spec.height),
        "ColorSpace" => color_space, "BitsPerComponent" => i64::from(spec.bpc),
    };
    if !spec.filter.is_empty() {
        dict.set("Filter", Object::Name(spec.filter.as_bytes().to_vec()));
    }
    // The image id is taken before its extras, so it is the lowest of them.
    let img = doc.new_object_id();
    for (k, v) in spec.extra {
        // A leading `@` stores the value as its own object and references it.
        let (k, v) = match (k.strip_prefix('@'), v) {
            (Some(real), v) => (real, Object::Reference(doc.add_object(v))),
            (None, Object::Stream(s)) => (k, Object::Reference(doc.add_object(s))),
            (None, other) => (k, other),
        };
        dict.set(k, v);
    }
    doc.objects
        .insert(img, Object::Stream(Stream::new(dict, spec.data)));
    img
}

/// Per-pixel noise over a gradient (`gray`: one channel, else RGB), `px` x `px`.
fn noisy_pixels(px: u32, gray: bool, seed: u64) -> Vec<u8> {
    let mut s = seed | 1;
    let comps = if gray { 1 } else { 3 };
    let mut out = Vec::with_capacity((px * px * comps) as usize);
    for y in 0..px {
        for x in 0..px {
            for c in 0..comps {
                let base = (x * 160 / px.max(1) + y * 60 / px.max(1) + c * 20) as u8;
                out.push(base.wrapping_add((rng(&mut s) % 48) as u8));
            }
        }
    }
    out
}

fn jpeg_bytes(raw: &[u8], w: u32, h: u32, gray: bool, quality: u8) -> Vec<u8> {
    let ct = if gray {
        ExtendedColorType::L8
    } else {
        ExtendedColorType::Rgb8
    };
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, quality)
        .encode(raw, w, h, ct)
        .unwrap();
    out
}

/// A noisy RGB JPEG image spec of `px` x `px` at `quality` (heavy per-pixel noise).
pub fn noisy_jpeg(px: u32, quality: u8) -> ImageSpec {
    ImageSpec {
        filter: "DCTDecode",
        color_space: "DeviceRGB".into(),
        bpc: 8,
        width: px,
        height: px,
        data: jpeg_bytes(&noisy_pixels(px, false, 31), px, px, false, quality),
        extra: vec![],
    }
}

/// A gray Flate image stream of `px` x `px` noisy pixels (for use as an `/SMask`).
pub fn gray_flate_stream(px: u32) -> Stream {
    let dict = dictionary! {
        "Type" => "XObject", "Subtype" => "Image",
        "Width" => i64::from(px), "Height" => i64::from(px),
        "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8,
        "Filter" => "FlateDecode",
    };
    Stream::new(dict, zlib(&noisy_pixels(px, true, 53)))
}

/// Like [`scan_pdf`] but each page image is an 8-bit gray JPEG at `quality`.
pub fn scan_jpeg_pdf(pages: u32, dpi: u32, quality: u8) -> Vec<u8> {
    let (mut doc, pages_id, font_id) = new_doc();
    let (w, h) = (dpi * 17 / 2, dpi * 11);
    let kids = (1..=pages)
        .map(|p| {
            let mut seed = 177 + u64::from(p);
            let mut px = Vec::with_capacity((w * h) as usize);
            for y in 0..h {
                for x in 0..w {
                    let ink = (y / (dpi / 6).max(1)).is_multiple_of(3) && !(x / 7).is_multiple_of(5);
                    let base: u8 = if ink { 40 } else { 220 };
                    px.push(base.saturating_add((rng(&mut seed) % 24) as u8));
                }
            }
            let dict = dictionary! {
                "Type" => "XObject", "Subtype" => "Image",
                "Width" => i64::from(w), "Height" => i64::from(h),
                "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8,
                "Filter" => "DCTDecode",
            };
            let img = doc.add_object(Stream::new(dict, jpeg_bytes(&px, w, h, true, quality)));
            let res = dictionary! {
                "XObject" => dictionary! {"Im0" => img},
                "Font" => dictionary! {"F1" => font_id},
            };
            let content = format!(
                "q {LETTER_W} 0 0 {LETTER_H} 0 0 cm /Im0 Do Q\nBT /F1 10 Tf 72 40 Td (Scan page {p}) Tj ET\n"
            );
            add_page(&mut doc, pages_id, res, content)
        })
        .collect();
    finish(doc, pages_id, kids)
}

/// One photo XObject of `px` pixels drawn at 2 x 2 in on page 1 and 4 x 4 in on page 2.
pub fn shared_photo_pdf(px: u32) -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let img = photo_image(&mut doc, px, 2024);
    let kids = [144, 288]
        .iter()
        .map(|pt| {
            let res = dictionary! {"XObject" => dictionary! {"Im0" => img}};
            add_page(
                &mut doc,
                pages_id,
                res,
                format!("q {pt} 0 0 {pt} 0 0 cm /Im0 Do Q\n"),
            )
        })
        .collect();
    finish(doc, pages_id, kids)
}

/// One page drawing a CMYK Flate image and a JBIG2 image, with one inline image, plus an
/// eligible RGB JPEG that is in the page resources but never drawn.
pub fn skip_reasons_pdf() -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let cmyk = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => 8, "Height" => 8,
            "ColorSpace" => "DeviceCMYK", "BitsPerComponent" => 8, "Filter" => "FlateDecode",
        },
        zlib(&[7u8; 8 * 8 * 4]),
    ));
    let jbig2 = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => 8, "Height" => 8,
            "ColorSpace" => "DeviceGray", "BitsPerComponent" => 1, "Filter" => "JBIG2Decode",
        },
        vec![0u8; 16],
    ));
    let unplaced = photo_image(&mut doc, 64, 9);
    let res = dictionary! {"XObject" => dictionary! {"C" => cmyk, "J" => jbig2, "U" => unplaced}};
    let mut c = b"q 72 0 0 72 0 0 cm /C Do Q q 72 0 0 72 100 0 cm /J Do Q\n".to_vec();
    c.extend_from_slice(b"q 100 0 0 100 0 200 cm BI /W 2 /H 2 /BPC 8 /CS /G ID ");
    c.extend_from_slice(&[0x10, 0x80, 0xF0, 0x30]);
    c.extend_from_slice(b"\nEI Q\n");
    let contents = doc.add_object(Stream::new(dictionary! {}, c));
    let page = Object::Reference(doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), LETTER_W.into(), LETTER_H.into()],
        "Resources" => res,
        "Contents" => contents,
    }));
    finish(doc, pages_id, vec![page])
}

/// One page with one gray Flate soft mask (`px` square) shared by one RGB JPEG parent
/// per entry of `parent_inches`, each parent drawn at that many inches square. With
/// `mask_inches`, the mask is also drawn on its own at that size.
pub fn smask_pages_pdf(px: u32, parent_inches: &[f32], mask_inches: Option<f32>) -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let mask = doc.add_object(gray_flate_stream(px));
    let mut xobjects = lopdf::Dictionary::new();
    let mut content = String::new();
    for (i, inches) in parent_inches.iter().enumerate() {
        let spec = rgb_jpeg(px, px);
        let parent = doc.add_object(Stream::new(
            dictionary! {
                "Type" => "XObject", "Subtype" => "Image",
                "Width" => i64::from(px), "Height" => i64::from(px),
                "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8,
                "Filter" => "DCTDecode", "SMask" => mask,
            },
            spec.data,
        ));
        let name = format!("P{i}");
        let pt = inches * 72.0;
        content.push_str(&format!("q {pt} 0 0 {pt} 0 0 cm /{name} Do Q\n"));
        xobjects.set(name, parent);
    }
    if let Some(inches) = mask_inches {
        let pt = inches * 72.0;
        content.push_str(&format!("q {pt} 0 0 {pt} 0 0 cm /M Do Q\n"));
        xobjects.set("M", mask);
    }
    let res = dictionary! {"XObject" => xobjects};
    let page = add_page(&mut doc, pages_id, res, content);
    finish(doc, pages_id, vec![page])
}

// ---------------------------------------------------------------------------
// Hostile inputs for the robustness suite (Task 7).

/// An Adobe CMYK JPEG spec (`/DeviceCMYK`, `/Decode [1 0 1 0 1 0 1 0]` as Adobe
/// writers emit). Only the marker structure is real (SOI, APP14 "Adobe" with transform
/// 0, a 4-component SOF0, EOI): the colour space is judged before anything is decoded.
pub fn cmyk_jpeg(w: u32, h: u32) -> ImageSpec {
    let mut data = vec![0xFF, 0xD8];
    // APP14: "Adobe", version 100, flags0, flags1, transform 0 (CMYK, no YCCK).
    data.extend_from_slice(&[0xFF, 0xEE, 0x00, 0x0E]);
    data.extend_from_slice(b"Adobe");
    data.extend_from_slice(&[0x00, 0x64, 0x00, 0x00, 0x00, 0x00, 0x00]);
    // SOF0: precision 8, height, width, 4 components (id, sampling 1x1, table 0).
    data.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x14, 0x08]);
    data.extend_from_slice(&(h as u16).to_be_bytes());
    data.extend_from_slice(&(w as u16).to_be_bytes());
    data.push(4);
    for id in 1..=4u8 {
        data.extend_from_slice(&[id, 0x11, 0x00]);
    }
    data.extend_from_slice(&[0xFF, 0xD9]);
    let decode: Vec<Object> = [1, 0, 1, 0, 1, 0, 1, 0].iter().map(|&v| v.into()).collect();
    ImageSpec {
        filter: "DCTDecode",
        color_space: "DeviceCMYK".into(),
        bpc: 8,
        width: w,
        height: h,
        data,
        extra: vec![("Decode", Object::Array(decode))],
    }
}

/// A gray Flate image of `w` x `h` whose stream inflates to `zeros` zero bytes.
pub fn flate_bomb(w: u32, h: u32, zeros: usize) -> ImageSpec {
    let mut e = ZlibEncoder::new(Vec::new(), Compression::best());
    let block = vec![0u8; 1 << 20];
    let mut left = zeros;
    while left > 0 {
        let n = left.min(block.len());
        e.write_all(&block[..n]).unwrap();
        left -= n;
    }
    ImageSpec {
        filter: "FlateDecode",
        color_space: "DeviceGray".into(),
        bpc: 8,
        width: w,
        height: h,
        data: e.finish().unwrap(),
        extra: vec![],
    }
}

/// One page drawing `n` distinct 2 x 2 gray inline images (and nothing else).
pub fn inline_images_pdf(n: u32) -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let mut c = Vec::new();
    for i in 0..n {
        let (x, y) = (i % 25 * 24, i / 25 * 24);
        c.extend_from_slice(
            format!("q 20 0 0 20 {x} {y} cm BI /W 2 /H 2 /BPC 8 /CS /G ID ").as_bytes(),
        );
        // Sample bytes stay below 0x45 ('E') so no `EI` can appear inside the data.
        let v = (i % 0x40) as u8;
        c.extend_from_slice(&[v, v + 1, v + 2, v + 3]);
        c.extend_from_slice(b"\nEI Q\n");
    }
    let contents = doc.add_object(Stream::new(dictionary! {}, c));
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), LETTER_W.into(), LETTER_H.into()],
        "Resources" => dictionary! {}, "Contents" => contents,
    });
    finish(doc, pages_id, vec![Object::Reference(page)])
}

/// One image XObject (the spec) drawn at 2 x 2 in on each of `pages` pages.
pub fn shared_image_pages_pdf(pages: u32, spec: ImageSpec) -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let img = add_image(&mut doc, spec);
    let kids = (0..pages)
        .map(|_| {
            let res = dictionary! {"XObject" => dictionary! {"Im0" => img}};
            add_page(
                &mut doc,
                pages_id,
                res,
                "q 144 0 0 144 0 0 cm /Im0 Do Q\n".into(),
            )
        })
        .collect();
    finish(doc, pages_id, kids)
}

/// Three pages with malformed entries: page 1's `/XObject` maps `/Im0` to a dictionary
/// (not a stream) and `/Im1` to a missing object; page 2's `/Resources` is an integer;
/// page 3's `/Contents` points to a missing object.
pub fn wrong_type_entries_pdf() -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let not_stream = doc.add_object(dictionary! {"Type" => "XObject", "Subtype" => "Image"});
    let missing: ObjectId = (9_000, 0);
    let draw = "q 72 0 0 72 0 0 cm /Im0 Do Q q 72 0 0 72 0 0 cm /Im1 Do Q\n";
    let p1 = add_page(
        &mut doc,
        pages_id,
        dictionary! {"XObject" => dictionary! {"Im0" => not_stream, "Im1" => missing}},
        draw.into(),
    );
    let c2 = doc.add_object(Stream::new(dictionary! {}, draw.as_bytes().to_vec()));
    let p2 = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), LETTER_W.into(), LETTER_H.into()],
        "Resources" => 42, "Contents" => c2,
    });
    let p3 = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), LETTER_W.into(), LETTER_H.into()],
        "Resources" => dictionary! {}, "Contents" => Object::Reference((9_001, 0)),
    });
    finish(
        doc,
        pages_id,
        vec![p1, Object::Reference(p2), Object::Reference(p3)],
    )
}

/// [`text_pdf`] (1 page) with an `/Encrypt` dictionary naming an unknown handler.
pub fn bogus_encrypt_pdf() -> Vec<u8> {
    modify(&text_pdf(1), |doc| {
        let enc = doc.add_object(dictionary! {
            "Filter" => "Bogus", "V" => 9, "R" => 9, "Length" => 128,
            "O" => Object::string_literal(vec![1u8; 32]),
            "U" => Object::string_literal(vec![2u8; 32]),
            "P" => -4,
        });
        doc.trailer.set("Encrypt", enc);
    })
}

/// One Letter page with no `/Contents` and empty resources.
pub fn empty_page_pdf() -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let page = doc.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), LETTER_W.into(), LETTER_H.into()],
        "Resources" => dictionary! {},
    });
    finish(doc, pages_id, vec![Object::Reference(page)])
}

/// Page 1 draws form `/Fc`, which draws `cyclic` at 2 x 2 in and then itself. Page 2
/// draws a chain of `levels` nested forms whose innermost form alone draws `deep`.
pub fn cyclic_and_deep_forms_pdf(cyclic: ImageSpec, deep: ImageSpec, levels: u32) -> Vec<u8> {
    let (mut doc, pages_id, _font) = new_doc();
    let img_c = add_image(&mut doc, cyclic);
    let img_d = add_image(&mut doc, deep);
    let fc = doc.new_object_id();
    let form = Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! {"XObject" => dictionary! {"Im0" => img_c, "Fc" => fc}},
        },
        b"q 144 0 0 144 0 0 cm /Im0 Do Q /Fc Do\n".to_vec(),
    );
    doc.objects.insert(fc, Object::Stream(form));
    let p1 = add_page(
        &mut doc,
        pages_id,
        dictionary! {"XObject" => dictionary! {"Fc" => fc}},
        "/Fc Do\n".into(),
    );
    let mut inner = form_stream(
        &mut doc,
        dictionary! {"XObject" => dictionary! {"Im0" => img_d}},
        b"q 144 0 0 144 0 0 cm /Im0 Do Q\n",
    );
    for _ in 0..levels {
        inner = form_stream(
            &mut doc,
            dictionary! {"XObject" => dictionary! {"F" => inner}},
            b"/F Do\n",
        );
    }
    let p2 = add_page(
        &mut doc,
        pages_id,
        dictionary! {"XObject" => dictionary! {"F" => inner}},
        "/F Do\n".into(),
    );
    finish(doc, pages_id, vec![p1, p2])
}
