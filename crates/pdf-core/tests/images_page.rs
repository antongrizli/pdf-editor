//! Tasks 2-3 of the 4a plan: images placed as page content with a persistent marker.

mod common;

use std::io::Cursor;

use common::{assert_same_outside, pixel_at, render_page, text_lines_fixture, worker};
use image::{DynamicImage, ImageBuffer, ImageFormat, Rgb, Rgba};
use lopdf::{dictionary, Document, Object, Stream};
use pdf_core::{CoreError, DocId, DocWorker, RectPt};

const SCALE: f32 = 2.0;

fn rect(x: f32, y: f32, w: f32, h: f32) -> RectPt {
    RectPt { x, y, w, h }
}

fn open(w: &DocWorker, path: std::path::PathBuf) -> (DocId, u64) {
    let info = w.open(path, None).unwrap();
    (info.id, info.revision)
}

fn blank(w: &DocWorker, pages: u32) -> (DocId, u64) {
    let info = w.new_document(612.0, 792.0, pages).unwrap();
    (info.id, info.revision)
}

/// A 40x20 PNG: red left half, blue right half, opaque.
fn png() -> Vec<u8> {
    let image = ImageBuffer::from_fn(40, 20, |x, _| {
        if x < 20 {
            Rgba([255, 0, 0, 255])
        } else {
            Rgba([0, 0, 255, 255])
        }
    });
    let mut out = Vec::new();
    DynamicImage::ImageRgba8(image)
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .unwrap();
    out
}

fn jpeg() -> Vec<u8> {
    let image = ImageBuffer::from_fn(40, 20, |x, y| Rgb([(x * 6) as u8, (y * 9) as u8, 100]));
    let mut out = Vec::new();
    DynamicImage::ImageRgb8(image)
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Jpeg)
        .unwrap();
    out
}

fn is_reddish(p: [u8; 3]) -> bool {
    p[0] > 200 && p[1] < 80 && p[2] < 80
}

fn is_bluish(p: [u8; 3]) -> bool {
    p[2] > 200 && p[0] < 80 && p[1] < 80
}

fn saved(
    w: &DocWorker,
    doc: DocId,
    dir: &std::path::Path,
    name: &str,
) -> (std::path::PathBuf, Document) {
    let path = dir.join(name);
    w.save_as(doc, path.clone()).unwrap();
    let pdf = Document::load(&path).unwrap();
    (path, pdf)
}

fn page_content(pdf: &Document, index: usize) -> String {
    let id = *pdf.get_pages().values().nth(index).unwrap();
    String::from_utf8_lossy(&pdf.get_page_content(id)).into_owned()
}

// ---- Task 2: place and list ----

#[test]
fn a_png_is_placed_and_only_its_rect_changes() {
    let w = worker();
    let (doc, revision) = blank(&w, 2);
    let (before0, before1) = (
        render_page(&w, doc, 0, SCALE),
        render_page(&w, doc, 1, SCALE),
    );
    let r = rect(100.0, 100.0, 120.0, 60.0);
    let outcome = w.place_image(doc, 0, revision, r, png()).unwrap();
    assert_eq!(outcome.info.revision, revision + 1);
    assert!(outcome.info.dirty && outcome.info.can_undo);
    let after = render_page(&w, doc, 0, SCALE);
    assert_same_outside(&before0, &after, SCALE, &[r], 2.0);
    assert!(is_reddish(pixel_at(&after, SCALE, 130.0, 130.0)));
    assert!(is_bluish(pixel_at(&after, SCALE, 190.0, 130.0)));
    assert_eq!(render_page(&w, doc, 1, SCALE), before1);
}

