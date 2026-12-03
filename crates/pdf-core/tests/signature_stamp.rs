//! Placing a signature image on a page (Task 4): one undoable edit that changes nothing outside
//! the requested rectangle, in the displayed page's coordinates.

mod common;

use std::io::Cursor;
use std::path::{Path, PathBuf};

use common::worker;
use lopdf::{dictionary, Document, Object, Stream};
use pdf_core::{CoreError, DocId, DocWorker, RectPt, TileRequest};

const SCALE: f32 = 2.0;

fn rect(x: f32, y: f32, w: f32, h: f32) -> RectPt {
    RectPt { x, y, w, h }
}

// ---- fixtures ----

struct PageSpec {
    media: [i64; 4],
    crop: Option<[i64; 4]>,
    rotate: i64,
    user_unit: Option<f64>,
}

impl PageSpec {
    fn plain() -> Self {
        Self {
            media: [0, 0, 612, 792],
            crop: None,
            rotate: 0,
            user_unit: None,
        }
    }
}

/// Pages that draw a grey background, a few coloured bars and text, sharing one `/Resources`
/// dictionary (by reference) whose `/XObject` already holds a `/Sig1` form.
fn fixture(dir: &Path, name: &str, pages: &[PageSpec]) -> PathBuf {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let font = doc.add_object(dictionary! {
        "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
    });
    let form = doc.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 10.into(), 10.into()],
        },
        b"0 0 1 rg 0 0 10 10 re f".to_vec(),
    ));
    let resources = doc.add_object(dictionary! {
        "Font" => dictionary! { "F1" => font },
        "XObject" => dictionary! { "Sig1" => form },
    });
    let mut kids = Vec::new();
    for (index, spec) in pages.iter().enumerate() {
        let [x0, y0, x1, y1] = spec.media;
        let content = format!(
            "0.9 0.9 0.9 rg {x0} {y0} {w} {h} re f\n\
             0.8 0.1 0.1 rg {a} {b} 200 30 re f\n\
             0.1 0.6 0.1 rg {c} {d} 30 200 re f\n\
             q {fx} 0 0 {fx} {e} {f} cm /Sig1 Do Q\n\
             BT /F1 14 Tf {g} {h2} Td (Page {n} text) Tj ET\n",
            w = x1 - x0,
            h = y1 - y0,
            a = x0 + 150,
            b = y0 + 400,
            c = x0 + 400,
            d = y0 + 150,
            fx = 3,
            e = x0 + 250,
            f = y0 + 250,
            g = x0 + 160,
            h2 = y0 + 600,
            n = index + 1,
        );
        let contents = doc.add_object(Stream::new(dictionary! {}, content.into_bytes()));
        let mut page = dictionary! {
            "Type" => "Page",
            "Parent" => pages_id,
            "MediaBox" => spec.media.iter().map(|&v| v.into()).collect::<Vec<Object>>(),
            "Resources" => resources,
            "Contents" => contents,
            "Rotate" => spec.rotate,
        };
        if let Some(crop) = spec.crop {
            page.set(
                "CropBox",
                crop.iter().map(|&v| v.into()).collect::<Vec<Object>>(),
            );
        }
        if let Some(unit) = spec.user_unit {
            page.set("UserUnit", Object::Real(unit as f32));
        }
        kids.push(Object::Reference(doc.add_object(page)));
    }
    let count = kids.len() as i64;
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => count }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let path = dir.join(name);
    doc.save(&path).unwrap();
    path
}

fn open(w: &DocWorker, dir: &Path, pages: &[PageSpec]) -> DocId {
    w.open(fixture(dir, "stamp.pdf", pages), None).unwrap().id
}

