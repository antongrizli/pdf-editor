mod common;

use common::{assert_same_outside, render_page, worker};
use pdf_core::{RectPt, ShapeKind, ShapeSpec};

fn shape(kind: ShapeKind) -> ShapeSpec {
    ShapeSpec {
        kind,
        rect: RectPt {
            x: 50.0,
            y: 60.0,
            w: 80.0,
            h: 40.0,
        },
        from_to: matches!(kind, ShapeKind::Line | ShapeKind::Arrow)
            .then_some(((130.0, 60.0), (50.0, 60.0))),
        stroke: [220, 0, 0],
        width: 20.0,
        fill: matches!(kind, ShapeKind::Rectangle | ShapeKind::Ellipse).then_some([0, 0, 220]),
    }
}

#[test]
fn shape_dictionaries_and_appearances_round_trip() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    for (kind, subtype) in [
        (ShapeKind::Line, "Line"),
        (ShapeKind::Arrow, "Line"),
        (ShapeKind::Rectangle, "Square"),
        (ShapeKind::Ellipse, "Circle"),
    ] {
        let doc = w.new_document(200.0, 200.0, 1).unwrap();
        let before = render_page(&w, doc.id, 0, 2.0);
        let after = w
            .add_shape(doc.id, 0, doc.revision, shape(kind))
            .unwrap()
            .info;
        let marks = w.list_annotations(doc.id, 0, after.revision).unwrap();
        let mark = &marks[0];
        assert_eq!(mark.subtype, subtype);
        assert!(mark.editable);
        assert_eq!(mark.fill, shape(kind).fill);
        assert_eq!(mark.line_width, Some(20.0));
        let rendered = render_page(&w, doc.id, 0, 2.0);
        assert_ne!(before.as_raw(), rendered.as_raw());
        assert_same_outside(&before, &rendered, 2.0, &[mark.rect], 1.0);
        let path = dir.path().join(format!("{kind:?}.pdf"));
        w.save_as(doc.id, path.clone()).unwrap();
        let pdf = lopdf::Document::load(&path).unwrap();
        let dict = pdf.get_dictionary((mark.id, 0)).unwrap();
        assert_eq!(dict.get(b"F").unwrap().as_i64().unwrap(), 4);
        assert!(dict.get(b"AP").unwrap().as_dict().unwrap().has(b"N"));
        assert!(dict
            .get(b"NM")
            .unwrap()
            .as_str()
            .unwrap()
            .starts_with(b"pdfeditor:"));
        if kind == ShapeKind::Arrow {
            assert_eq!(
                dict.get(b"LE").unwrap().as_array().unwrap()[1]
                    .as_name()
                    .unwrap(),
                b"OpenArrow"
            );
            let line = dict.get(b"L").unwrap().as_array().unwrap();
            assert!(line[0].as_float().unwrap() > line[2].as_float().unwrap());
        }
        if let Ok(check) = std::process::Command::new("qpdf")
            .arg("--check")
            .arg(path)
            .output()
        {
            assert!(
                check.status.success(),
                "{}",
                String::from_utf8_lossy(&check.stderr)
            );
        }
    }
}

#[test]
fn invalid_shape_revisions_and_geometry_leave_page_unchanged() {
    let w = worker();
    let doc = w.new_document(200.0, 200.0, 1).unwrap();
    let mut spec = shape(ShapeKind::Arrow);
    assert!(w
        .add_shape(doc.id, 0, doc.revision + 1, spec.clone())
        .is_err());
    for width in [0.49, 20.01, f32::NAN] {
        spec.width = width;
        assert!(w.add_shape(doc.id, 0, doc.revision, spec.clone()).is_err());
    }
    spec.width = 2.0;
    spec.from_to = Some(((10.0, 10.0), (10.0, 10.0)));
    assert!(w.add_shape(doc.id, 0, doc.revision, spec).is_err());
    assert!(w
        .list_annotations(doc.id, 0, doc.revision)
        .unwrap()
        .is_empty());
}