#[test]
fn a_jpeg_is_embedded_unchanged_in_the_saved_file() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = blank(&w, 1);
    let source = jpeg();
    w.place_image(
        doc,
        0,
        revision,
        rect(100.0, 100.0, 120.0, 60.0),
        source.clone(),
    )
    .unwrap();
    let (_, pdf) = saved(&w, doc, dir.path(), "jpeg.pdf");
    let found = pdf
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .any(|s| {
            s.dict.get(b"Filter").ok().and_then(|f| f.as_name().ok()) == Some(b"DCTDecode")
                && s.content == source
        });
    assert!(found, "the JPEG bytes are in the file as they were");
}

#[test]
fn the_image_is_listed_with_a_stable_id_its_rect_and_rotation_and_twice_gives_two_ids() {
    let w = worker();
    let (doc, revision) = blank(&w, 1);
    assert!(w.list_images(doc, 0, revision).unwrap().is_empty());
    let first = w
        .place_image(doc, 0, revision, rect(100.0, 100.0, 120.0, 60.0), png())
        .unwrap();
    let second = w
        .place_image(
            doc,
            0,
            first.info.revision,
            rect(300.0, 300.0, 80.0, 40.0),
            png(),
        )
        .unwrap();
    let list = w.list_images(doc, 0, second.info.revision).unwrap();
    assert_eq!(list.len(), 2);
    assert_ne!(list[0].id, list[1].id);
    for image in &list {
        assert_eq!(image.id.len(), 16);
        assert!(image
            .id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()));
        assert_eq!((image.page, image.rotation), (0, 0));
    }
    let r = list[0].rect;
    assert!(
        (r.x - 100.0).abs() < 0.1
            && (r.y - 100.0).abs() < 0.1
            && (r.w - 120.0).abs() < 0.1
            && (r.h - 60.0).abs() < 0.1,
        "{r:?}"
    );
    let json = serde_json::to_value(&list[0]).unwrap();
    assert!(
        json.get("id").is_some() && json.get("rotation").is_some() && json.get("rect").is_some()
    );
}

#[test]
fn the_id_survives_save_and_reopen_and_the_image_can_be_listed_again() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = blank(&w, 1);
    let placed = w
        .place_image(doc, 0, revision, rect(100.0, 100.0, 120.0, 60.0), png())
        .unwrap();
    let before = w.list_images(doc, 0, placed.info.revision).unwrap();
    let (path, _) = saved(&w, doc, dir.path(), "persist.pdf");
    w.close(doc).unwrap();
    let (reopened, rev) = open(&w, path);
    let after = w.list_images(reopened, 0, rev).unwrap();
    assert_eq!(after.len(), 1);
    assert_eq!(after[0].id, before[0].id);
    assert!((after[0].rect.x - 100.0).abs() < 0.1 && (after[0].rect.w - 120.0).abs() < 0.1);
}

#[test]
fn undo_redo_and_a_stale_revision() {
    let w = worker();
    let (doc, revision) = blank(&w, 1);
    let clean = render_page(&w, doc, 0, SCALE);
    assert!(matches!(
        w.place_image(doc, 0, revision + 1, rect(10.0, 10.0, 50.0, 50.0), png()),
        Err(CoreError::Stale)
    ));
    let placed = w
        .place_image(doc, 0, revision, rect(100.0, 100.0, 120.0, 60.0), png())
        .unwrap();
    let drawn = render_page(&w, doc, 0, SCALE);
    let undone = w.undo(doc).unwrap();
    assert!(!undone.dirty && w.list_images(doc, 0, undone.revision).unwrap().is_empty());
    assert_eq!(render_page(&w, doc, 0, SCALE), clean);
    let redone = w.redo(doc).unwrap();
    assert_eq!(w.list_images(doc, 0, redone.revision).unwrap().len(), 1);
    assert_eq!(render_page(&w, doc, 0, SCALE), drawn);
    let _ = placed;
}

