//! Tasks 3-5 of the 3b plan: sticky notes, free text and ink.

mod common;

use common::{assert_same_outside, pixel_at, render_page, text_lines_fixture, worker};
use lopdf::{Dictionary, Document, Object};
use pdf_core::{AnnotationPatch, CoreError, DocId, DocWorker, NoteSpec, RectPt};

const SCALE: f32 = 2.0;
const NOTE_YELLOW: [u8; 3] = [255, 235, 0];

fn open(w: &DocWorker, path: std::path::PathBuf) -> (DocId, u64) {
    let info = w.open(path, None).unwrap();
    (info.id, info.revision)
}

fn blank(w: &DocWorker) -> (DocId, u64) {
    let info = w.new_document(612.0, 792.0, 1).unwrap();
    (info.id, info.revision)
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> RectPt {
    RectPt { x, y, w, h }
}

fn note(point: (f32, f32), contents: &str) -> NoteSpec {
    NoteSpec {
        point,
        contents: contents.into(),
        color: NOTE_YELLOW,
    }
}

/// All annotation dictionaries of the saved file whose subtype is `subtype`, with the document.
fn saved_annots(
    w: &DocWorker,
    doc: DocId,
    dir: &std::path::Path,
    subtype: &str,
) -> (Document, Vec<(lopdf::ObjectId, Dictionary)>) {
    let path = dir.join(format!("saved-{subtype}.pdf"));
    w.save_as(doc, path.clone()).unwrap();
    let pdf = Document::load(&path).unwrap();
    let found = pdf
        .objects
        .iter()
        .filter_map(|(id, o)| Some((*id, o.as_dict().ok()?.clone())))
        .filter(|(_, d)| {
            d.get(b"Subtype").and_then(Object::as_name).ok() == Some(subtype.as_bytes())
        })
        .collect();
    (pdf, found)
}

fn qpdf_ok(path: &std::path::Path) {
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

// ---- Task 3: sticky notes ----

#[test]
fn a_note_is_written_with_text_popup_and_icon_appearance() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = blank(&w);
    w.add_note(doc, 0, revision, note((200.0, 300.0), "Check this"))
        .unwrap();
    let (pdf, notes) = saved_annots(&w, doc, dir.path(), "Text");
    assert_eq!(notes.len(), 1);
    let (id, dict) = &notes[0];
    assert_eq!(dict.get(b"Name").unwrap().as_name().unwrap(), b"Note");
    assert_eq!(
        dict.get(b"Contents").unwrap().as_str().unwrap(),
        b"Check this"
    );
    assert!(dict
        .get(b"NM")
        .unwrap()
        .as_str()
        .unwrap()
        .starts_with(b"pdfeditor:"));
    assert!(dict
        .get_deref(b"AP", &pdf)
        .unwrap()
        .as_dict()
        .unwrap()
        .has(b"N"));
    assert_eq!(
        dict.get(b"F").unwrap().as_i64().unwrap() & 4,
        4,
        "printable"
    );
    let popup = pdf
        .get_dictionary(dict.get(b"Popup").unwrap().as_reference().unwrap())
        .unwrap();
    assert_eq!(popup.get(b"Subtype").unwrap().as_name().unwrap(), b"Popup");
    assert_eq!(popup.get(b"Parent").unwrap().as_reference().unwrap(), *id);
    assert!(!popup.get(b"Open").unwrap().as_bool().unwrap());
    qpdf_ok(&dir.path().join("saved-Text.pdf"));
}

#[test]
fn the_icon_draws_at_the_point_and_nothing_else_changes() {
    let w = worker();
    let (doc, revision) = blank(&w);
    let before = render_page(&w, doc, 0, SCALE);
    w.add_note(doc, 0, revision, note((200.0, 300.0), "x"))
        .unwrap();
    let after = render_page(&w, doc, 0, SCALE);
    let icon = rect(200.0, 300.0, 20.0, 20.0);
    assert_same_outside(&before, &after, SCALE, &[icon], 2.0);
    assert_ne!(
        pixel_at(&after, SCALE, 210.0, 310.0),
        [255, 255, 255],
        "the icon body is not page white"
    );
}

#[test]
fn a_note_survives_undo_redo_and_save_and_reopen() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = blank(&w);
    let added = w
        .add_note(doc, 0, revision, note((50.0, 60.0), "Привет"))
        .unwrap();
    let listed = w.list_annotations(doc, 0, added.info.revision).unwrap();
    assert_eq!(
        (
            listed[0].subtype.as_str(),
            listed[0].contents.as_str(),
            listed[0].editable
        ),
        ("Text", "Привет", true)
    );
    let undone = w.undo(doc).unwrap();
    assert!(w
        .list_annotations(doc, 0, undone.revision)
        .unwrap()
        .is_empty());
    let redone = w.redo(doc).unwrap();
    assert_eq!(
        w.list_annotations(doc, 0, redone.revision).unwrap().len(),
        1
    );
    let path = dir.path().join("note.pdf");
    w.save_as(doc, path.clone()).unwrap();
    w.close(doc).unwrap();
    let (reopened, rev) = open(&w, path);
    let again = w.list_annotations(reopened, 0, rev).unwrap();
    assert_eq!(
        (again[0].contents.as_str(), again[0].editable),
        ("Привет", true)
    );
}

