mod common;

use common::{assert_same_outside, pixel_at, render_page, worker};
use lopdf::{dictionary, Document, Object, Stream};
use pdf_core::{ForeignObjectChange, PageObjectKind, RectPt};
use std::path::{Path, PathBuf};

fn fixture(dir: &Path, drawing: &[u8], shared: bool) -> PathBuf {
    let mut doc = Document::with_version("1.7");
    let pages = doc.new_object_id();
    let contents = doc.add_object(Stream::new(dictionary! {}, drawing.to_vec()));
    let pixels = doc.add_object(Stream::new(dictionary! {
        "Type" => "XObject", "Subtype" => "Image", "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8,
        "Width" => 2, "Height" => 1,
    }, vec![255, 0, 0, 0, 0, 255]));
    let mut kids = Vec::new();
    for _ in 0..if shared { 2 } else { 1 } {
        kids.push(Object::Reference(doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages, "MediaBox" => vec![0.into(), 0.into(), 240.into(), 240.into()],
            "Contents" => contents,
        })));
    }
    doc.objects.insert(
        pages,
        dictionary! {
            "Type" => "Pages", "Count" => kids.len() as i64, "Kids" => kids,
            "Resources" => dictionary! { "XObject" => dictionary! { "Im" => pixels } },
        }
        .into(),
    );
    let root = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    doc.trailer.set("Root", root);
    let path = dir.join("foreign.pdf");
    doc.save(&path).unwrap();
    path
}

#[test]
fn nested_move_and_delete_are_local_and_undoable() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let source = fixture(
        dir.path(),
        b"q 2 0 0 2 10 10 cm q 20 20 20 10 re f Q Q q 180 180 12 12 re f Q",
        true,
    );
    let doc = w.open(source, None).unwrap();
    let before = render_page(&w, doc.id, 0, 2.0);
    let other = render_page(&w, doc.id, 1, 2.0);
    let entries = w.list_page_objects(doc.id, 0, doc.revision).unwrap();
    let target = &entries[0];
    assert_eq!(
        target.rect,
        RectPt {
            x: 50.0,
            y: 170.0,
            w: 40.0,
            h: 20.0
        }
    );
    assert!(target.editable);
    assert!(w
        .revise_foreign_object(
            doc.id,
            0,
            doc.revision + 1,
            target.id.clone(),
            ForeignObjectChange::Delete
        )
        .is_err());
    let moved = w
        .revise_foreign_object(
            doc.id,
            0,
            doc.revision,
            target.id.clone(),
            ForeignObjectChange::Move {
                dx: 41.0,
                dy: -37.0,
            },
        )
        .unwrap()
        .info;
    let moved_rect = RectPt {
        x: 91.0,
        y: 133.0,
        ..target.rect
    };
    let moved_image = render_page(&w, doc.id, 0, 2.0);
    assert_eq!(pixel_at(&moved_image, 2.0, 110.0, 144.0), [0, 0, 0]);
    assert_eq!(pixel_at(&moved_image, 2.0, 65.0, 181.0), [255; 3]);
    assert_same_outside(&before, &moved_image, 2.0, &[target.rect, moved_rect], 1.0);
    assert_eq!(render_page(&w, doc.id, 1, 2.0), other);
    assert!(w
        .revise_foreign_object(
            doc.id,
            0,
            moved.revision,
            target.id.clone(),
            ForeignObjectChange::Delete
        )
        .is_err());
    let moved_id = w.list_page_objects(doc.id, 0, moved.revision).unwrap()[0]
        .id
        .clone();
    let deleted = w
        .revise_foreign_object(
            doc.id,
            0,
            moved.revision,
            moved_id,
            ForeignObjectChange::Delete,
        )
        .unwrap()
        .info;
    assert_eq!(
        w.list_page_objects(doc.id, 0, deleted.revision)
            .unwrap()
            .len(),
        1
    );
    w.undo(doc.id).unwrap();
    assert_eq!(render_page(&w, doc.id, 0, 2.0), moved_image);
    w.undo(doc.id).unwrap();
    assert_eq!(render_page(&w, doc.id, 0, 2.0), before);
    w.redo(doc.id).unwrap();
    assert_eq!(render_page(&w, doc.id, 0, 2.0), moved_image);
}