#[test]
fn empty_corrupt_oversized_images_and_bad_rects_are_refused_unchanged() {
    let w = worker();
    let (doc, revision) = blank(&w, 1);
    let good = rect(100.0, 100.0, 120.0, 60.0);
    for (what, bytes, r) in [
        ("empty", Vec::new(), good),
        ("garbage", b"definitely not an image".to_vec(), good),
        ("off page", png(), rect(600.0, 100.0, 120.0, 60.0)),
        ("negative", png(), rect(-50.0, 100.0, 120.0, 60.0)),
        ("nan", png(), rect(f32::NAN, 100.0, 120.0, 60.0)),
        ("too thin", png(), rect(100.0, 100.0, 0.5, 60.0)),
    ] {
        assert!(
            matches!(
                w.place_image(doc, 0, revision, r, bytes),
                Err(CoreError::InvalidRequest(_))
            ),
            "{what}"
        );
    }
    assert!(matches!(
        w.place_image(doc, 9, revision, good, png()),
        Err(CoreError::PageOutOfRange { .. })
    ));
    let info = w.info(doc).unwrap();
    assert!(!info.dirty && !info.can_undo && info.revision == revision);
}

#[test]
fn rotated_cropbox_and_userunit_pages_place_the_image_in_the_displayed_rect() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let r = rect(300.0, 300.0, 120.0, 60.0);
    let (upright, rev) = open(&w, text_lines_fixture(dir.path(), 0, None));
    w.place_image(upright, 0, rev, r, png()).unwrap();
    let reference = render_page(&w, upright, 0, SCALE);
    for (rotate, crop) in [(90, None), (180, None), (270, None)] {
        let (doc, rev) = open(&w, text_lines_fixture(dir.path(), rotate, crop));
        let outcome = w.place_image(doc, 0, rev, r, png()).unwrap();
        let listed = w.list_images(doc, 0, outcome.info.revision).unwrap();
        let got = listed[0].rect;
        assert!(
            (got.x - r.x).abs() < 0.1 && (got.y - r.y).abs() < 0.1 && (got.w - r.w).abs() < 0.1,
            "rotate {rotate}: {got:?}"
        );
        let image = render_page(&w, doc, 0, SCALE);
        let (mut total, mut same) = (0, 0);
        for dy in 0..(r.h * SCALE) as u32 {
            for dx in 0..(r.w * SCALE) as u32 {
                let (x, y) = (r.x + dx as f32 / SCALE, r.y + dy as f32 / SCALE);
                let (a, b) = (
                    pixel_at(&image, SCALE, x, y),
                    pixel_at(&reference, SCALE, x, y),
                );
                total += 1;
                if a.iter().zip(b).all(|(m, n)| m.abs_diff(n) <= 40) {
                    same += 1;
                }
            }
        }
        assert!(
            same as f32 / total as f32 > 0.97,
            "rotate {rotate}: {same}/{total}"
        );
        w.close(doc).unwrap();
    }
    // A cropped page: the displayed rectangle is relative to the crop box.
    let (cropped, rc) = open(
        &w,
        text_lines_fixture(dir.path(), 0, Some([50, 50, 562, 742])),
    );
    let outcome = w
        .place_image(cropped, 0, rc, rect(100.0, 100.0, 120.0, 60.0), png())
        .unwrap();
    let listed = w.list_images(cropped, 0, outcome.info.revision).unwrap();
    assert!((listed[0].rect.x - 100.0).abs() < 0.1 && (listed[0].rect.y - 100.0).abs() < 0.1);
    assert!(is_reddish(pixel_at(
        &render_page(&w, cropped, 0, SCALE),
        SCALE,
        130.0,
        130.0
    )));
}

fn user_unit_fixture(dir: &std::path::Path) -> std::path::PathBuf {
    let path = text_lines_fixture(dir, 0, None);
    let mut pdf = Document::load(&path).unwrap();
    let page = *pdf.get_pages().values().next().unwrap();
    pdf.get_dictionary_mut(page).unwrap().set("UserUnit", 2.0);
    let out = dir.join("userunit.pdf");
    pdf.save(&out).unwrap();
    out
}

