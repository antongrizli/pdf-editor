//! Task 3 of the text markup plan: listing a page's annotations.

mod common;

use common::{page_with_annots as page_with, text_lines_fixture, worker};
use lopdf::{dictionary, Document, Object, ObjectId, StringFormat};
use pdf_core::{CoreError, DocId, DocWorker, MarkupKind, MarkupSpec};

fn open(w: &DocWorker, path: std::path::PathBuf) -> (DocId, u64) {
    let info = w.open(path, None).unwrap();
    (info.id, info.revision)
}

fn rect(values: [i64; 4]) -> Object {
    Object::Array(values.iter().map(|v| Object::Integer(*v)).collect())
}

fn utf16(text: &str) -> Object {
    let mut bytes = vec![0xFE, 0xFF];
    for unit in text.encode_utf16() {
        bytes.extend(unit.to_be_bytes());
    }
    Object::String(bytes, StringFormat::Hexadecimal)
}

fn mixed(pdf: &mut Document) -> Object {
    let popup = pdf.new_object_id();
    let note = pdf.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Text", "Rect" => rect([100, 600, 120, 620]),
        "Contents" => utf16("Привет"), "C" => vec![Object::Real(1.0), Object::Real(0.0), Object::Real(0.0)],
        "Popup" => popup,
    });
    pdf.set_object(
        popup,
        dictionary! { "Type" => "Annot", "Subtype" => "Popup",
        "Rect" => rect([200, 600, 300, 700]), "Parent" => note },
    );
    let stamp = pdf.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Stamp", "Rect" => rect([300, 300, 340, 320]),
    });
    let link = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Link",
    "Rect" => rect([10, 10, 50, 30]) });
    let widget = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Widget",
    "FT" => "Tx", "Rect" => rect([10, 40, 50, 60]) });
    Object::Array(
        [note, popup, stamp, link, widget]
            .into_iter()
            .map(Object::Reference)
            .collect(),
    )
}

#[test]
fn lists_markup_stamp_and_text_annotations_with_displayed_rects() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, page_with(dir.path(), "mixed.pdf", mixed));
    let list = w.list_annotations(doc, 0, revision).unwrap();
    let subtypes: Vec<&str> = list.iter().map(|a| a.subtype.as_str()).collect();
    assert_eq!(
        subtypes,
        ["Text", "Stamp"],
        "links, widgets and popups are not listed"
    );
    let note = &list[0];
    assert_eq!(note.contents, "Привет");
    assert_eq!(note.color, Some([255, 0, 0]));
    // User rect [100 600 120 620] on a 792 pt page is displayed at x=100, y=792-620.
    assert_eq!(
        (note.rect.x, note.rect.y, note.rect.w, note.rect.h),
        (100.0, 172.0, 20.0, 20.0)
    );
    assert!(list[0].id != list[1].id && list[0].id > 0);
    // Serialised for the UI in camelCase.
    let json = serde_json::to_value(&list[0]).unwrap();
    assert!(json.get("contents").is_some() && json.get("subtype").is_some());
}

#[test]
fn lists_the_annotation_just_added_with_its_colour() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, text_lines_fixture(dir.path(), 0, None));
    assert!(w.list_annotations(doc, 0, revision).unwrap().is_empty());
    let rects = w
        .select_text(doc, 0, (74.0, 88.0), (95.0, 88.0))
        .unwrap()
        .rects;
    let outcome = w
        .add_markup(
            doc,
            0,
            revision,
            MarkupSpec {
                kind: MarkupKind::Highlight,
                color: [255, 235, 0],
                rects: rects.clone(),
            },
        )
        .unwrap();
    let list = w.list_annotations(doc, 0, outcome.info.revision).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].subtype, "Highlight");
    assert_eq!(list[0].color, Some([255, 235, 0]));
    assert!(
        list[0].rect.x <= rects[0].x && list[0].rect.x + list[0].rect.w >= rects[0].x + rects[0].w
    );
    // The same id comes back after Undo and Redo (snapshots restore the same bytes).
    let id = list[0].id;
    w.undo(doc).unwrap();
    let redone = w.redo(doc).unwrap();
    assert_eq!(
        w.list_annotations(doc, 0, redone.revision).unwrap()[0].id,
        id
    );
}

#[test]
fn hostile_annots_never_panic() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    type Make = fn(&mut Document) -> Object;
    let cases: Vec<(&str, Make, usize)> = vec![
        (
            "self reference",
            |pdf| {
                let id: ObjectId = pdf.new_object_id();
                pdf.set_object(id, Object::Reference(id));
                Object::Array(vec![Object::Reference(id), Object::Reference(id)])
            },
            0,
        ),
        (
            "integers",
            |_| Object::Array(vec![1.into(), 2.into(), Object::Null]),
            0,
        ),
        ("not an array", |_| Object::Integer(5), 0),
        (
            "annots points at a dictionary",
            |pdf| Object::Reference(pdf.add_object(dictionary! { "Type" => "Annot" })),
            0,
        ),
        (
            "huge and reversed rects",
            |pdf| {
                let a = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Square",
                "Rect" => rect([500, 700, 100, 300]) });
                let b = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Square",
                "Rect" => vec![Object::Real(1e30), Object::Real(-1e30), Object::Real(f32::MAX), Object::Real(0.0)] });
                let c = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Square",
                "Rect" => vec![Object::Integer(1)] });
                Object::Array(vec![
                    a.into(),
                    b.into(),
                    c.into(),
                    Object::Reference((9999, 0)),
                ])
            },
            1,
        ),
        (
            "100000 entries",
            |pdf| {
                let entries = (0..100_000)
                    .map(|_| {
                        Object::Reference(pdf.add_object(dictionary! { "Type" => "Annot",
                        "Subtype" => "Square", "Rect" => rect([10, 10, 20, 20]) }))
                    })
                    .collect();
                Object::Array(entries)
            },
            2000,
        ),
    ];
    for (what, make, expected_at_most) in cases {
        let (doc, revision) = open(&w, page_with(dir.path(), "hostile.pdf", make));
        let list = w
            .list_annotations(doc, 0, revision)
            .unwrap_or_else(|e| panic!("{what}: {e}"));
        assert!(
            list.len() <= expected_at_most.max(2000),
            "{what}: {}",
            list.len()
        );
        if what != "100000 entries" {
            assert!(
                list.len() <= expected_at_most,
                "{what}: {} listed",
                list.len()
            );
        }
        for item in &list {
            assert!(
                item.rect.w >= 0.0 && item.rect.h >= 0.0 && item.rect.x.is_finite(),
                "{what}: {item:?}"
            );
        }
        w.close(doc).unwrap();
    }
}