#[test]
fn shape_edits_preserve_direction_and_round_trip() {
    use pdf_core::AnnotationPatch;
    let w = worker();
    let doc = w.new_document(300.0, 300.0, 1).unwrap();
    let added = w
        .add_shape(doc.id, 0, doc.revision, shape(ShapeKind::Arrow))
        .unwrap()
        .info;
    let id = w.list_annotations(doc.id, 0, added.revision).unwrap()[0].id;
    let style = w
        .update_annotation(
            doc.id,
            0,
            added.revision,
            id,
            AnnotationPatch {
                width: Some(4.0),
                color: Some([0, 120, 0]),
                ..Default::default()
            },
        )
        .unwrap();
    let moved = w
        .update_annotation(
            doc.id,
            0,
            style.info.revision,
            id,
            AnnotationPatch {
                rect: Some(RectPt {
                    x: 100.0,
                    y: 160.0,
                    w: 150.0,
                    h: 80.0,
                }),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        w.list_annotations(doc.id, 0, moved.info.revision).unwrap()[0].line_width,
        Some(4.0)
    );
    w.undo(doc.id).unwrap();
    w.redo(doc.id).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("arrow.pdf");
    w.save_as(doc.id, path.clone()).unwrap();
    let pdf = lopdf::Document::load(&path).unwrap();
    let entries = pdf
        .get_dictionary((id, 0))
        .unwrap()
        .get(b"L")
        .unwrap()
        .as_array()
        .unwrap();
    let values: Vec<f32> = entries.iter().map(|v| v.as_float().unwrap()).collect();
    assert!(values[0] > values[2]);
    assert!((values[1] - values[3]).abs() < 0.01);
    let reopened = w.open(path, None).unwrap();
    let mark = &w
        .list_annotations(reopened.id, 0, reopened.revision)
        .unwrap()[0];
    assert_eq!(mark.color, Some([0, 120, 0]));
    w.delete_annotation(reopened.id, 0, reopened.revision, mark.id)
        .unwrap();
}

#[test]
fn fill_controls_only_apply_to_closed_shapes() {
    use pdf_core::AnnotationPatch;
    let w = worker();
    for kind in [ShapeKind::Arrow, ShapeKind::Rectangle, ShapeKind::Ellipse] {
        let doc = w.new_document(200.0, 200.0, 1).unwrap();
        let added = w
            .add_shape(doc.id, 0, doc.revision, shape(kind))
            .unwrap()
            .info;
        let id = w.list_annotations(doc.id, 0, added.revision).unwrap()[0].id;
        let fill = Some([0, 220, 0]);
        let conflicting = AnnotationPatch {
            fill,
            no_fill: Some(true),
            ..Default::default()
        };
        assert!(w
            .update_annotation(doc.id, 0, added.revision, id, conflicting)
            .is_err());
        let changed = w.update_annotation(
            doc.id,
            0,
            added.revision,
            id,
            AnnotationPatch {
                fill,
                ..Default::default()
            },
        );
        if kind == ShapeKind::Arrow {
            assert!(changed.is_err());
            continue;
        }
        let changed = changed.unwrap();
        assert_eq!(
            w.list_annotations(doc.id, 0, changed.info.revision)
                .unwrap()[0]
                .fill,
            fill
        );
        let clear = w
            .update_annotation(
                doc.id,
                0,
                changed.info.revision,
                id,
                AnnotationPatch {
                    no_fill: Some(true),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(
            w.list_annotations(doc.id, 0, clear.info.revision).unwrap()[0].fill,
            None
        );
    }
}

#[test]
fn rotated_cropped_shapes_follow_displayed_points() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    for (rotation, crop, unit) in [(90, Some([25, 40, 570, 740]), 1), (270, None, 2)] {
        let path = common::text_lines_fixture(dir.path(), rotation, crop);
        let mut pdf = lopdf::Document::load(&path).unwrap();
        let page = *pdf.get_pages().values().next().unwrap();
        pdf.get_dictionary_mut(page).unwrap().set("UserUnit", unit);
        pdf.save(&path).unwrap();
        let doc = w.open(path, None).unwrap();
        let before = render_page(&w, doc.id, 0, 2.0);
        let spec = ShapeSpec {
            width: 4.0,
            ..shape(ShapeKind::Ellipse)
        };
        let result = w
            .add_shape(doc.id, 0, doc.revision, spec.clone())
            .unwrap()
            .info;
        let after = render_page(&w, doc.id, 0, 2.0);
        assert_eq!(
            w.list_annotations(doc.id, 0, result.revision).unwrap()[0].rect,
            spec.rect
        );
        assert_eq!(common::pixel_at(&after, 2.0, 90.0, 80.0), [0, 0, 220]);
        assert_same_outside(&before, &after, 2.0, &[spec.rect], 1.0);
    }
}

#[test]
fn a_wide_vertical_arrow_paints_near_the_edge() {
    let w = worker();
    let doc = w.new_document(200.0, 200.0, 1).unwrap();
    let before = render_page(&w, doc.id, 0, 2.0);
    let mut spec = shape(ShapeKind::Arrow);
    spec.from_to = Some(((1.0, 90.0), (1.0, 10.0)));
    let result = w.add_shape(doc.id, 0, doc.revision, spec).unwrap().info;
    let mark = &w.list_annotations(doc.id, 0, result.revision).unwrap()[0];
    let after = render_page(&w, doc.id, 0, 2.0);
    assert_eq!(common::pixel_at(&after, 2.0, 1.0, 60.0), [220, 0, 0]);
    assert_same_outside(&before, &after, 2.0, &[mark.rect], 1.0);
}

#[test]
fn updating_a_shape_leaves_a_shared_appearance_on_another_page_unchanged() {
    let w = worker();
    let doc = w.new_document(200.0, 200.0, 2).unwrap();
    let spec = shape(ShapeKind::Rectangle);
    let first = w
        .add_shape(doc.id, 0, doc.revision, spec.clone())
        .unwrap()
        .info;
    let second = w.add_shape(doc.id, 1, first.revision, spec).unwrap().info;
    let first_id = w.list_annotations(doc.id, 0, second.revision).unwrap()[0].id;
    let second_id = w.list_annotations(doc.id, 1, second.revision).unwrap()[0].id;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shared-appearance.pdf");
    w.save_as(doc.id, path.clone()).unwrap();
    w.close(doc.id).unwrap();
    let mut pdf = lopdf::Document::load(&path).unwrap();
    let original = pdf
        .get_dictionary((first_id, 0))
        .unwrap()
        .get(b"AP")
        .unwrap()
        .clone();
    pdf.get_dictionary_mut((second_id, 0))
        .unwrap()
        .set("AP", original);
    pdf.save(&path).unwrap();
    let doc = w.open(path, None).unwrap();
    let before = render_page(&w, doc.id, 1, 2.0);
    w.update_annotation(
        doc.id,
        0,
        doc.revision,
        first_id,
        pdf_core::AnnotationPatch {
            fill: Some([0, 220, 0]),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(before, render_page(&w, doc.id, 1, 2.0));
}

#[test]
fn redirecting_an_arrow_on_a_rotated_page_preserves_its_tail_and_round_trips() {
    use pdf_core::AnnotationPatch;
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let path = common::text_lines_fixture(dir.path(), 90, Some([25, 40, 570, 740]));
    let doc = w.open(path, None).unwrap();
    let spec = shape(ShapeKind::Arrow);
    let added = w
        .add_shape(doc.id, 0, doc.revision, spec.clone())
        .unwrap()
        .info;
    let before = w
        .list_annotations(doc.id, 0, added.revision)
        .unwrap()
        .remove(0);
    assert_eq!(before.from_to, Some(((130.0, 60.0), (50.0, 60.0))));
    let before_render = render_page(&w, doc.id, 0, 2.0);
    for ends in [
        ((130.0, 60.0), (130.0, 60.0)),
        ((130.0, 60.0), (-5.0, 60.0)),
    ] {
        assert!(w
            .update_annotation(
                doc.id,
                0,
                added.revision,
                before.id,
                AnnotationPatch {
                    from_to: Some(ends),
                    ..Default::default()
                }
            )
            .is_err());
    }
    let redirected = Some(((130.0, 60.0), (130.0, 150.0)));
    let changed = w
        .update_annotation(
            doc.id,
            0,
            added.revision,
            before.id,
            AnnotationPatch {
                from_to: redirected,
                ..Default::default()
            },
        )
        .unwrap();
    let after = w
        .list_annotations(doc.id, 0, changed.info.revision)
        .unwrap()
        .remove(0);
    assert_eq!(after.from_to, redirected);
    assert_eq!(after.id, before.id);
    let after_render = render_page(&w, doc.id, 0, 2.0);
    assert_eq!(
        common::pixel_at(&after_render, 2.0, 130.0, 120.0),
        [220, 0, 0]
    );
    assert_same_outside(
        &before_render,
        &after_render,
        2.0,
        &[before.rect, after.rect],
        1.0,
    );
    let undone = w.undo(doc.id).unwrap();
    assert_eq!(
        w.list_annotations(doc.id, 0, undone.revision).unwrap()[0].from_to,
        before.from_to
    );
    let redone = w.redo(doc.id).unwrap();
    assert_eq!(
        w.list_annotations(doc.id, 0, redone.revision).unwrap()[0].from_to,
        redirected
    );

    let saved = dir.path().join("redirected-arrow.pdf");
    w.save_as(doc.id, saved.clone()).unwrap();
    let pdf = lopdf::Document::load(saved).unwrap();
    let annotation = pdf.get_dictionary((after.id, 0)).unwrap();
    assert_eq!(
        annotation.get(b"LE").unwrap().as_array().unwrap()[1]
            .as_name()
            .unwrap(),
        b"OpenArrow"
    );
}