#[test]
fn a_user_unit_page_places_the_image_where_the_displayed_rect_says() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, user_unit_fixture(dir.path()));
    let before = render_page(&w, doc, 0, SCALE);
    let r = rect(300.0, 300.0, 240.0, 120.0);
    let outcome = w.place_image(doc, 0, revision, r, png()).unwrap();
    let after = render_page(&w, doc, 0, SCALE);
    assert_same_outside(&before, &after, SCALE, &[r], 2.0);
    assert!(is_reddish(pixel_at(&after, SCALE, 330.0, 360.0)));
    let listed = w.list_images(doc, 0, outcome.info.revision).unwrap();
    assert!(
        (listed[0].rect.x - r.x).abs() < 0.2 && (listed[0].rect.w - r.w).abs() < 0.2,
        "{:?}",
        listed[0].rect
    );
}

// ---- resources and markers ----

fn image_object(pdf: &mut Document) -> lopdf::ObjectId {
    pdf.add_object(Stream::new(
        dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 2, "Height" => 2,
        "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8 },
        [0u8, 200, 0].repeat(4),
    ))
}

#[derive(Clone, Copy)]
enum Resources {
    SharedByTwoPages,
    InheritedFromPages,
    IndirectXObjectDictionary,
}

fn resource_fixture(dir: &std::path::Path, kind: Resources) -> std::path::PathBuf {
    let mut pdf = Document::with_version("1.7");
    let pages = pdf.new_object_id();
    let img = image_object(&mut pdf);
    let xobjects = dictionary! { "Img1" => img };
    let resources: Object = match kind {
        Resources::IndirectXObjectDictionary => {
            dictionary! { "XObject" => pdf.add_object(xobjects) }.into()
        }
        _ => dictionary! { "XObject" => xobjects }.into(),
    };
    let shared = pdf.add_object(resources.clone());
    let mut kids = Vec::new();
    for _ in 0..2 {
        let contents = pdf.add_object(Stream::new(
            dictionary! {},
            b"q 40 0 0 40 20 20 cm /Img1 Do Q".to_vec(),
        ));
        let mut page = dictionary! { "Type" => "Page", "Parent" => pages,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()], "Contents" => contents };
        match kind {
            Resources::SharedByTwoPages => page.set("Resources", shared),
            Resources::InheritedFromPages => {}
            Resources::IndirectXObjectDictionary => page.set("Resources", resources.clone()),
        }
        kids.push(Object::Reference(pdf.add_object(page)));
    }
    let mut pages_dict = dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 2 };
    if matches!(kind, Resources::InheritedFromPages) {
        pages_dict.set("Resources", resources);
    }
    pdf.set_object(pages, pages_dict);
    let root = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    pdf.trailer.set("Root", root);
    let path = dir.join("res.pdf");
    pdf.save(&path).unwrap();
    path
}

#[test]
fn shared_inherited_and_indirect_resources_and_name_collisions_are_handled() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    for (what, kind) in [
        ("shared", Resources::SharedByTwoPages),
        ("inherited", Resources::InheritedFromPages),
        ("indirect", Resources::IndirectXObjectDictionary),
    ] {
        let (doc, revision) = open(&w, resource_fixture(dir.path(), kind));
        let before1 = render_page(&w, doc, 1, SCALE);
        let r = rect(300.0, 300.0, 120.0, 60.0);
        let outcome = w.place_image(doc, 0, revision, r, png()).unwrap();
        let after0 = render_page(&w, doc, 0, SCALE);
        assert!(
            is_reddish(pixel_at(&after0, SCALE, 330.0, 330.0)),
            "{what}: image drawn"
        );
        assert_eq!(
            render_page(&w, doc, 1, SCALE),
            before1,
            "{what}: the other page is unchanged"
        );
        assert_eq!(
            w.list_images(doc, 0, outcome.info.revision).unwrap().len(),
            1,
            "{what}"
        );
        assert!(
            w.list_images(doc, 1, outcome.info.revision)
                .unwrap()
                .is_empty(),
            "{what}"
        );
        let (_, pdf) = saved(&w, doc, dir.path(), "out.pdf");
        assert!(
            page_content(&pdf, 0).contains("/Img1 Do"),
            "{what}: the original drawing is kept"
        );
        assert!(
            !page_content(&pdf, 1).contains("PdfEditorImage"),
            "{what}: no marker on the other page"
        );
        w.close(doc).unwrap();
    }
}