/// An opaque image in four colour quadrants (red, blue / green, black), with the bottom-right
/// quadrant transparent when `hole` is set.
fn quadrants(width: u32, height: u32, hole: bool) -> Vec<u8> {
    let image = image::RgbaImage::from_fn(width, height, |x, y| {
        let (right, bottom) = (x >= width / 2, y >= height / 2);
        match (right, bottom) {
            (false, false) => image::Rgba([255, 0, 0, 255]),
            (true, false) => image::Rgba([0, 0, 255, 255]),
            (false, true) => image::Rgba([0, 255, 0, 255]),
            (true, true) if hole => image::Rgba([0, 0, 0, 0]),
            (true, true) => image::Rgba([0, 0, 0, 255]),
        }
    });
    let mut out = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

// ---- rendering ----

fn render(w: &DocWorker, doc: DocId, page: u32) -> image::RgbaImage {
    let info = w.info(doc).unwrap();
    let size = &info.pages[page as usize];
    let png = w
        .render_tile(TileRequest {
            doc,
            page,
            scale: SCALE,
            x: 0,
            y: 0,
            w: (size.width_pt * SCALE).ceil() as u32,
            h: (size.height_pt * SCALE).ceil() as u32,
        })
        .unwrap();
    image::load_from_memory(&png).unwrap().to_rgba8()
}

fn diff(a: &image::Rgba<u8>, b: &image::Rgba<u8>) -> u8 {
    a.0.iter()
        .zip(b.0)
        .map(|(x, y)| x.abs_diff(y))
        .max()
        .unwrap()
}

/// Every pixel outside `region` (plus a 1 pt margin for anti-aliasing) is unchanged.
fn assert_changes_only_inside(before: &image::RgbaImage, after: &image::RgbaImage, region: RectPt) {
    assert_eq!(before.dimensions(), after.dimensions());
    let (left, top) = ((region.x - 1.0) * SCALE, (region.y - 1.0) * SCALE);
    let (right, bottom) = (
        (region.x + region.w + 1.0) * SCALE,
        (region.y + region.h + 1.0) * SCALE,
    );
    let mut changed_inside = 0;
    for (x, y, pixel) in before.enumerate_pixels() {
        let d = diff(pixel, after.get_pixel(x, y));
        let (fx, fy) = (x as f32, y as f32);
        let inside =
            fx >= left.floor() && fx < right.ceil() && fy >= top.floor() && fy < bottom.ceil();
        if inside {
            changed_inside += usize::from(d > 2);
        } else {
            assert!(d <= 2, "pixel ({x}, {y}) changed by {d} outside {region:?}");
        }
    }
    assert!(changed_inside > 0, "the stamp changed nothing");
}

/// The pixel at displayed point (x, y).
fn at(image: &image::RgbaImage, x: f32, y: f32) -> [u8; 3] {
    let p = image.get_pixel((x * SCALE) as u32, (y * SCALE) as u32).0;
    [p[0], p[1], p[2]]
}

fn close_to(actual: [u8; 3], expected: [u8; 3]) -> bool {
    actual
        .iter()
        .zip(expected)
        .all(|(a, e)| a.abs_diff(e) <= 24)
}

/// The image is upright in the displayed page and fills `r`: each quadrant's colour is where
/// the displayed rectangle puts it.
fn assert_stamp_at(before: &image::RgbaImage, after: &image::RgbaImage, r: RectPt) {
    assert_changes_only_inside(before, after, r);
    let q = |fx: f32, fy: f32| at(after, r.x + r.w * fx, r.y + r.h * fy);
    assert!(
        close_to(q(0.25, 0.25), [255, 0, 0]),
        "top-left {:?}",
        q(0.25, 0.25)
    );
    assert!(
        close_to(q(0.75, 0.25), [0, 0, 255]),
        "top-right {:?}",
        q(0.75, 0.25)
    );
    assert!(
        close_to(q(0.25, 0.75), [0, 255, 0]),
        "bottom-left {:?}",
        q(0.25, 0.75)
    );
    // Just inside each corner the stamp is drawn: it fills the whole rectangle.
    assert!(close_to(at(after, r.x + 1.5, r.y + 1.5), [255, 0, 0]));
    assert!(close_to(at(after, r.x + r.w - 1.5, r.y + 1.5), [0, 0, 255]));
    assert!(close_to(at(after, r.x + 1.5, r.y + r.h - 1.5), [0, 255, 0]));
}

fn unchanged(w: &DocWorker, id: DocId) {
    let info = w.info(id).unwrap();
    assert_eq!(info.revision, 0);
    assert!(!info.dirty && !info.can_undo && !info.can_redo);
}

fn xobject_names(doc: &Document, page: lopdf::ObjectId) -> Vec<String> {
    let resources = doc.get_dictionary(page).unwrap().get(b"Resources").unwrap();
    let resources = doc.dereference(resources).unwrap().1.as_dict().unwrap();
    let xobjects = resources.get(b"XObject").unwrap();
    let xobjects = doc.dereference(xobjects).unwrap().1.as_dict().unwrap();
    let mut names: Vec<String> = xobjects
        .iter()
        .map(|(k, _)| String::from_utf8_lossy(k).into_owned())
        .collect();
    names.sort();
    names
}

// ---- tests ----

#[test]
fn a_stamp_changes_only_its_rect_and_no_other_page() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let doc = open(&w, dir.path(), &[PageSpec::plain(), PageSpec::plain()]);
    let before = render(&w, doc, 0);
    let before_two = render(&w, doc, 1);
    let r = rect(120.0, 380.0, 160.0, 80.0);

    let outcome = w
        .place_signature(doc, 0, 0, r, quadrants(80, 40, true))
        .unwrap();
    assert_eq!(outcome.info.revision, 1);
    assert!(outcome.info.dirty && outcome.info.can_undo && !outcome.info.can_redo);
    assert!(outcome.notices.is_empty());

    let after = render(&w, doc, 0);
    assert_stamp_at(&before, &after, r);
    // The transparent quadrant shows the page beneath it.
    let hole = (r.x + r.w * 0.75, r.y + r.h * 0.75);
    assert_eq!(at(&after, hole.0, hole.1), at(&before, hole.0, hole.1));
    assert_eq!(render(&w, doc, 1), before_two);

    // Saved: page 2's content and resources are as they were; page 1 got a new, unique name.
    let saved = dir.path().join("saved.pdf");
    w.save_as(doc, saved.clone()).unwrap();
    let original = Document::load(dir.path().join("stamp.pdf")).unwrap();
    let written = Document::load(&saved).unwrap();
    let (op, wp) = (original.get_pages(), written.get_pages());
    assert_eq!(
        original.get_page_content(op[&2]),
        written.get_page_content(wp[&2])
    );
    assert_eq!(xobject_names(&written, wp[&2]), ["Sig1"]);
    assert_eq!(xobject_names(&written, wp[&1]), ["Sig1", "Sig2"]);
    let page_one = String::from_utf8(written.get_page_content(wp[&1])).unwrap();
    assert!(page_one.contains("/Sig2 Do"), "{page_one}");
    // The image is FlateDecode RGB with its alpha as an /SMask.
    let resources = written.get_page_resources(wp[&1]).unwrap().0.unwrap();
    let xobjects = written
        .dereference(resources.get(b"XObject").unwrap())
        .unwrap()
        .1
        .as_dict()
        .unwrap();
    let image_id = xobjects.get(b"Sig2").unwrap().as_reference().unwrap();
    let image = written.get_object(image_id).unwrap().as_stream().unwrap();
    assert_eq!(
        image.dict.get(b"Subtype").unwrap().as_name().unwrap(),
        b"Image"
    );
    assert_eq!(
        image.dict.get(b"ColorSpace").unwrap().as_name().unwrap(),
        b"DeviceRGB"
    );
    assert_eq!(image.dict.get(b"Width").unwrap().as_i64().unwrap(), 80);
    assert!(image.dict.get(b"SMask").unwrap().as_reference().is_ok());
    w.close(doc).unwrap();
}