#[test]
fn contents_may_be_empty_but_not_over_10000_characters() {
    let w = worker();
    let (doc, revision) = blank(&w);
    assert!(matches!(
        w.add_note(doc, 0, revision, note((10.0, 10.0), &"x".repeat(10_001))),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(!w.info(doc).unwrap().dirty);
    w.add_note(doc, 0, revision, note((10.0, 10.0), ""))
        .unwrap();
    let bad = [(f32::NAN, 1.0), (1.0, f32::INFINITY)];
    for point in bad {
        assert!(matches!(
            w.add_note(doc, 0, w.info(doc).unwrap().revision, note(point, "x")),
            Err(CoreError::InvalidRequest(_))
        ));
    }
    assert!(matches!(
        w.add_note(doc, 0, 0, note((1.0, 1.0), "x")),
        Err(CoreError::Stale)
    ));
}

#[test]
fn a_note_near_the_page_edge_stays_on_the_page() {
    let w = worker();
    let (doc, revision) = blank(&w);
    let added = w
        .add_note(doc, 0, revision, note((610.0, 790.0), "edge"))
        .unwrap();
    let r = w.list_annotations(doc, 0, added.info.revision).unwrap()[0].rect;
    assert!(
        r.x + r.w <= 612.5 && r.y + r.h <= 792.5 && r.x >= 0.0 && r.y >= 0.0,
        "{r:?}"
    );
}

#[test]
fn rotated_and_cropbox_pages_keep_the_icon_upright_at_the_point() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    // The icon drawn on an upright page, cropped out at the same displayed position, is the reference.
    let (upright, rev) = open(&w, text_lines_fixture(dir.path(), 0, None));
    w.add_note(upright, 0, rev, note((100.0, 150.0), "x"))
        .unwrap();
    let reference = render_page(&w, upright, 0, SCALE);
    for (rotate, crop) in [
        (90, None),
        (180, None),
        (270, None),
        (0, Some([0, 0, 612, 792])),
    ] {
        let (doc, rev) = open(&w, text_lines_fixture(dir.path(), rotate, crop));
        let outcome = w.add_note(doc, 0, rev, note((100.0, 150.0), "x")).unwrap();
        let listed = w.list_annotations(doc, 0, outcome.info.revision).unwrap();
        let r = listed[0].rect;
        assert!(
            (r.x - 100.0).abs() < 0.1 && (r.y - 150.0).abs() < 0.1 && (r.w - 20.0).abs() < 0.1,
            "rotate {rotate}: {r:?}"
        );
        let image = render_page(&w, doc, 0, SCALE);
        for dy in 0..20 {
            for dx in 0..20 {
                let (x, y) = (100.5 + dx as f32, 150.5 + dy as f32);
                let (a, b) = (
                    pixel_at(&image, SCALE, x, y),
                    pixel_at(&reference, SCALE, x, y),
                );
                assert!(
                    a.iter().zip(b).all(|(m, n)| m.abs_diff(n) <= 12),
                    "rotate {rotate}: icon differs at ({dx},{dy}): {a:?} vs {b:?}"
                );
            }
        }
        w.close(doc).unwrap();
    }
}

#[test]
fn editing_a_note_updates_contents_the_colour_and_moves_the_popup_with_it() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = blank(&w);
    let added = w
        .add_note(doc, 0, revision, note((200.0, 300.0), "old"))
        .unwrap();
    let id = w.list_annotations(doc, 0, added.info.revision).unwrap()[0].id;
    let patch = AnnotationPatch {
        rect: Some(rect(300.0, 400.0, 99.0, 99.0)),
        contents: Some("новый".into()),
        color: Some([120, 200, 255]),
        ..AnnotationPatch::default()
    };
    let outcome = w
        .update_annotation(doc, 0, added.info.revision, id, patch)
        .unwrap();
    let listed = w.list_annotations(doc, 0, outcome.info.revision).unwrap();
    assert_eq!(listed[0].contents, "новый");
    assert_eq!(listed[0].color, Some([120, 200, 255]));
    let r = listed[0].rect;
    assert!(
        (r.x - 300.0).abs() < 0.1
            && (r.y - 400.0).abs() < 0.1
            && (r.w - 20.0).abs() < 0.1
            && (r.h - 20.0).abs() < 0.1,
        "a note only moves: {r:?}"
    );
    let (pdf, popups) = saved_annots(&w, doc, dir.path(), "Popup");
    assert_eq!(popups.len(), 1);
    let pr: Vec<f32> = popups[0]
        .1
        .get(b"Rect")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_float().unwrap())
        .collect();
    assert!(
        pr[0] >= 299.0 && pr[0] < 340.0,
        "the popup moved beside the note: {pr:?}"
    );
    let _ = pdf;
    assert!(matches!(
        w.update_annotation(
            doc,
            0,
            outcome.info.revision,
            id,
            AnnotationPatch {
                font_size: Some(12.0),
                ..AnnotationPatch::default()
            }
        ),
        Err(CoreError::InvalidRequest(_))
    ));
}