fn marker_fixture(dir: &std::path::Path, content: &str) -> std::path::PathBuf {
    let mut pdf = Document::with_version("1.7");
    let pages = pdf.new_object_id();
    let img = image_object(&mut pdf);
    let contents = pdf.add_object(Stream::new(dictionary! {}, content.as_bytes().to_vec()));
    let page = pdf.add_object(dictionary! { "Type" => "Page", "Parent" => pages,
    "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()], "Contents" => contents,
    "Resources" => dictionary! { "XObject" => dictionary! { "Img1" => img } } });
    pdf.set_object(
        pages,
        dictionary! { "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1 },
    );
    let root = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    pdf.trailer.set("Root", root);
    let path = dir.join("marker.pdf");
    pdf.save(&path).unwrap();
    path
}

#[test]
fn a_hand_edited_nested_duplicate_or_malformed_marker_is_listed_only_when_exact() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let section = |id: &str, y: i32| {
        format!("/PdfEditorImage <</ID ({id})>> BDC\nq 50 0 0 50 100 {y} cm /Img1 Do Q\nEMC\n")
    };
    let content = [
        section("aaaaaaaaaaaaaaaa", 600),
        // Extra operators inside the q: not our exact shape.
        "/PdfEditorImage <</ID (bbbbbbbbbbbbbbbb)>> BDC\nq 50 0 0 50 100 500 cm 1 0 0 rg /Img1 Do Q\nEMC\n".to_owned(),
        // Nested in another marked-content section: still exact, still listed.
        format!("/OC /Layer BDC\n{}EMC\n", section("cccccccccccccccc", 400)),
        // The same id twice: listed once, at the first position.
        section("dddddddddddddddd", 300),
        section("dddddddddddddddd", 200),
        // Not 16 lowercase hex characters, or not a marker we wrote.
        section("short", 150),
        section("ZZZZZZZZZZZZZZZZ", 120),
        "/PdfEditorImage <</Other (eeeeeeeeeeeeeeee)>> BDC\nq 50 0 0 50 100 100 cm /Img1 Do Q\nEMC\n".to_owned(),
    ]
    .concat();
    let (doc, revision) = open(&w, marker_fixture(dir.path(), &content));
    let list = w.list_images(doc, 0, revision).unwrap();
    let ids: Vec<&str> = list.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(
        ids,
        ["aaaaaaaaaaaaaaaa", "cccccccccccccccc", "dddddddddddddddd"]
    );
    let d = &list[2];
    assert!(
        (d.rect.y - (792.0 - 350.0)).abs() < 0.2,
        "the first of the duplicates wins: {:?}",
        d.rect
    );
}

#[test]
fn other_page_content_is_kept_when_an_image_is_added() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let original = "0 0 1 rg 10 10 100 100 re f\n/Img1 Do\n";
    let (doc, revision) = open(&w, marker_fixture(dir.path(), original));
    let (_, before) = saved(&w, doc, dir.path(), "before.pdf");
    let kept = page_content(&before, 0);
    w.place_image(doc, 0, revision, rect(300.0, 300.0, 120.0, 60.0), png())
        .unwrap();
    let (_, after) = saved(&w, doc, dir.path(), "after.pdf");
    let content = page_content(&after, 0);
    // The page's own instructions stay as they were, closed in a q/Q pair, before our section.
    let original_at = content
        .find(kept.trim())
        .unwrap_or_else(|| panic!("original instructions missing:\n{content}"));
    let marker_at = content.find("PdfEditorImage").unwrap();
    assert!(original_at < marker_at, "{content}");
    assert!(
        content[original_at..marker_at].contains('Q'),
        "the original content is closed before the section"
    );
}

