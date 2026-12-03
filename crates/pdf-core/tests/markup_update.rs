//! Task 2 of the 3b plan: moving, resizing and recolouring text-markup annotations.

mod common;

use common::{page_with_annots, render_page, text_lines_fixture, worker};
use lopdf::{dictionary, Document, Object, Stream};
use pdf_core::{AnnotationPatch, CoreError, DocId, DocWorker, MarkupKind, MarkupSpec, RectPt};

const SCALE: f32 = 2.0;
const YELLOW: [u8; 3] = [255, 235, 0];
const GREEN: [u8; 3] = [60, 200, 60];

fn open(w: &DocWorker, path: std::path::PathBuf) -> (DocId, u64) {
    let info = w.open(path, None).unwrap();
    (info.id, info.revision)
}

fn patch() -> AnnotationPatch {
    AnnotationPatch::default()
}

/// Adds a highlight over "Hello" and returns (revision, annotation id, its listed rect).
fn highlight(w: &DocWorker, doc: DocId, revision: u64, kind: MarkupKind) -> (u64, u32, RectPt) {
    let rects = w
        .select_text(doc, 0, (74.0, 88.0), (95.0, 88.0))
        .unwrap()
        .rects;
    let next = w
        .add_markup(
            doc,
            0,
            revision,
            MarkupSpec {
                kind,
                color: YELLOW,
                rects,
            },
        )
        .unwrap()
        .info
        .revision;
    let listed = w.list_annotations(doc, 0, next).unwrap();
    (next, listed[0].id, listed[0].rect)
}

fn pixel(image: &image::RgbaImage, x: f32, y: f32) -> [u8; 3] {
    let p = image.get_pixel((x * SCALE) as u32, (y * SCALE) as u32).0;
    [p[0], p[1], p[2]]
}

fn close(a: [u8; 3], b: [u8; 3], tolerance: u8) -> bool {
    a.iter().zip(b).all(|(x, y)| x.abs_diff(y) <= tolerance)
}

fn greenish(p: [u8; 3]) -> bool {
    p[1] > p[0] + 20 && p[1] > p[2] + 20
}

fn yellowish(p: [u8; 3]) -> bool {
    p[0] > 200 && p[1] > 190 && p[2] < 140
}

/// Every pixel more than `pad` points outside all `regions` is equal in both renders.
fn same_outside(a: &image::RgbaImage, b: &image::RgbaImage, regions: &[RectPt], pad: f32) {
    for (x, y, p) in a.enumerate_pixels() {
        let (xp, yp) = (x as f32 / SCALE, y as f32 / SCALE);
        let inside = regions.iter().any(|r| {
            xp >= r.x - pad && xp <= r.x + r.w + pad && yp >= r.y - pad && yp <= r.y + r.h + pad
        });
        if !inside {
            assert!(
                close(
                    p.0[..3].try_into().unwrap(),
                    b.get_pixel(x, y).0[..3].try_into().unwrap(),
                    2
                ),
                "pixel {x},{y} changed"
            );
        }
    }
}

fn moved(rect: RectPt, dx: f32, dy: f32) -> RectPt {
    RectPt {
        x: rect.x + dx,
        y: rect.y + dy,
        ..rect
    }
}

fn quadpoints_of(path: &std::path::Path) -> Vec<f32> {
    let pdf = Document::load(path).unwrap();
    let page = *pdf.get_pages().values().next().unwrap();
    let annot = pdf
        .get_dictionary(page)
        .unwrap()
        .get_deref(b"Annots", &pdf)
        .unwrap()
        .as_array()
        .unwrap()[0]
        .as_reference()
        .unwrap();
    pdf.get_dictionary(annot)
        .unwrap()
        .get(b"QuadPoints")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_float().unwrap())
        .collect()
}