#[test]
fn only_the_selected_image_occurrence_is_resized_or_replaced() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let source = fixture(
        dir.path(),
        b"q 2 0 0 2 5 10 cm q -20 0 0 15 40 20 cm /Im Do Q Q q 40 0 0 30 160 160 cm /Im Do Q",
        false,
    );
    let doc = w.open(source, None).unwrap();
    let before = render_page(&w, doc.id, 0, 2.0);
    let items = w.list_page_objects(doc.id, 0, doc.revision).unwrap();
    let target = &items[0];
    assert_eq!(target.kind, PageObjectKind::Image);
    let rect = RectPt {
        x: 50.0,
        y: 130.0,
        w: 60.0,
        h: 35.0,
    };
    let resized = w
        .revise_foreign_object(
            doc.id,
            0,
            doc.revision,
            target.id.clone(),
            ForeignObjectChange::ResizeImage { rect },
        )
        .unwrap()
        .info;
    let after = render_page(&w, doc.id, 0, 2.0);
    assert_eq!(pixel_at(&after, 2.0, 60.0, 140.0), [0, 0, 255]);
    assert_eq!(pixel_at(&after, 2.0, 100.0, 140.0), [255, 0, 0]);
    assert_same_outside(&before, &after, 2.0, &[rect, target.rect], 1.0);
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(2, 1, image::Rgb([0, 255, 0])))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let resized_id = w.list_page_objects(doc.id, 0, resized.revision).unwrap()[0]
        .id
        .clone();
    let replaced = w
        .replace_foreign_image(doc.id, 0, resized.revision, resized_id, png.into_inner())
        .unwrap()
        .info;
    let after = render_page(&w, doc.id, 0, 2.0);
    assert_eq!(pixel_at(&after, 2.0, 60.0, 140.0), [0, 255, 0]);
    assert_eq!(pixel_at(&after, 2.0, 170.0, 65.0), [255, 0, 0]);
    let path = dir.path().join("replaced.pdf");
    w.save_as(doc.id, path.clone()).unwrap();
    let reopened = w.open(path.clone(), None).unwrap();
    assert_eq!(
        w.list_page_objects(reopened.id, 0, reopened.revision)
            .unwrap()
            .len(),
        2
    );
    assert!(replaced.can_undo);
    if let Ok(output) = std::process::Command::new("qpdf")
        .arg("--check")
        .arg(path)
        .output()
    {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn shared_clipped_and_inline_content_has_no_edit_operations() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let source = fixture(dir.path(), b"q 10 10 30 30 re f 50 50 10 10 re f Q q 0 0 90 90 re W n q 15 0 0 15 20 20 cm /Im Do Q Q q 20 0 0 20 100 100 cm BI /W 1 /H 1 /BPC 8 /CS /RGB ID abc EI Q q 20 20 15 15 re f Q", false);
    let doc = w.open(source, None).unwrap();
    let items = w.list_page_objects(doc.id, 0, doc.revision).unwrap();
    assert_eq!(items.len(), 5);
    assert_eq!(items[2].reason.as_deref(), Some("Clipped"));
    assert_eq!(items[3].reason.as_deref(), Some("Inline image"));
    for item in items {
        assert!(!item.editable, "{item:?}");
        assert!(w
            .revise_foreign_object(
                doc.id,
                0,
                doc.revision,
                item.id,
                ForeignObjectChange::Delete
            )
            .is_err());
    }
    assert_eq!(w.info(doc.id).unwrap().revision, doc.revision);
}

#[test]
fn an_owned_picture_after_inline_data_is_listed_once() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let source = fixture(
        dir.path(),
        b"q 20 0 0 20 100 100 cm BI /W 1 /H 1 /BPC 8 /CS /RGB ID abc EI Q",
        false,
    );
    let doc = w.open(source, None).unwrap();
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(image::RgbImage::from_pixel(2, 1, image::Rgb([0, 255, 0])))
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    let image = w
        .place_image(
            doc.id,
            0,
            doc.revision,
            RectPt {
                x: 20.0,
                y: 30.0,
                w: 50.0,
                h: 25.0,
            },
            png.into_inner(),
        )
        .unwrap()
        .info;
    let items = w.list_page_objects(doc.id, 0, image.revision).unwrap();
    assert_eq!(items.len(), 2, "{items:?}");
    assert!(items[1].ours && items[1].editable);
}