// ---- Task 3: move, resize, delete and replace ----

fn green_square() -> Vec<u8> {
    let image = ImageBuffer::from_pixel(20, 20, Rgba([0u8, 200, 0, 255]));
    let mut out = Vec::new();
    DynamicImage::ImageRgba8(image)
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .unwrap();
    out
}

fn tall_png() -> Vec<u8> {
    let image = ImageBuffer::from_pixel(10, 40, Rgba([200u8, 0, 200, 255]));
    let mut out = Vec::new();
    DynamicImage::ImageRgba8(image)
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .unwrap();
    out
}

fn is_greenish(p: [u8; 3]) -> bool {
    p[1] > 150 && p[0] < 80 && p[2] < 80
}

/// Places the two-colour PNG at `r` and returns the revision after it and the image id.
fn placed(w: &DocWorker, doc: DocId, revision: u64, r: RectPt) -> (u64, String) {
    let next = w
        .place_image(doc, 0, revision, r, png())
        .unwrap()
        .info
        .revision;
    let id = w.list_images(doc, 0, next).unwrap().remove(0).id;
    (next, id)
}

#[test]
fn moving_changes_only_the_old_and_new_rectangles_and_keeps_the_id() {
    let w = worker();
    let (doc, revision) = blank(&w, 1);
    let clean = render_page(&w, doc, 0, SCALE);
    let a = rect(100.0, 100.0, 120.0, 60.0);
    let (revision, id) = placed(&w, doc, revision, a);
    let b = rect(300.0, 400.0, 120.0, 60.0);
    let outcome = w
        .revise_image(doc, 0, revision, id.clone(), Some(b))
        .unwrap();
    assert_eq!(outcome.info.revision, revision + 1);
    let after = render_page(&w, doc, 0, SCALE);
    assert_same_outside(&clean, &after, SCALE, &[a, b], 2.0);
    assert_eq!(
        pixel_at(&after, SCALE, 130.0, 130.0),
        pixel_at(&clean, SCALE, 130.0, 130.0),
        "the old spot is clean"
    );
    assert!(
        is_reddish(pixel_at(&after, SCALE, 330.0, 430.0))
            && is_bluish(pixel_at(&after, SCALE, 390.0, 430.0))
    );
    let list = w.list_images(doc, 0, outcome.info.revision).unwrap();
    assert_eq!((list.len(), list[0].id.as_str()), (1, id.as_str()));
    assert!((list[0].rect.x - 300.0).abs() < 0.1 && (list[0].rect.y - 400.0).abs() < 0.1);
}

#[test]
fn resizing_scales_the_image_into_the_new_rect_on_rotated_and_cropped_pages() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    for (rotate, crop) in [
        (0, None),
        (90, None),
        (180, None),
        (270, None),
        (0, Some([50, 50, 562, 742])),
    ] {
        let (doc, revision) = open(&w, text_lines_fixture(dir.path(), rotate, crop));
        let (revision, id) = placed(&w, doc, revision, rect(300.0, 300.0, 120.0, 60.0));
        let target = rect(250.0, 250.0, 200.0, 100.0);
        let outcome = w.revise_image(doc, 0, revision, id, Some(target)).unwrap();
        let list = w.list_images(doc, 0, outcome.info.revision).unwrap();
        let r = list[0].rect;
        assert!(
            (r.x - 250.0).abs() < 0.1
                && (r.y - 250.0).abs() < 0.1
                && (r.w - 200.0).abs() < 0.1
                && (r.h - 100.0).abs() < 0.1,
            "rotate {rotate} crop {crop:?}: {r:?}"
        );
        let image = render_page(&w, doc, 0, SCALE);
        assert!(
            is_reddish(pixel_at(&image, SCALE, 290.0, 300.0)),
            "rotate {rotate}: left half red"
        );
        assert!(
            is_bluish(pixel_at(&image, SCALE, 410.0, 300.0)),
            "rotate {rotate}: right half blue"
        );
        w.close(doc).unwrap();
    }
}