#[test]
fn recolouring_a_highlight_changes_only_its_pixels_and_keeps_its_id() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, text_lines_fixture(dir.path(), 0, None));
    let (revision, id, rect) = highlight(&w, doc, revision, MarkupKind::Highlight);
    let before = render_page(&w, doc, 0, SCALE);
    let outcome = w
        .update_annotation(
            doc,
            0,
            revision,
            id,
            AnnotationPatch {
                color: Some(GREEN),
                ..patch()
            },
        )
        .unwrap();
    assert_eq!(outcome.info.revision, revision + 1);
    let after = render_page(&w, doc, 0, SCALE);
    same_outside(&before, &after, &[rect], 2.0);
    assert!(yellowish(pixel(&before, rect.x + 1.5, rect.y + 1.5)));
    assert!(greenish(pixel(&after, rect.x + 1.5, rect.y + 1.5)));
    let listed = w.list_annotations(doc, 0, outcome.info.revision).unwrap();
    assert_eq!(
        (listed.len(), listed[0].id, listed[0].color),
        (1, id, Some(GREEN))
    );
    assert!(listed[0].editable);
}

#[test]
fn moving_a_highlight_moves_the_pixels_and_quadpoints_by_the_same_delta() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, text_lines_fixture(dir.path(), 0, None));
    let clean = render_page(&w, doc, 0, SCALE);
    let (revision, id, rect) = highlight(&w, doc, revision, MarkupKind::Highlight);
    let target = moved(rect, 0.0, 100.0);
    let saved_before = dir.path().join("before.pdf");
    w.save_as(doc, saved_before.clone()).unwrap();
    let outcome = w
        .update_annotation(
            doc,
            0,
            revision,
            id,
            AnnotationPatch {
                rect: Some(target),
                ..patch()
            },
        )
        .unwrap();
    let after = render_page(&w, doc, 0, SCALE);
    // The old spot is the clean page again, the new spot is tinted.
    assert!(close(
        pixel(&after, rect.x + 1.5, rect.y + 1.5),
        pixel(&clean, rect.x + 1.5, rect.y + 1.5),
        2
    ));
    assert!(yellowish(pixel(&after, target.x + 1.5, target.y + 1.5)));
    let listed = w.list_annotations(doc, 0, outcome.info.revision).unwrap();
    assert!(
        (listed[0].rect.y - target.y).abs() < 0.05 && (listed[0].rect.x - target.x).abs() < 0.05,
        "{:?}",
        listed[0].rect
    );
    let saved_after = dir.path().join("after.pdf");
    w.save_as(doc, saved_after.clone()).unwrap();
    let (a, b) = (quadpoints_of(&saved_before), quadpoints_of(&saved_after));
    assert_eq!(a.len(), b.len());
    for (i, (x, y)) in a.iter().zip(&b).enumerate() {
        let expected = y - x;
        // x coordinates unchanged, y coordinates 100 pt lower on the page (user y decreases by 100).
        let want = if i % 2 == 0 { 0.0 } else { -100.0 };
        assert!((expected - want).abs() < 0.05, "point {i}: {x} -> {y}");
    }
}

#[test]
fn resizing_scales_the_quads_and_the_underline_stays_inside() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, text_lines_fixture(dir.path(), 0, None));
    let (revision, id, rect) = highlight(&w, doc, revision, MarkupKind::Underline);
    let target = RectPt {
        w: rect.w * 2.0,
        ..rect
    };
    let before = render_page(&w, doc, 0, SCALE);
    let outcome = w
        .update_annotation(
            doc,
            0,
            revision,
            id,
            AnnotationPatch {
                rect: Some(target),
                ..patch()
            },
        )
        .unwrap();
    let after = render_page(&w, doc, 0, SCALE);
    same_outside(&before, &after, &[rect, target], 2.0);
    let listed = w.list_annotations(doc, 0, outcome.info.revision).unwrap();
    assert!((listed[0].rect.w - target.w).abs() < 0.05);
    // The underline now reaches near the new right edge.
    let y = rect.y + (rect.h - 2.0) * 0.92 + 1.0;
    // The helper's colour is yellow: blue is the channel that drops where the line is drawn.
    let dark = |x: f32| pixel(&after, x, y)[2] < 120;
    assert!((0..10).any(|i| dark(target.x + target.w - 2.0 - i as f32 * 0.5)));
}