#[test]
fn deleting_a_note_removes_its_popup() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = blank(&w);
    let added = w
        .add_note(doc, 0, revision, note((20.0, 20.0), "bye"))
        .unwrap();
    let id = w.list_annotations(doc, 0, added.info.revision).unwrap()[0].id;
    w.delete_annotation(doc, 0, added.info.revision, id)
        .unwrap();
    let (_, popups) = saved_annots(&w, doc, dir.path(), "Popup");
    let (_, texts) = saved_annots(&w, doc, dir.path(), "Text");
    assert!(popups.is_empty() && texts.is_empty());
}

// ---- Task 4: free text ----

use pdf_core::FreeTextSpec;

fn free(r: RectPt, text: &str) -> FreeTextSpec {
    FreeTextSpec {
        rect: r,
        contents: text.into(),
        color: [0, 0, 0],
        font_size: 14.0,
    }
}

fn dark_pixels(image: &image::RgbaImage, r: RectPt) -> usize {
    let mut count = 0;
    for y in (r.y * SCALE) as u32..((r.y + r.h) * SCALE) as u32 {
        for x in (r.x * SCALE) as u32..((r.x + r.w) * SCALE) as u32 {
            let p = image.get_pixel(x, y).0;
            if p[0] < 110 && p[1] < 110 && p[2] < 110 {
                count += 1;
            }
        }
    }
    count
}

#[test]
fn free_text_draws_the_text_inside_its_rect_and_changes_nothing_else() {
    let w = worker();
    let (doc, revision) = blank(&w);
    let before = render_page(&w, doc, 0, SCALE);
    let r = rect(100.0, 100.0, 200.0, 40.0);
    w.add_free_text(doc, 0, revision, free(r, "Hello world"))
        .unwrap();
    let after = render_page(&w, doc, 0, SCALE);
    assert_same_outside(&before, &after, SCALE, &[r], 2.0);
    assert!(
        dark_pixels(&after, r) > 40,
        "the text has dark pixels inside the box"
    );
}