#[test]
fn a_form_indexes_children_without_giving_them_source_edits() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let path = fixture(dir.path(), b"q 1 0 0 1 20 20 cm /Fm Do Q", false);
    let mut pdf = Document::load(&path).unwrap();
    let page = *pdf.get_pages().values().next().unwrap();
    let form = pdf.add_object(Stream::new(dictionary! {
        "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 5.into(), 10.into()],
        "Matrix" => vec![2.into(), 0.into(), 0.into(), 2.into(), 0.into(), 0.into()],
    }, b"q 0 0 10 15 re f Q".to_vec()));
    pdf.get_dictionary_mut(page).unwrap().set(
        "Resources",
        dictionary! { "XObject" => dictionary! { "Fm" => form } },
    );
    pdf.save(&path).unwrap();
    let doc = w.open(path, None).unwrap();
    let items = w.list_page_objects(doc.id, 0, doc.revision).unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(
        items[0].rect,
        RectPt {
            x: 20.0,
            y: 200.0,
            w: 10.0,
            h: 20.0
        }
    );
    assert_eq!(items[0].reason.as_deref(), Some("Inside a form"));
    assert!(!items[0].editable);
}

#[test]
fn editing_a_repeated_stream_changes_one_occurrence() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let path = fixture(dir.path(), b"q 30 0 0 20 30 30 cm /Im Do Q", false);
    let mut pdf = Document::load(&path).unwrap();
    let page = *pdf.get_pages().values().next().unwrap();
    let repeated = pdf
        .get_dictionary(page)
        .unwrap()
        .get(b"Contents")
        .unwrap()
        .clone();
    let start = pdf.add_object(Stream::new(dictionary! {}, b"q 1 0 0 1 100 0 cm".to_vec()));
    let end = pdf.add_object(Stream::new(dictionary! {}, b"Q".to_vec()));
    pdf.get_dictionary_mut(page).unwrap().set(
        "Contents",
        vec![repeated.clone(), start.into(), repeated, end.into()],
    );
    pdf.save(&path).unwrap();
    let doc = w.open(path, None).unwrap();
    let before = render_page(&w, doc.id, 0, 2.0);
    let objects = w.list_page_objects(doc.id, 0, doc.revision).unwrap();
    assert_eq!(objects.len(), 2);
    assert!(objects.iter().all(|object| object.editable));
    w.revise_foreign_object(
        doc.id,
        0,
        doc.revision,
        objects[1].id.clone(),
        ForeignObjectChange::Delete,
    )
    .unwrap();
    let after = render_page(&w, doc.id, 0, 2.0);
    assert_same_outside(&before, &after, 2.0, &[objects[1].rect], 1.0);
    assert_eq!(pixel_at(&after, 2.0, 35.0, 200.0), [255, 0, 0]);
    assert_eq!(pixel_at(&after, 2.0, 135.0, 200.0), [255; 3]);
}

#[test]
#[ignore = "set PDF_EDITOR_SAMPLES to a directory containing real PDF samples"]
fn real_world_foreign_objects_keep_pixels_outside_the_edit() {
    let samples = std::env::var_os("PDF_EDITOR_SAMPLES").expect("set PDF_EDITOR_SAMPLES");
    let w = worker();
    let mut counts = [0; 2];
    for entry in std::fs::read_dir(samples).unwrap().flatten() {
        let path = entry.path();
        if path.extension().and_then(|value| value.to_str()) != Some("pdf") {
            continue;
        }
        let Ok(doc) = w.open(path, None) else {
            continue;
        };
        for page in 0..doc.pages.len().min(3) as u32 {
            for kind in [PageObjectKind::Image, PageObjectKind::Path] {
                let revision = w.info(doc.id).unwrap().revision;
                let items = w.list_page_objects(doc.id, page, revision).unwrap();
                let Some(item) = items
                    .iter()
                    .find(|item| item.kind == kind && !item.ours && item.editable)
                else {
                    continue;
                };
                let before = render_page(&w, doc.id, page, 1.0);
                if w.revise_foreign_object(
                    doc.id,
                    page,
                    revision,
                    item.id.clone(),
                    ForeignObjectChange::Delete,
                )
                .is_ok()
                {
                    let after = render_page(&w, doc.id, page, 1.0);
                    assert_same_outside(&before, &after, 1.0, &[item.rect], 2.0);
                    w.undo(doc.id).unwrap();
                    assert_eq!(before, render_page(&w, doc.id, page, 1.0));
                    counts[usize::from(kind == PageObjectKind::Path)] += 1;
                } else {
                    assert_eq!(before, render_page(&w, doc.id, page, 1.0));
                    assert_eq!(revision, w.info(doc.id).unwrap().revision);
                }
            }
        }
        w.close(doc.id).unwrap();
    }
    println!(
        "Verified deletion and undo on {} existing images and {} existing paths",
        counts[0], counts[1]
    );
}