fn editable_highlight_fixture(dir: &std::path::Path, extras: bool) -> std::path::PathBuf {
    page_with_annots(dir, "custom.pdf", |pdf| {
        let ap = pdf.add_object(Stream::new(
            dictionary! { "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![71.into(), 600.into(), 111.into(), 620.into()],
            "Resources" => dictionary! {} },
            b"1 1 0 rg 71 600 40 20 re f".to_vec(),
        ));
        let popup = pdf.new_object_id();
        let reply = pdf.new_object_id();
        let note = pdf.new_object_id();
        let mut dict = dictionary! {
            "Type" => "Annot", "Subtype" => "Highlight", "F" => 4,
            "NM" => Object::string_literal("pdfeditor:test"),
            "Rect" => vec![71.into(), 600.into(), 111.into(), 620.into()],
            "QuadPoints" => vec![72.into(), 618.into(), 110.into(), 618.into(), 72.into(), 602.into(), 110.into(), 602.into()],
            "C" => vec![Object::Real(1.0), Object::Real(1.0), Object::Real(0.0)],
            "AP" => dictionary! { "N" => ap },
        };
        if extras {
            dict.set("Popup", popup);
            dict.set("PEExtra", Object::string_literal("keep me"));
        }
        pdf.set_object(note, dict);
        pdf.set_object(
            popup,
            dictionary! { "Type" => "Annot", "Subtype" => "Popup",
            "Rect" => vec![200.into(), 600.into(), 300.into(), 700.into()], "Parent" => note },
        );
        pdf.set_object(
            reply,
            dictionary! { "Type" => "Annot", "Subtype" => "Text",
            "Rect" => vec![10.into(), 10.into(), 30.into(), 30.into()], "IRT" => note },
        );
        Object::Array(vec![note.into(), popup.into(), reply.into()])
    })
}

#[test]
fn the_same_object_id_popup_irt_and_unknown_keys_survive() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, editable_highlight_fixture(dir.path(), true));
    let list = w.list_annotations(doc, 0, revision).unwrap();
    let id = list.iter().find(|a| a.subtype == "Highlight").unwrap().id;
    w.update_annotation(
        doc,
        0,
        revision,
        id,
        AnnotationPatch {
            color: Some(GREEN),
            contents: Some("hi".into()),
            ..patch()
        },
    )
    .unwrap();
    let saved = dir.path().join("saved.pdf");
    w.save_as(doc, saved.clone()).unwrap();
    let pdf = Document::load(&saved).unwrap();
    let dict = pdf
        .objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .find(|d| d.get(b"NM").is_ok())
        .unwrap();
    assert_eq!(
        dict.get(b"NM").unwrap().as_str().unwrap(),
        b"pdfeditor:test"
    );
    assert_eq!(dict.get(b"PEExtra").unwrap().as_str().unwrap(), b"keep me");
    assert!(dict.has(b"Popup") && dict.has(b"AP") && dict.has(b"M"));
    assert_eq!(dict.get(b"Contents").unwrap().as_str().unwrap(), b"hi");
    let replies = pdf
        .objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .filter(|d| d.has(b"IRT"))
        .count();
    assert_eq!(replies, 1);
    assert_eq!(
        w.list_annotations(doc, 0, w.info(doc).unwrap().revision)
            .unwrap()
            .iter()
            .filter(|a| a.id == id)
            .count(),
        1
    );
}

#[test]
fn one_undo_step_restores_the_render_and_the_old_appearance() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, text_lines_fixture(dir.path(), 0, None));
    let (revision, id, _) = highlight(&w, doc, revision, MarkupKind::Highlight);
    let before = render_page(&w, doc, 0, SCALE);
    let outcome = w
        .update_annotation(
            doc,
            0,
            revision,
            id,
            AnnotationPatch {
                color: Some(GREEN),
                ..patch()
            },
        )
        .unwrap();
    assert!(outcome.info.can_undo);
    let undone = w.undo(doc).unwrap();
    assert_eq!(render_page(&w, doc, 0, SCALE), before);
    assert_eq!(
        w.list_annotations(doc, 0, undone.revision).unwrap()[0].color,
        Some(YELLOW)
    );
    let redone = w.redo(doc).unwrap();
    assert_eq!(
        w.list_annotations(doc, 0, redone.revision).unwrap()[0].color,
        Some(GREEN)
    );
}