#[test]
fn deleting_removes_the_section_and_every_pixel_of_it() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = blank(&w, 1);
    let clean = render_page(&w, doc, 0, SCALE);
    let (revision, id) = placed(&w, doc, revision, rect(100.0, 100.0, 120.0, 60.0));
    let outcome = w.revise_image(doc, 0, revision, id, None).unwrap();
    assert!(w
        .list_images(doc, 0, outcome.info.revision)
        .unwrap()
        .is_empty());
    assert_eq!(render_page(&w, doc, 0, SCALE), clean);
    let (_, pdf) = saved(&w, doc, dir.path(), "deleted.pdf");
    assert!(!page_content(&pdf, 0).contains("PdfEditorImage"));
}

#[test]
fn replacing_keeps_the_centre_and_width_and_takes_the_new_aspect() {
    let w = worker();
    let (doc, revision) = blank(&w, 1);
    let (revision, id) = placed(&w, doc, revision, rect(100.0, 100.0, 120.0, 60.0));
    let outcome = w
        .replace_image(doc, 0, revision, id.clone(), green_square())
        .unwrap();
    let list = w.list_images(doc, 0, outcome.info.revision).unwrap();
    assert_eq!(list[0].id, id);
    let r = list[0].rect;
    // Width 120 kept, height 120 (1:1), centre (160, 130) kept.
    assert!(
        (r.w - 120.0).abs() < 0.1 && (r.h - 120.0).abs() < 0.1,
        "{r:?}"
    );
    assert!(
        (r.x + r.w / 2.0 - 160.0).abs() < 0.1 && (r.y + r.h / 2.0 - 130.0).abs() < 0.1,
        "{r:?}"
    );
    let image = render_page(&w, doc, 0, SCALE);
    assert!(is_greenish(pixel_at(&image, SCALE, 160.0, 130.0)));
    assert!(
        is_greenish(pixel_at(&image, SCALE, 160.0, 80.0)),
        "the taller picture reaches above the old box"
    );
}

#[test]
fn replacing_near_the_page_edge_is_clamped_into_the_page() {
    let w = worker();
    let (doc, revision) = blank(&w, 1);
    let (revision, id) = placed(&w, doc, revision, rect(400.0, 700.0, 200.0, 60.0));
    let outcome = w.replace_image(doc, 0, revision, id, tall_png()).unwrap();
    let r = w.list_images(doc, 0, outcome.info.revision).unwrap()[0].rect;
    assert!(
        r.x >= -0.5 && r.y >= -0.5 && r.x + r.w <= 612.5 && r.y + r.h <= 792.5,
        "{r:?}"
    );
    assert!(
        (r.h / r.w - 4.0).abs() < 0.05,
        "the aspect of the new picture is kept: {r:?}"
    );
}

#[test]
fn replacing_with_a_bad_image_or_an_unknown_id_is_refused_unchanged() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = blank(&w, 1);
    let (revision, id) = placed(&w, doc, revision, rect(100.0, 100.0, 120.0, 60.0));
    let before = render_page(&w, doc, 0, SCALE);
    for (what, bytes) in [("empty", Vec::new()), ("garbage", b"nope".to_vec())] {
        assert!(
            matches!(
                w.replace_image(doc, 0, revision, id.clone(), bytes),
                Err(CoreError::InvalidRequest(_))
            ),
            "{what}"
        );
    }
    assert!(matches!(
        w.replace_image(doc, 0, revision, "0000000000000000".into(), png()),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        w.revise_image(doc, 0, revision, "0000000000000000".into(), None),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        w.revise_image(
            doc,
            0,
            revision,
            id.clone(),
            Some(rect(900.0, 0.0, 50.0, 50.0))
        ),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        w.revise_image(doc, 0, revision + 1, id.clone(), None),
        Err(CoreError::Stale)
    ));
    assert_eq!(render_page(&w, doc, 0, SCALE), before);
    assert_eq!(w.info(doc).unwrap().revision, revision);
    // A section that is not in the exact shape is refused as well.
    let content = "/PdfEditorImage <</ID (bbbbbbbbbbbbbbbb)>> BDC\nq 50 0 0 50 100 500 cm 1 0 0 rg /Img1 Do Q\nEMC\n";
    let (m, mrev) = open(&w, marker_fixture(dir.path(), content));
    assert!(matches!(
        w.revise_image(m, 0, mrev, "bbbbbbbbbbbbbbbb".into(), None),
        Err(CoreError::InvalidRequest(_))
    ));
}