#[test]
fn long_text_wraps_and_is_clipped_to_the_rect() {
    let w = worker();
    let (doc, revision) = blank(&w);
    let before = render_page(&w, doc, 0, SCALE);
    let r = rect(100.0, 100.0, 120.0, 30.0);
    w.add_free_text(
        doc,
        0,
        revision,
        free(r, &"alpha beta gamma delta ".repeat(40)),
    )
    .unwrap();
    let after = render_page(&w, doc, 0, SCALE);
    assert_same_outside(&before, &after, SCALE, &[r], 2.0);
}

#[test]
fn explicit_newlines_make_new_lines() {
    let w = worker();
    let (doc, revision) = blank(&w);
    let r = rect(100.0, 100.0, 300.0, 80.0);
    let one_line = rect(100.0, 100.0 + 24.0, 300.0, 40.0);
    w.add_free_text(doc, 0, revision, free(r, "A B")).unwrap();
    assert_eq!(
        dark_pixels(&render_page(&w, doc, 0, SCALE), one_line),
        0,
        "one line stays at the top"
    );
    let (doc2, revision2) = blank(&w);
    w.add_free_text(doc2, 0, revision2, free(r, "A\nB"))
        .unwrap();
    assert!(
        dark_pixels(&render_page(&w, doc2, 0, SCALE), one_line) > 5,
        "a second line sits below the first"
    );
}

#[test]
fn cyrillic_and_latin_text_render_with_an_embedded_font() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = blank(&w);
    let r = rect(100.0, 100.0, 300.0, 40.0);
    w.add_free_text(doc, 0, revision, free(r, "Привет Hello"))
        .unwrap();
    assert!(dark_pixels(&render_page(&w, doc, 0, SCALE), r) > 60);
    let (pdf, annots) = saved_annots(&w, doc, dir.path(), "FreeText");
    let dict = &annots[0].1;
    assert!(dict.has(b"DA") && dict.get(b"Q").unwrap().as_i64().unwrap() == 0);
    assert!(dict.get(b"Contents").unwrap().as_str().unwrap().len() > 2);
    let ap = pdf
        .get_object(
            dict.get_deref(b"AP", &pdf)
                .unwrap()
                .as_dict()
                .unwrap()
                .get(b"N")
                .unwrap()
                .as_reference()
                .unwrap(),
        )
        .unwrap()
        .as_stream()
        .unwrap();
    let fonts = ap
        .dict
        .get(b"Resources")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"Font")
        .unwrap()
        .as_dict()
        .unwrap();
    let font = pdf
        .get_dictionary(fonts.get(b"F").unwrap().as_reference().unwrap())
        .unwrap();
    assert_eq!(font.get(b"Subtype").unwrap().as_name().unwrap(), b"Type0");
    let descendant = pdf
        .get_dictionary(
            font.get(b"DescendantFonts").unwrap().as_array().unwrap()[0]
                .as_reference()
                .unwrap(),
        )
        .unwrap();
    let descriptor = pdf
        .get_dictionary(
            descendant
                .get(b"FontDescriptor")
                .unwrap()
                .as_reference()
                .unwrap(),
        )
        .unwrap();
    assert!(descriptor.has(b"FontFile2"));
    qpdf_ok(&dir.path().join("saved-FreeText.pdf"));
}