#[test]
fn an_opaque_image_has_no_soft_mask() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let doc = open(&w, dir.path(), &[PageSpec::plain()]);
    w.place_signature(
        doc,
        0,
        0,
        rect(100.0, 100.0, 100.0, 50.0),
        quadrants(20, 10, false),
    )
    .unwrap();
    let saved = dir.path().join("saved.pdf");
    w.save_as(doc, saved.clone()).unwrap();
    let written = Document::load(&saved).unwrap();
    let images: Vec<_> = written
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .filter(|s| s.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Image"))
        .collect();
    assert_eq!(images.len(), 1);
    assert!(images[0].dict.get(b"SMask").is_err());
    w.close(doc).unwrap();
}

#[test]
fn undo_restores_the_page_and_redo_reapplies_the_stamp() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let doc = open(&w, dir.path(), &[PageSpec::plain()]);
    let before = render(&w, doc, 0);
    let r = rect(300.0, 500.0, 120.0, 60.0);
    w.place_signature(doc, 0, 0, r, quadrants(60, 30, true))
        .unwrap();
    let placed = render(&w, doc, 0);

    let undone = w.undo(doc).unwrap();
    assert_eq!(undone.revision, 2);
    assert!(!undone.dirty && !undone.can_undo && undone.can_redo);
    assert_eq!(render(&w, doc, 0), before);

    let redone = w.redo(doc).unwrap();
    assert_eq!(redone.revision, 3);
    assert!(redone.dirty && redone.can_undo && !redone.can_redo);
    assert_eq!(render(&w, doc, 0), placed);
    w.close(doc).unwrap();
}