#[test]
fn a_foreign_annotation_is_refused_unchanged() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let path = page_with_annots(dir.path(), "foreign.pdf", |pdf| {
        let a = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Highlight",
            "Rect" => vec![71.into(), 600.into(), 111.into(), 620.into()],
            "QuadPoints" => vec![72.into(), 618.into(), 110.into(), 618.into(), 72.into(), 602.into(), 110.into(), 602.into()] });
        Object::Array(vec![a.into()])
    });
    let (doc, revision) = open(&w, path);
    let id = w.list_annotations(doc, 0, revision).unwrap()[0].id;
    assert!(matches!(
        w.update_annotation(
            doc,
            0,
            revision,
            id,
            AnnotationPatch {
                color: Some(GREEN),
                ..patch()
            }
        ),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(!w.info(doc).unwrap().dirty);
}

#[test]
fn bad_values_an_empty_patch_and_a_stale_revision_are_refused() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, text_lines_fixture(dir.path(), 0, None));
    let (revision, id, rect) = highlight(&w, doc, revision, MarkupKind::Highlight);
    let bad = [
        ("empty", patch()),
        (
            "nan",
            AnnotationPatch {
                rect: Some(RectPt {
                    x: f32::NAN,
                    ..rect
                }),
                ..patch()
            },
        ),
        (
            "off page",
            AnnotationPatch {
                rect: Some(moved(rect, 5000.0, 0.0)),
                ..patch()
            },
        ),
        (
            "too thin",
            AnnotationPatch {
                rect: Some(RectPt { w: 0.2, ..rect }),
                ..patch()
            },
        ),
        (
            "long contents",
            AnnotationPatch {
                contents: Some("x".repeat(10_001)),
                ..patch()
            },
        ),
        (
            "font size on a highlight",
            AnnotationPatch {
                font_size: Some(12.0),
                ..patch()
            },
        ),
        (
            "width on a highlight",
            AnnotationPatch {
                width: Some(2.0),
                ..patch()
            },
        ),
    ];
    for (what, p) in bad {
        assert!(
            matches!(
                w.update_annotation(doc, 0, revision, id, p),
                Err(CoreError::InvalidRequest(_))
            ),
            "{what}"
        );
    }
    assert!(matches!(
        w.update_annotation(
            doc,
            0,
            revision + 1,
            id,
            AnnotationPatch {
                color: Some(GREEN),
                ..patch()
            }
        ),
        Err(CoreError::Stale)
    ));
    assert!(matches!(
        w.update_annotation(
            doc,
            0,
            revision,
            99_999,
            AnnotationPatch {
                color: Some(GREEN),
                ..patch()
            }
        ),
        Err(CoreError::InvalidRequest(_))
    ));
    assert_eq!(w.info(doc).unwrap().revision, revision);
}

#[test]
fn malformed_quadpoints_never_panic_and_a_missing_appearance_is_rebuilt() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    for (what, quads, ok) in [
        ("missing", None, false),
        ("seven numbers", Some(vec![Object::Integer(1); 7]), false),
        ("text", Some(vec![Object::string_literal("x"); 8]), false),
        (
            "fine without an appearance",
            Some((0..8).map(|i| Object::Integer(72 + i % 2 * 38)).collect()),
            true,
        ),
    ] {
        let path = page_with_annots(dir.path(), "q.pdf", |pdf| {
            let mut d = dictionary! { "Type" => "Annot", "Subtype" => "Highlight",
            "NM" => Object::string_literal("pdfeditor:q"),
            "Rect" => vec![71.into(), 600.into(), 111.into(), 620.into()] };
            if let Some(q) = quads.clone() {
                d.set("QuadPoints", q);
            }
            Object::Array(vec![pdf.add_object(d).into()])
        });
        let (doc, revision) = open(&w, path);
        let id = w.list_annotations(doc, 0, revision).unwrap()[0].id;
        let result = w.update_annotation(
            doc,
            0,
            revision,
            id,
            AnnotationPatch {
                color: Some(GREEN),
                ..patch()
            },
        );
        assert_eq!(result.is_ok(), ok, "{what}: {result:?}");
        w.close(doc).unwrap();
    }
}