#[test]
fn a_narrow_path_moves_by_a_point_under_a_large_parent_scale() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let path = fixture(
        dir.path(),
        b"q 100000 0 0 100000 0 0 cm q .0002 0 0 .0002 .0002 .0002 cm 0 0 .025 1 re f Q Q",
        false,
    );
    let doc = w.open(path, None).unwrap();
    let objects = w.list_page_objects(doc.id, 0, doc.revision).unwrap();
    let old = &objects[0];
    assert!(old.editable && old.rect.w < 1.0);
    let moved = w
        .revise_foreign_object(
            doc.id,
            0,
            doc.revision,
            old.id.clone(),
            ForeignObjectChange::Move { dx: 1.0, dy: 0.0 },
        )
        .unwrap()
        .info;
    let actual = w.list_page_objects(doc.id, 0, moved.revision).unwrap()[0].rect;
    assert!((actual.x - old.rect.x - 1.0).abs() < 0.01, "{actual:?}");
}

#[test]
fn a_foreign_id_cannot_be_reused_for_a_different_page_or_object() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let path = fixture(
        dir.path(),
        b"q 20 20 30 30 re f Q q 80 80 30 30 re f Q",
        true,
    );
    let doc = w.open(path, None).unwrap();
    let id = w.list_page_objects(doc.id, 0, doc.revision).unwrap()[0]
        .id
        .clone();
    assert!(w
        .revise_foreign_object(
            doc.id,
            1,
            doc.revision,
            id.clone(),
            ForeignObjectChange::Delete
        )
        .is_err());
    let info = w
        .revise_foreign_object(
            doc.id,
            0,
            doc.revision,
            id.clone(),
            ForeignObjectChange::Delete,
        )
        .unwrap()
        .info;
    assert!(w
        .revise_foreign_object(doc.id, 0, info.revision, id, ForeignObjectChange::Delete)
        .is_err());
    assert_eq!(
        w.list_page_objects(doc.id, 0, info.revision).unwrap().len(),
        1
    );
}

#[test]
fn an_indirect_stencil_flag_keeps_the_image_read_only() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let path = fixture(dir.path(), b"q 30 0 0 20 30 30 cm /Im Do Q", false);
    let mut pdf = Document::load(&path).unwrap();
    let image = pdf
        .objects
        .iter()
        .find_map(|(id, value)| {
            value
                .as_stream()
                .ok()
                .filter(|stream| {
                    stream.dict.get(b"Subtype").and_then(Object::as_name).ok() == Some(b"Image")
                })
                .map(|_| *id)
        })
        .unwrap();
    let mask = pdf.add_object(Object::Boolean(true));
    let image = pdf.get_object_mut(image).unwrap().as_stream_mut().unwrap();
    image.dict.set("ImageMask", mask);
    image.dict.set("BitsPerComponent", 1);
    image.dict.remove(b"ColorSpace");
    image.set_plain_content(vec![0b0100_0000]);
    pdf.save(&path).unwrap();
    let doc = w.open(path, None).unwrap();
    let items = w.list_page_objects(doc.id, 0, doc.revision).unwrap();
    assert_eq!(items.len(), 1);
    assert!(!items[0].editable);
    assert_eq!(items[0].reason.as_deref(), Some("Uses an image stencil"));
}