#[test]
fn a_stale_revision_is_refused_and_changes_nothing() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let doc = open(&w, dir.path(), &[PageSpec::plain()]);
    let before = render(&w, doc, 0);
    assert!(matches!(
        w.place_signature(
            doc,
            0,
            3,
            rect(100.0, 100.0, 50.0, 20.0),
            quadrants(8, 4, false)
        ),
        Err(CoreError::Stale)
    ));
    unchanged(&w, doc);
    assert_eq!(render(&w, doc, 0), before);
    w.close(doc).unwrap();
}

#[test]
fn a_rotated_page_places_the_stamp_where_the_displayed_rect_says() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    for rotate in [90, 180, 270] {
        let doc = open(
            &w,
            dir.path(),
            &[PageSpec {
                rotate,
                ..PageSpec::plain()
            }],
        );
        let before = render(&w, doc, 0);
        let r = rect(80.0, 140.0, 180.0, 70.0);
        w.place_signature(doc, 0, 0, r, quadrants(90, 35, false))
            .unwrap_or_else(|e| panic!("rotate {rotate}: {e:?}"));
        assert_stamp_at(&before, &render(&w, doc, 0), r);
        w.close(doc).unwrap();
    }
}

#[test]
fn a_cropbox_offset_page_places_the_stamp_where_the_displayed_rect_says() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    for rotate in [0, 90] {
        let doc = open(
            &w,
            dir.path(),
            &[PageSpec {
                media: [0, 0, 612, 792],
                crop: Some([100, 60, 520, 700]),
                rotate,
                user_unit: None,
            }],
        );
        let info = w.info(doc).unwrap();
        let expected = if rotate == 0 {
            (420.0, 640.0)
        } else {
            (640.0, 420.0)
        };
        assert_eq!((info.pages[0].width_pt, info.pages[0].height_pt), expected);
        let before = render(&w, doc, 0);
        let r = rect(30.0, 40.0, 150.0, 60.0);
        w.place_signature(doc, 0, 0, r, quadrants(50, 20, false))
            .unwrap();
        assert_stamp_at(&before, &render(&w, doc, 0), r);
        w.close(doc).unwrap();
    }
}