#[test]
fn rotated_and_cropbox_pages_round_trip_a_move() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    for (rotate, crop, from, to) in [
        (90, None, (704.0, 75.0), (704.0, 95.0)),
        (0, Some([50, 50, 562, 742]), (24.0, 39.0), (45.0, 39.0)),
    ] {
        let (doc, revision) = open(&w, text_lines_fixture(dir.path(), rotate, crop));
        let clean = render_page(&w, doc, 0, SCALE);
        let rects = w.select_text(doc, 0, from, to).unwrap().rects;
        let revision = w
            .add_markup(
                doc,
                0,
                revision,
                MarkupSpec {
                    kind: MarkupKind::Highlight,
                    color: YELLOW,
                    rects,
                },
            )
            .unwrap()
            .info
            .revision;
        let listed = w.list_annotations(doc, 0, revision).unwrap();
        let (id, rect) = (listed[0].id, listed[0].rect);
        let target = if rotate == 90 {
            moved(rect, -100.0, 0.0)
        } else {
            moved(rect, 0.0, 120.0)
        };
        w.update_annotation(
            doc,
            0,
            revision,
            id,
            AnnotationPatch {
                rect: Some(target),
                ..patch()
            },
        )
        .unwrap_or_else(|e| panic!("rotate {rotate}: {rect:?} -> {target:?}: {e}"));
        let after = render_page(&w, doc, 0, SCALE);
        assert!(
            close(
                pixel(&after, rect.x + 1.5, rect.y + 1.5),
                pixel(&clean, rect.x + 1.5, rect.y + 1.5),
                2
            ),
            "rotate {rotate}: old spot"
        );
        assert!(
            yellowish(pixel(&after, target.x + 1.5, target.y + 1.5)),
            "rotate {rotate}: new spot"
        );
        w.close(doc).unwrap();
    }
}

// ---- review follow-ups ----

fn raw_annotation(
    dir: &std::path::Path,
    extra: impl FnOnce(&mut lopdf::Dictionary),
) -> std::path::PathBuf {
    page_with_annots(dir, "raw.pdf", |pdf| {
        let mut d = dictionary! { "NM" => Object::string_literal("pdfeditor:raw"),
        "Rect" => vec![100.into(), 600.into(), 200.into(), 640.into()] };
        extra(&mut d);
        Object::Array(vec![pdf.add_object(d).into()])
    })
}