#[test]
fn a_character_the_font_lacks_is_refused_with_a_message_and_nothing_changes() {
    let w = worker();
    let (doc, revision) = blank(&w);
    let result = w.add_free_text(
        doc,
        0,
        revision,
        free(rect(100.0, 100.0, 200.0, 40.0), "ok 中 ok"),
    );
    match result {
        Err(CoreError::InvalidRequest(message)) => assert!(message.contains("中"), "{message}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
    let info = w.info(doc).unwrap();
    assert!(!info.dirty && info.revision == revision);
}

#[test]
fn bad_sizes_empty_text_and_bad_rects_are_refused() {
    let w = worker();
    let (doc, revision) = blank(&w);
    let good = rect(100.0, 100.0, 200.0, 40.0);
    for (what, spec) in [
        (
            "size 5",
            FreeTextSpec {
                font_size: 5.0,
                ..free(good, "x")
            },
        ),
        (
            "size 73",
            FreeTextSpec {
                font_size: 73.0,
                ..free(good, "x")
            },
        ),
        (
            "nan size",
            FreeTextSpec {
                font_size: f32::NAN,
                ..free(good, "x")
            },
        ),
        ("empty", free(good, "")),
        ("blank", free(good, "  \n ")),
        ("long", free(good, &"x".repeat(10_001))),
        ("off page", free(rect(600.0, 100.0, 200.0, 40.0), "x")),
        ("thin", free(rect(100.0, 100.0, 0.2, 40.0), "x")),
    ] {
        assert!(
            matches!(
                w.add_free_text(doc, 0, revision, spec),
                Err(CoreError::InvalidRequest(_))
            ),
            "{what}"
        );
    }
    assert!(matches!(
        w.add_free_text(doc, 0, revision + 1, free(good, "x")),
        Err(CoreError::Stale)
    ));
    assert!(!w.info(doc).unwrap().dirty);
}

#[test]
fn editing_contents_colour_size_and_rect_rebuilds_the_appearance_under_one_undo_step() {
    let w = worker();
    let (doc, revision) = blank(&w);
    let r = rect(100.0, 100.0, 200.0, 40.0);
    let added = w.add_free_text(doc, 0, revision, free(r, "first")).unwrap();
    let id = w.list_annotations(doc, 0, added.info.revision).unwrap()[0].id;
    let before = render_page(&w, doc, 0, SCALE);
    let target = rect(150.0, 300.0, 240.0, 60.0);
    let patch = AnnotationPatch {
        rect: Some(target),
        contents: Some("второй текст".into()),
        color: Some([200, 0, 0]),
        font_size: Some(20.0),
        ..AnnotationPatch::default()
    };
    let outcome = w
        .update_annotation(doc, 0, added.info.revision, id, patch)
        .unwrap();
    let after = render_page(&w, doc, 0, SCALE);
    assert_same_outside(&before, &after, SCALE, &[r, target], 2.0);
    assert_eq!(dark_pixels(&after, r), 0, "the old spot is clean");
    let red = (0..(target.w * SCALE) as u32).any(|i| {
        (0..(target.h * SCALE) as u32).any(|j| {
            let p = after
                .get_pixel((target.x * SCALE) as u32 + i, (target.y * SCALE) as u32 + j)
                .0;
            p[0] > 150 && p[1] < 90 && p[2] < 90
        })
    });
    assert!(red, "the text is now red");
    let listed = w.list_annotations(doc, 0, outcome.info.revision).unwrap();
    assert_eq!(
        (listed[0].id, listed[0].contents.as_str(), listed[0].color),
        (id, "второй текст", Some([200, 0, 0]))
    );
    assert!(listed[0].editable);
    let undone = w.undo(doc).unwrap();
    assert_eq!(render_page(&w, doc, 0, SCALE), before);
    assert_eq!(
        w.list_annotations(doc, 0, undone.revision).unwrap()[0].contents,
        "first"
    );
    assert!(matches!(
        w.update_annotation(
            doc,
            0,
            undone.revision,
            id,
            AnnotationPatch {
                contents: Some("".into()),
                ..AnnotationPatch::default()
            }
        ),
        Err(CoreError::InvalidRequest(_))
    ));
}

#[test]
fn rotated_pages_keep_the_text_upright() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let r = rect(300.0, 300.0, 180.0, 40.0);
    let (upright, rev) = open(&w, text_lines_fixture(dir.path(), 0, None));
    w.add_free_text(upright, 0, rev, free(r, "Upright text"))
        .unwrap();
    let reference = render_page(&w, upright, 0, SCALE);
    for rotate in [90, 180, 270] {
        let (doc, rev) = open(&w, text_lines_fixture(dir.path(), rotate, None));
        w.add_free_text(doc, 0, rev, free(r, "Upright text"))
            .unwrap();
        let image = render_page(&w, doc, 0, SCALE);
        let (mut total, mut close) = (0, 0);
        for dy in 0..(r.h * SCALE) as u32 {
            for dx in 0..(r.w * SCALE) as u32 {
                let (x, y) = (r.x + dx as f32 / SCALE, r.y + dy as f32 / SCALE);
                let (a, b) = (
                    pixel_at(&image, SCALE, x, y),
                    pixel_at(&reference, SCALE, x, y),
                );
                total += 1;
                if a.iter().zip(b).all(|(m, n)| m.abs_diff(n) <= 60) {
                    close += 1;
                }
            }
        }
        assert!(
            close as f32 / total as f32 > 0.97,
            "rotate {rotate}: only {close}/{total} pixels match the upright render"
        );
        w.close(doc).unwrap();
    }
}

// ---- Task 5: freehand ink ----

use pdf_core::InkSpec;

fn ink(strokes: Vec<Vec<(f32, f32)>>) -> InkSpec {
    InkSpec {
        strokes,
        color: [220, 0, 0],
        width: 3.0,
    }
}

fn reddish(p: [u8; 3]) -> bool {
    p[0] > 150 && p[1] < 110 && p[2] < 110
}

fn diagonal() -> Vec<(f32, f32)> {
    (0..=20)
        .map(|i| (100.0 + i as f32 * 5.0, 100.0 + i as f32 * 2.5))
        .collect()
}

#[test]
fn ink_draws_only_inside_its_bounds_and_follows_its_points() {
    let w = worker();
    let (doc, revision) = blank(&w);
    let before = render_page(&w, doc, 0, SCALE);
    w.add_ink(doc, 0, revision, ink(vec![diagonal()])).unwrap();
    let after = render_page(&w, doc, 0, SCALE);
    assert_same_outside(
        &before,
        &after,
        SCALE,
        &[rect(100.0, 100.0, 100.0, 50.0)],
        4.0,
    );
    for t in [0.2f32, 0.5, 0.8] {
        let (x, y) = (100.0 + 100.0 * t, 100.0 + 50.0 * t);
        assert!(reddish(pixel_at(&after, SCALE, x, y)), "no ink at t={t}");
    }
    assert!(
        !reddish(pixel_at(&after, SCALE, 100.0, 150.0)),
        "the far corner of the box is empty"
    );
}

#[test]
fn a_single_point_draws_a_dot_and_duplicates_and_empty_strokes_are_dropped() {
    let w = worker();
    let (doc, revision) = blank(&w);
    let spec = InkSpec {
        width: 8.0,
        ..ink(vec![vec![], vec![(150.0, 150.0); 4], vec![]])
    };
    let outcome = w.add_ink(doc, 0, revision, spec).unwrap();
    assert!(reddish(pixel_at(
        &render_page(&w, doc, 0, SCALE),
        SCALE,
        150.0,
        150.0
    )));
    assert_eq!(
        w.list_annotations(doc, 0, outcome.info.revision)
            .unwrap()
            .len(),
        1
    );
    let (doc2, rev2) = blank(&w);
    assert!(matches!(
        w.add_ink(doc2, 0, rev2, ink(vec![vec![], vec![]])),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        w.add_ink(doc2, 0, rev2, ink(vec![])),
        Err(CoreError::InvalidRequest(_))
    ));
}

#[test]
fn bad_points_counts_and_widths_are_refused_unchanged() {
    let w = worker();
    let (doc, revision) = blank(&w);
    let many_points = vec![(10.0, 10.0); 5001];
    let strokes_65 = vec![vec![(10.0, 10.0), (20.0, 20.0)]; 65];
    let total_55k: Vec<Vec<(f32, f32)>> = (0..11)
        .map(|s| {
            (0..5000)
                .map(|i| (10.0 + (i % 50) as f32 + s as f32, 10.0 + (i / 50) as f32))
                .collect()
        })
        .collect();
    for (what, spec) in [
        ("nan", ink(vec![vec![(f32::NAN, 1.0), (2.0, 2.0)]])),
        (
            "infinite",
            ink(vec![vec![(1.0, 1.0), (f32::INFINITY, 2.0)]]),
        ),
        ("off the page", ink(vec![vec![(1.0, 1.0), (9000.0, 2.0)]])),
        ("negative", ink(vec![vec![(-50.0, 1.0), (2.0, 2.0)]])),
        ("5001 points", ink(vec![many_points])),
        ("65 strokes", ink(strokes_65)),
        ("55000 points in total", ink(total_55k)),
        (
            "width 0.4",
            InkSpec {
                width: 0.4,
                ..ink(vec![diagonal()])
            },
        ),
        (
            "width 21",
            InkSpec {
                width: 21.0,
                ..ink(vec![diagonal()])
            },
        ),
        (
            "width nan",
            InkSpec {
                width: f32::NAN,
                ..ink(vec![diagonal()])
            },
        ),
    ] {
        assert!(
            matches!(
                w.add_ink(doc, 0, revision, spec),
                Err(CoreError::InvalidRequest(_))
            ),
            "{what}"
        );
    }
    assert!(matches!(
        w.add_ink(doc, 0, revision + 1, ink(vec![diagonal()])),
        Err(CoreError::Stale)
    ));
    let info = w.info(doc).unwrap();
    assert!(!info.dirty && info.revision == revision);
}

#[test]
fn moving_and_resizing_scale_the_inklist_and_colour_and_width_apply() {
    let w = worker();
    let (doc, revision) = blank(&w);
    let before = render_page(&w, doc, 0, SCALE);
    let added = w.add_ink(doc, 0, revision, ink(vec![diagonal()])).unwrap();
    let listed = w.list_annotations(doc, 0, added.info.revision).unwrap();
    let (id, old) = (listed[0].id, listed[0].rect);
    let target = rect(old.x + 150.0, old.y + 200.0, old.w * 2.0, old.h * 2.0);
    let outcome = w
        .update_annotation(
            doc,
            0,
            added.info.revision,
            id,
            AnnotationPatch {
                rect: Some(target),
                ..AnnotationPatch::default()
            },
        )
        .unwrap();
    let after = render_page(&w, doc, 0, SCALE);
    assert_same_outside(&before, &after, SCALE, &[old, target], 4.0);
    assert!(
        !reddish(pixel_at(&after, SCALE, 150.0, 125.0)),
        "the old spot is clean"
    );
    // The stroke starts near the new box's top-left and ends near its bottom-right (pad scaled with it).
    let (sx, sy) = (target.x + old.w.min(1.0) + 3.5, target.y + 4.5);
    assert!(
        (0..12).any(|i| reddish(pixel_at(
            &after,
            SCALE,
            sx + i as f32 * 0.5,
            sy + i as f32 * 0.25
        ))),
        "start of the moved stroke"
    );
    let recoloured = w
        .update_annotation(
            doc,
            0,
            outcome.info.revision,
            id,
            AnnotationPatch {
                color: Some([0, 0, 200]),
                width: Some(10.0),
                ..AnnotationPatch::default()
            },
        )
        .unwrap();
    let list = w
        .list_annotations(doc, 0, recoloured.info.revision)
        .unwrap();
    assert_eq!((list[0].id, list[0].color), (id, Some([0, 0, 200])));
    assert!(
        list[0].rect.w > target.w,
        "a thicker line grows the box: {:?}",
        list[0].rect
    );
    assert!(matches!(
        w.update_annotation(
            doc,
            0,
            recoloured.info.revision,
            id,
            AnnotationPatch {
                width: Some(0.2),
                ..AnnotationPatch::default()
            }
        ),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        w.update_annotation(
            doc,
            0,
            recoloured.info.revision,
            id,
            AnnotationPatch {
                font_size: Some(12.0),
                ..AnnotationPatch::default()
            }
        ),
        Err(CoreError::InvalidRequest(_))
    ));
}

#[test]
fn rotated_and_cropbox_pages_draw_where_the_points_say() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let stroke: Vec<(f32, f32)> = (0..=10)
        .map(|i| (300.0 + i as f32 * 10.0, 300.0 + i as f32 * 3.0))
        .collect();
    let region = rect(296.0, 296.0, 112.0, 40.0);
    let (upright, rev) = open(&w, text_lines_fixture(dir.path(), 0, None));
    w.add_ink(upright, 0, rev, ink(vec![stroke.clone()]))
        .unwrap();
    let reference = render_page(&w, upright, 0, SCALE);
    for (rotate, crop) in [(90, None), (180, None), (270, None)] {
        let (doc, rev) = open(&w, text_lines_fixture(dir.path(), rotate, crop));
        w.add_ink(doc, 0, rev, ink(vec![stroke.clone()])).unwrap();
        let image = render_page(&w, doc, 0, SCALE);
        let (mut total, mut same) = (0, 0);
        for dy in 0..(region.h * SCALE) as u32 {
            for dx in 0..(region.w * SCALE) as u32 {
                let (x, y) = (region.x + dx as f32 / SCALE, region.y + dy as f32 / SCALE);
                let (a, b) = (
                    pixel_at(&image, SCALE, x, y),
                    pixel_at(&reference, SCALE, x, y),
                );
                total += 1;
                if a.iter().zip(b).all(|(m, n)| m.abs_diff(n) <= 60) {
                    same += 1;
                }
            }
        }
        assert!(
            same as f32 / total as f32 > 0.98,
            "rotate {rotate}: {same}/{total}"
        );
        w.close(doc).unwrap();
    }
}