#[test]
fn a_page_with_a_user_unit_places_the_stamp_where_the_displayed_rect_says() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let doc = open(
        &w,
        dir.path(),
        &[PageSpec {
            media: [0, 0, 400, 500],
            crop: Some([20, 30, 380, 480]),
            rotate: 0,
            user_unit: Some(2.0),
        }],
    );
    let before = render(&w, doc, 0);
    let r = rect(40.0, 60.0, 120.0, 50.0);
    w.place_signature(doc, 0, 0, r, quadrants(60, 25, false))
        .unwrap();
    assert_stamp_at(&before, &render(&w, doc, 0), r);
    w.close(doc).unwrap();
}

/// A one-pixel PNG whose header claims `width` x `height`.
fn png_claiming(width: u32, height: u32) -> Vec<u8> {
    let mut png = quadrants(1, 1, false);
    // Signature (8) + IHDR length (4) + "IHDR" (4), then width and height, then the CRC.
    png[16..20].copy_from_slice(&width.to_be_bytes());
    png[20..24].copy_from_slice(&height.to_be_bytes());
    let crc = crc32(&png[12..29]);
    png[29..33].copy_from_slice(&crc.to_be_bytes());
    png
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

#[test]
fn empty_corrupt_oversized_or_non_png_images_are_refused_unchanged() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let doc = open(&w, dir.path(), &[PageSpec::plain()]);
    let good = quadrants(8, 4, false);
    let mut jpeg = Vec::new();
    image::RgbImage::new(8, 8)
        .write_to(&mut Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
        .unwrap();
    for (label, png) in [
        ("empty", Vec::new()),
        ("garbage", b"not an image at all".to_vec()),
        ("truncated", good[..good.len() / 2].to_vec()),
        ("jpeg", jpeg),
        ("over 40 megapixels", png_claiming(10_000, 5_000)),
        ("over 25 MB", vec![0; 25 * 1024 * 1024 + 1]),
    ] {
        let result = w.place_signature(doc, 0, 0, rect(100.0, 100.0, 50.0, 20.0), png);
        assert!(
            matches!(result, Err(CoreError::InvalidRequest(_))),
            "{label}: {result:?}"
        );
        unchanged(&w, doc);
    }
    w.close(doc).unwrap();
}

#[test]
fn a_rect_outside_the_page_or_a_bad_page_is_refused_unchanged() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let doc = open(&w, dir.path(), &[PageSpec::plain()]);
    for r in [
        rect(f32::NAN, 72.0, 100.0, 40.0),
        rect(550.0, 72.0, 100.0, 40.0),
        rect(72.0, 780.0, 100.0, 40.0),
        rect(-10.0, 72.0, 100.0, 40.0),
        rect(72.0, 72.0, 0.5, 40.0),
        rect(72.0, 72.0, 100.0, 0.0),
    ] {
        let result = w.place_signature(doc, 0, 0, r, quadrants(8, 4, false));
        assert!(
            matches!(result, Err(CoreError::InvalidRequest(_))),
            "{r:?}: {result:?}"
        );
        unchanged(&w, doc);
    }
    assert!(matches!(
        w.place_signature(
            doc,
            4,
            0,
            rect(72.0, 72.0, 100.0, 40.0),
            quadrants(8, 4, false)
        ),
        Err(CoreError::PageOutOfRange { page: 4, count: 1 })
    ));
    unchanged(&w, doc);
    w.close(doc).unwrap();
}

#[test]
fn a_large_image_is_downscaled() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let doc = open(&w, dir.path(), &[PageSpec::plain()]);
    let r = rect(100.0, 100.0, 300.0, 75.0);
    let before = render(&w, doc, 0);
    w.place_signature(doc, 0, 0, r, quadrants(4000, 1000, false))
        .unwrap();
    assert_stamp_at(&before, &render(&w, doc, 0), r);
    let saved = dir.path().join("saved.pdf");
    w.save_as(doc, saved.clone()).unwrap();
    let written = Document::load(&saved).unwrap();
    let image = written
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .find(|s| s.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Image"))
        .unwrap();
    assert_eq!(image.dict.get(b"Width").unwrap().as_i64().unwrap(), 1200);
    assert_eq!(image.dict.get(b"Height").unwrap().as_i64().unwrap(), 300);
    w.close(doc).unwrap();
}