#[test]
fn hostile_ink_and_free_text_data_never_panic() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let odd = || Object::Array(vec![Object::Array(vec![1.into(), 2.into(), 3.into()])]);
    let text = || Object::Array(vec![Object::Array(vec![Object::string_literal("x")])]);
    let many = || {
        Object::Array(
            (0..70)
                .map(|_| Object::Array(vec![1.into(), 2.into()]))
                .collect(),
        )
    };
    for (what, make, ok) in [
        (
            "odd InkList",
            Box::new(|d: &mut lopdf::Dictionary| {
                d.set("Subtype", "Ink");
                d.set("InkList", odd());
            }) as Box<dyn FnOnce(&mut lopdf::Dictionary)>,
            false,
        ),
        (
            "text InkList",
            Box::new(|d: &mut lopdf::Dictionary| {
                d.set("Subtype", "Ink");
                d.set("InkList", text());
            }),
            false,
        ),
        (
            "missing InkList",
            Box::new(|d: &mut lopdf::Dictionary| {
                d.set("Subtype", "Ink");
            }),
            false,
        ),
        (
            "too many strokes",
            Box::new(|d: &mut lopdf::Dictionary| {
                d.set("Subtype", "Ink");
                d.set("InkList", many());
            }),
            false,
        ),
        (
            "garbled DA",
            Box::new(|d: &mut lopdf::Dictionary| {
                d.set("Subtype", "FreeText");
                d.set("DA", Object::string_literal("garbage"));
                d.set("Contents", Object::string_literal("old"));
            }),
            true,
        ),
        (
            "missing DA",
            Box::new(|d: &mut lopdf::Dictionary| {
                d.set("Subtype", "FreeText");
                d.set("Contents", Object::string_literal("old"));
            }),
            true,
        ),
    ] {
        let (doc, revision) = open(&w, raw_annotation(dir.path(), make));
        let id = w.list_annotations(doc, 0, revision).unwrap()[0].id;
        let patch = if what.contains("DA") {
            AnnotationPatch {
                contents: Some("new".into()),
                ..patch()
            }
        } else {
            AnnotationPatch {
                color: Some(GREEN),
                ..patch()
            }
        };
        let result = w.update_annotation(doc, 0, revision, id, patch);
        assert_eq!(result.is_ok(), ok, "{what}: {result:?}");
        w.close(doc).unwrap();
    }
}

#[test]
fn free_text_and_ink_moves_round_trip_on_rotated_pages() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    for rotate in [90, 180, 270] {
        let (doc, revision) = open(&w, text_lines_fixture(dir.path(), rotate, None));
        let clean = render_page(&w, doc, 0, SCALE);
        let free = pdf_core::FreeTextSpec {
            rect: RectPt {
                x: 300.0,
                y: 300.0,
                w: 180.0,
                h: 40.0,
            },
            contents: "Moved text".into(),
            color: [0, 0, 0],
            font_size: 14.0,
        };
        let revision = w
            .add_free_text(doc, 0, revision, free)
            .unwrap()
            .info
            .revision;
        let ink = pdf_core::InkSpec {
            strokes: vec![vec![(300.0, 400.0), (400.0, 430.0)]],
            color: [220, 0, 0],
            width: 3.0,
        };
        let revision = w.add_ink(doc, 0, revision, ink).unwrap().info.revision;
        let listed = w.list_annotations(doc, 0, revision).unwrap();
        let mut revision = revision;
        for annotation in &listed {
            let target = moved(annotation.rect, 0.0, 100.0);
            revision = w
                .update_annotation(
                    doc,
                    0,
                    revision,
                    annotation.id,
                    AnnotationPatch {
                        rect: Some(target),
                        ..patch()
                    },
                )
                .unwrap()
                .info
                .revision;
            let now = w.list_annotations(doc, 0, revision).unwrap();
            let after = now.iter().find(|a| a.id == annotation.id).unwrap().rect;
            assert!(
                (after.y - target.y).abs() < 0.1 && (after.x - target.x).abs() < 0.1,
                "rotate {rotate} {}: {after:?} vs {target:?}",
                annotation.subtype
            );
        }
        let image = render_page(&w, doc, 0, SCALE);
        let marked = |r: RectPt| {
            (0..(r.w * SCALE) as u32).any(|i| {
                (0..(r.h * SCALE) as u32).any(|j| {
                    let p = image
                        .get_pixel((r.x * SCALE) as u32 + i, (r.y * SCALE) as u32 + j)
                        .0;
                    let q = clean
                        .get_pixel((r.x * SCALE) as u32 + i, (r.y * SCALE) as u32 + j)
                        .0;
                    p[..3].iter().zip(&q[..3]).any(|(a, b)| a.abs_diff(*b) > 60)
                })
            })
        };
        for annotation in &listed {
            assert!(
                marked(moved(annotation.rect, 0.0, 100.0)),
                "rotate {rotate} {}: nothing at the new spot",
                annotation.subtype
            );
        }
        w.close(doc).unwrap();
    }
}