#[test]
fn one_undo_step_and_survives_save_and_reopen() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = blank(&w);
    let clean = render_page(&w, doc, 0, SCALE);
    let added = w
        .add_ink(
            doc,
            0,
            revision,
            ink(vec![diagonal(), vec![(300.0, 300.0), (320.0, 340.0)]]),
        )
        .unwrap();
    assert!(added.info.can_undo);
    let drawn = render_page(&w, doc, 0, SCALE);
    w.undo(doc).unwrap();
    assert_eq!(render_page(&w, doc, 0, SCALE), clean);
    w.redo(doc).unwrap();
    assert_eq!(render_page(&w, doc, 0, SCALE), drawn);
    let (pdf, inks) = saved_annots(&w, doc, dir.path(), "Ink");
    assert_eq!(inks.len(), 1);
    let lists = inks[0].1.get(b"InkList").unwrap().as_array().unwrap();
    assert_eq!(lists.len(), 2, "two strokes in one annotation");
    assert_eq!(
        inks[0]
            .1
            .get_deref(b"BS", &pdf)
            .unwrap()
            .as_dict()
            .unwrap()
            .get(b"W")
            .unwrap()
            .as_float()
            .unwrap(),
        3.0
    );
    qpdf_ok(&dir.path().join("saved-Ink.pdf"));
    let path = dir.path().join("ink.pdf");
    w.save_as(doc, path.clone()).unwrap();
    w.close(doc).unwrap();
    let (reopened, rev) = open(&w, path);
    assert_eq!(
        w.list_annotations(reopened, 0, rev).unwrap()[0].subtype,
        "Ink"
    );
    assert_eq!(
        render_page(&w, reopened, 0, SCALE).dimensions(),
        drawn.dimensions()
    );
}