#[test]
fn a_stamp_on_a_new_document_survives_save_and_reopen() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let doc = w.new_document(595.28, 841.89, 2).unwrap();
    let before = render(&w, doc.id, 0);
    let r = rect(72.0, 600.0, 200.0, 80.0);
    w.place_signature(doc.id, 0, doc.revision, r, quadrants(100, 40, true))
        .unwrap();
    let path = dir.path().join("new.pdf");
    w.save_as(doc.id, path.clone()).unwrap();
    w.close(doc.id).unwrap();
    let reopened = w.open(path, None).unwrap();
    assert_stamp_at(&before, &render(&w, reopened.id, 0), r);
    w.close(reopened.id).unwrap();
}

#[test]
fn moving_and_removing_a_session_stamp_are_individually_undoable() {
    let w = common::worker();
    let doc = w.new_document(300.0, 400.0, 1).unwrap();
    let initial = pdf_core::RectPt {
        x: 30.0,
        y: 40.0,
        w: 100.0,
        h: 30.0,
    };
    let moved = pdf_core::RectPt {
        x: 40.0,
        y: 150.0,
        ..initial
    };
    let mut png = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(4, 2, image::Rgba([10, 20, 30, 255]))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let placed = w
        .place_signature(doc.id, 0, doc.revision, initial, png.into_inner())
        .unwrap()
        .info;
    let render = || {
        w.render_tile(pdf_core::TileRequest {
            doc: doc.id,
            page: 0,
            scale: 1.0,
            x: 0,
            y: 0,
            w: 300,
            h: 400,
        })
        .unwrap()
    };
    let before_move = render();
    let next = w
        .revise_signature(doc.id, 0, placed.revision, placed.revision, Some(moved))
        .unwrap();
    let after_move = render();
    assert_ne!(after_move, before_move);
    w.revise_signature(doc.id, 0, next.revision, placed.revision, None)
        .unwrap();
    assert_ne!(render(), after_move);
    let restored = w.undo(doc.id).unwrap();
    assert_eq!(render(), after_move);
    let stamps = w.signature_stamps(doc.id, 0, restored.revision).unwrap();
    assert_eq!(stamps.len(), 1);
    assert_eq!(stamps[0].id, placed.revision);
    assert_eq!(stamps[0].rect, moved);
    w.undo(doc.id).unwrap();
    assert_eq!(render(), before_move);
    assert!(!w.undo(doc.id).unwrap().can_undo);
}

#[test]
fn a_stamp_remains_adjustable_when_its_page_rotates() {
    let w = worker();
    let doc = w.new_document(300.0, 400.0, 1).unwrap();
    let placed = w
        .place_signature(
            doc.id,
            0,
            doc.revision,
            rect(30.0, 40.0, 100.0, 50.0),
            quadrants(100, 50, false),
        )
        .unwrap()
        .info;
    let rotated = w.rotate_pages(doc.id, vec![0], 1).unwrap();
    let after_rotation = w.signature_stamps(doc.id, 0, rotated.revision).unwrap();
    assert_eq!(after_rotation.len(), 1);
    assert_eq!(after_rotation[0].rotation, 90);
    let dest = rect(87.0, 90.0, 50.0, 100.0);
    let moved = w
        .revise_signature(doc.id, 0, rotated.revision, placed.revision, Some(dest))
        .unwrap();
    let after_move = w.signature_stamps(doc.id, 0, moved.revision).unwrap();
    assert_eq!(after_move[0].rotation, 90);
    assert_eq!(after_move[0].rect, dest);
}