#[test]
fn stale_revision_or_bad_page_is_refused() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, page_with(dir.path(), "mixed.pdf", mixed));
    assert!(matches!(
        w.list_annotations(doc, 0, revision + 1),
        Err(CoreError::Stale)
    ));
    assert!(matches!(
        w.list_annotations(doc, 3, revision),
        Err(CoreError::PageOutOfRange { .. })
    ));
}

// ---- Task 1 of the 3b plan: the editable flag ----

fn named(pdf: &mut Document, subtype: &str, name: Option<&str>) -> ObjectId {
    let mut dict = dictionary! { "Type" => "Annot", "Subtype" => subtype,
    "Rect" => rect([100, 600, 140, 620]) };
    if let Some(name) = name {
        dict.set("NM", Object::string_literal(name));
    }
    pdf.add_object(dict)
}

#[test]
fn a_markup_annotation_added_by_the_editor_is_editable() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, text_lines_fixture(dir.path(), 0, None));
    let rects = w
        .select_text(doc, 0, (74.0, 88.0), (95.0, 88.0))
        .unwrap()
        .rects;
    let outcome = w
        .add_markup(
            doc,
            0,
            revision,
            MarkupSpec {
                kind: MarkupKind::Highlight,
                color: [255, 235, 0],
                rects,
            },
        )
        .unwrap();
    let list = w.list_annotations(doc, 0, outcome.info.revision).unwrap();
    assert!(list[0].editable);
    assert_eq!(serde_json::to_value(&list[0]).unwrap()["editable"], true);
    let saved = dir.path().join("saved.pdf");
    w.save_as(doc, saved.clone()).unwrap();
    let written = Document::load(&saved).unwrap();
    let page = *written.get_pages().values().next().unwrap();
    let annot = written
        .get_dictionary(page)
        .unwrap()
        .get_deref(b"Annots", &written)
        .unwrap()
        .as_array()
        .unwrap()[0]
        .as_reference()
        .unwrap();
    let nm = written
        .get_dictionary(annot)
        .unwrap()
        .get(b"NM")
        .unwrap()
        .as_str()
        .unwrap()
        .to_vec();
    assert!(
        nm.starts_with(b"pdfeditor:"),
        "{:?}",
        String::from_utf8_lossy(&nm)
    );
}

#[test]
fn two_annotations_get_different_names() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, mut revision) = open(&w, text_lines_fixture(dir.path(), 0, None));
    let rects = w
        .select_text(doc, 0, (74.0, 88.0), (95.0, 88.0))
        .unwrap()
        .rects;
    for _ in 0..2 {
        revision = w
            .add_markup(
                doc,
                0,
                revision,
                MarkupSpec {
                    kind: MarkupKind::Underline,
                    color: [0, 0, 0],
                    rects: rects.clone(),
                },
            )
            .unwrap()
            .info
            .revision;
    }
    let saved = dir.path().join("two.pdf");
    w.save_as(doc, saved.clone()).unwrap();
    let written = Document::load(&saved).unwrap();
    let names: Vec<Vec<u8>> = written
        .objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .filter_map(|d| d.get(b"NM").ok()?.as_str().ok().map(<[u8]>::to_vec))
        .collect();
    assert_eq!(names.len(), 2);
    assert_ne!(names[0], names[1]);
}

#[test]
fn foreign_annotations_and_wrong_subtypes_are_not_editable() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let path = page_with(dir.path(), "foreign.pdf", |pdf| {
        let ids = [
            named(pdf, "Stamp", None),
            named(pdf, "Text", None),
            named(pdf, "Text", Some("other")),
            named(pdf, "Square", Some("other")),
            named(pdf, "Polygon", Some("pdfeditor:1")),
            named(pdf, "Square", Some("pdfeditor:5")),
            named(pdf, "Text", Some("pdfeditor:2")),
            named(pdf, "FreeText", Some("pdfeditor:3")),
            named(pdf, "Ink", Some("pdfeditor:4")),
        ];
        Object::Array(ids.into_iter().map(Object::Reference).collect())
    });
    let (doc, revision) = open(&w, path);
    let list = w.list_annotations(doc, 0, revision).unwrap();
    let flags: Vec<(&str, bool)> = list
        .iter()
        .map(|a| (a.subtype.as_str(), a.editable))
        .collect();
    assert_eq!(
        flags,
        [
            ("Stamp", false),
            ("Text", false),
            ("Text", false),
            ("Square", false),
            ("Polygon", false),
            ("Square", true),
            ("Text", true),
            ("FreeText", true),
            ("Ink", true)
        ]
    );
}