#[test]
fn the_listing_reports_free_text_size_and_ink_width() {
    let w = worker();
    let (doc, revision) = blank(&w);
    let a = w
        .add_free_text(doc, 0, revision, free(rect(100.0, 100.0, 200.0, 40.0), "x"))
        .unwrap();
    let b = w
        .add_ink(doc, 0, a.info.revision, ink(vec![diagonal()]))
        .unwrap();
    let c = w
        .add_note(doc, 0, b.info.revision, note((300.0, 300.0), "n"))
        .unwrap();
    let list = w.list_annotations(doc, 0, c.info.revision).unwrap();
    let by = |s: &str| list.iter().find(|a| a.subtype == s).unwrap();
    assert_eq!(by("FreeText").font_size, Some(14.0));
    assert_eq!(by("Ink").line_width, Some(3.0));
    assert_eq!((by("Text").font_size, by("Text").line_width), (None, None));
    let json = serde_json::to_value(by("FreeText")).unwrap();
    assert_eq!(json["fontSize"], 14.0);
    assert!(json["lineWidth"].is_null());
}

#[test]
fn stored_free_text_matches_the_text_that_is_drawn() {
    let w = worker();
    let (doc, revision) = blank(&w);
    let added = w
        .add_free_text(
            doc,
            0,
            revision,
            free(rect(100.0, 100.0, 200.0, 40.0), "a\u{7}b\tc\r\nd"),
        )
        .unwrap();
    let listed = w.list_annotations(doc, 0, added.info.revision).unwrap();
    assert_eq!(listed[0].contents, "ab c\nd");
}