#[test]
fn an_a0_page_supports_placing_and_revising_a_stamp() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let doc = open(
        &w,
        dir.path(),
        &[PageSpec {
            media: [0, 0, 2384, 3370],
            ..PageSpec::plain()
        }],
    );
    let tile = |x, y| {
        w.render_tile(TileRequest {
            doc,
            page: 0,
            scale: 1.0,
            x,
            y,
            w: 400,
            h: 250,
        })
        .unwrap()
    };
    let (x, y) = (1700, 2800);
    let original = tile(x, y);
    let distant = tile(130, 2700);
    let placed = w
        .place_signature(
            doc,
            0,
            0,
            rect(1720.0, 2820.0, 180.0, 60.0),
            quadrants(90, 30, true),
        )
        .unwrap()
        .info;
    let after = tile(x, y);
    assert_ne!(after, original);
    assert_eq!(tile(130, 2700), distant);

    let revised = w
        .revise_signature(
            doc,
            0,
            placed.revision,
            placed.revision,
            Some(rect(1800.0, 2920.0, 210.0, 70.0)),
        )
        .unwrap();
    assert_ne!(tile(x, y), after);
    w.revise_signature(doc, 0, revised.revision, placed.revision, None)
        .unwrap();
    assert_eq!(tile(x, y), original);
    w.undo(doc).unwrap();
    assert_ne!(tile(x, y), original);
    assert_eq!(tile(130, 2700), distant);
}

#[test]
fn a_stamp_survives_undo_redo_save_and_reopen() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let doc = open(&w, dir.path(), &[PageSpec::plain()]);
    let before = render(&w, doc, 0);
    let r = rect(200.0, 300.0, 120.0, 60.0);
    w.place_signature(doc, 0, 0, r, quadrants(60, 30, false))
        .unwrap();
    w.undo(doc).unwrap();
    w.redo(doc).unwrap();
    let saved = dir.path().join("redone.pdf");
    w.save_as(doc, saved.clone()).unwrap();
    w.close(doc).unwrap();
    let reopened = w.open(saved, None).unwrap();
    assert_stamp_at(&before, &render(&w, reopened.id, 0), r);
    w.close(reopened.id).unwrap();
}

fn encode(image: image::DynamicImage) -> Vec<u8> {
    let mut out = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

/// A 2x2 palette PNG: index 0 is opaque red, index 1 is fully transparent (tRNS).
fn palette_png() -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, 2, 2);
        encoder.set_color(png::ColorType::Indexed);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_palette(vec![255, 0, 0, 0, 0, 255]);
        encoder.set_trns(vec![255, 0]);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[0, 1, 1, 0]).unwrap();
    }
    out
}

#[test]
fn sixteen_bit_grey_alpha_and_palette_pngs_are_stamped_where_asked() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let sixteen = encode(image::DynamicImage::ImageRgba16(
        image::ImageBuffer::from_pixel(40, 20, image::Rgba([65535u16, 0, 0, 65535])),
    ));
    let grey_alpha = encode(image::DynamicImage::ImageLumaA8(
        image::ImageBuffer::from_pixel(40, 20, image::LumaA([0u8, 255])),
    ));
    for (what, bytes) in [
        ("16-bit RGBA", sixteen),
        ("grey with alpha", grey_alpha),
        ("palette with tRNS", palette_png()),
    ] {
        let doc = open(&w, dir.path(), &[PageSpec::plain()]);
        let before = render(&w, doc, 0);
        let r = rect(100.0, 200.0, 80.0, 40.0);
        w.place_signature(doc, 0, 0, r, bytes)
            .unwrap_or_else(|error| panic!("{what}: {error}"));
        let after = render(&w, doc, 0);
        assert_changes_only_inside(&before, &after, r);
        assert!(before != after, "{what}: nothing was drawn");
        w.close(doc).unwrap();
    }
}