#[test]
fn each_edit_is_one_undo_step_and_redo_reapplies_it() {
    let w = worker();
    let (doc, revision) = blank(&w, 1);
    let (revision, id) = placed(&w, doc, revision, rect(100.0, 100.0, 120.0, 60.0));
    let start = render_page(&w, doc, 0, SCALE);
    let moved = w
        .revise_image(
            doc,
            0,
            revision,
            id.clone(),
            Some(rect(300.0, 300.0, 120.0, 60.0)),
        )
        .unwrap();
    let moved_render = render_page(&w, doc, 0, SCALE);
    let undone = w.undo(doc).unwrap();
    assert_eq!(render_page(&w, doc, 0, SCALE), start);
    assert_eq!(
        w.list_images(doc, 0, undone.revision).unwrap()[0].rect.x as i32,
        100
    );
    let redone = w.redo(doc).unwrap();
    assert_eq!(render_page(&w, doc, 0, SCALE), moved_render);
    let replaced = w
        .replace_image(doc, 0, redone.revision, id.clone(), green_square())
        .unwrap();
    let undone = w.undo(doc).unwrap();
    assert_eq!(render_page(&w, doc, 0, SCALE), moved_render);
    w.redo(doc).unwrap();
    let deleted = w
        .revise_image(doc, 0, w.info(doc).unwrap().revision, id, None)
        .unwrap();
    assert!(deleted.info.can_undo);
    w.undo(doc).unwrap();
    assert_eq!(
        w.list_images(doc, 0, w.info(doc).unwrap().revision)
            .unwrap()
            .len(),
        1
    );
    let _ = (moved, replaced, undone);
}

#[test]
fn the_marker_still_works_after_a_revise_save_and_reopen() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = blank(&w, 1);
    let (revision, id) = placed(&w, doc, revision, rect(100.0, 100.0, 120.0, 60.0));
    w.revise_image(
        doc,
        0,
        revision,
        id.clone(),
        Some(rect(300.0, 300.0, 120.0, 60.0)),
    )
    .unwrap();
    let (path, _) = saved(&w, doc, dir.path(), "r.pdf");
    w.close(doc).unwrap();
    let (reopened, rev) = open(&w, path);
    let list = w.list_images(reopened, 0, rev).unwrap();
    assert_eq!((list.len(), list[0].id.as_str()), (1, id.as_str()));
    assert!((list[0].rect.x - 300.0).abs() < 0.1);
    let moved = w
        .revise_image(
            reopened,
            0,
            rev,
            id.clone(),
            Some(rect(50.0, 50.0, 60.0, 30.0)),
        )
        .unwrap();
    assert!(
        (w.list_images(reopened, 0, moved.info.revision).unwrap()[0]
            .rect
            .x
            - 50.0)
            .abs()
            < 0.1
    );
    let replaced = w
        .replace_image(reopened, 0, moved.info.revision, id, green_square())
        .unwrap();
    assert!(is_greenish(pixel_at(
        &render_page(&w, reopened, 0, SCALE),
        SCALE,
        80.0,
        65.0
    )));
    let _ = replaced;
}
