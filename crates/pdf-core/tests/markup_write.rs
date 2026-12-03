//! Task 2 of the text markup plan: highlight, underline and strikethrough written as one undoable
//! edit, with their own appearance streams.

mod common;

use common::{render_page, text_lines_fixture, worker};
use lopdf::{dictionary, Document, Object, Stream};
use pdf_core::{CoreError, DocId, DocWorker, MarkupKind, MarkupSpec, RectPt};

const SCALE: f32 = 2.0;
const YELLOW: [u8; 3] = [255, 235, 0];

fn open(w: &DocWorker, path: std::path::PathBuf) -> (DocId, u64) {
    let info = w.open(path, None).unwrap();
    (info.id, info.revision)
}

/// "Hello" on the upright fixture page.
fn hello(w: &DocWorker, doc: DocId) -> Vec<RectPt> {
    w.select_text(doc, 0, (74.0, 88.0), (95.0, 88.0))
        .unwrap()
        .rects
}

fn spec(kind: MarkupKind, color: [u8; 3], rects: Vec<RectPt>) -> MarkupSpec {
    MarkupSpec { kind, color, rects }
}

fn px(image: &image::RgbaImage, x: f32, y: f32) -> [u8; 3] {
    let p = image.get_pixel((x * SCALE) as u32, (y * SCALE) as u32).0;
    [p[0], p[1], p[2]]
}

/// Asserts every pixel more than `pad` points outside `region` is the same in both renders.
fn changes_only_inside(
    before: &image::RgbaImage,
    after: &image::RgbaImage,
    region: RectPt,
    pad: f32,
) {
    assert_eq!(before.dimensions(), after.dimensions());
    for (x, y, pixel) in before.enumerate_pixels() {
        let (xpt, ypt) = (x as f32 / SCALE, y as f32 / SCALE);
        let outside = xpt < region.x - pad
            || ypt < region.y - pad
            || xpt > region.x + region.w + pad
            || ypt > region.y + region.h + pad;
        if outside {
            let other = after.get_pixel(x, y);
            assert!(
                pixel.0.iter().zip(other.0).all(|(a, b)| a.abs_diff(b) <= 2),
                "pixel {x},{y} changed outside the markup: {pixel:?} -> {other:?}"
            );
        }
    }
}

fn union(rects: &[RectPt]) -> RectPt {
    let x = rects.iter().map(|r| r.x).fold(f32::MAX, f32::min);
    let y = rects.iter().map(|r| r.y).fold(f32::MAX, f32::min);
    let right = rects.iter().map(|r| r.x + r.w).fold(f32::MIN, f32::max);
    let bottom = rects.iter().map(|r| r.y + r.h).fold(f32::MIN, f32::max);
    RectPt {
        x,
        y,
        w: right - x,
        h: bottom - y,
    }
}

fn is_yellowish(p: [u8; 3]) -> bool {
    p[0] > 200 && p[1] > 190 && p[2] < 140
}

#[test]
fn highlight_changes_only_pixels_inside_its_rects_and_text_stays_dark() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, text_lines_fixture(dir.path(), 0, None));
    let rects = hello(&w, doc);
    let before = render_page(&w, doc, 0, SCALE);
    let outcome = w
        .add_markup(
            doc,
            0,
            revision,
            spec(MarkupKind::Highlight, YELLOW, rects.clone()),
        )
        .unwrap();
    assert_eq!(outcome.info.revision, revision + 1);
    let after = render_page(&w, doc, 0, SCALE);
    let region = union(&rects);
    changes_only_inside(&before, &after, region, 2.0);
    // A page-white pixel inside the rect (its top-left corner) turns yellow...
    assert!(
        is_yellowish(px(&after, region.x + 0.5, region.y + 0.5)),
        "{:?}",
        px(&after, region.x + 0.5, region.y + 0.5)
    );
    // ...and the darkest pixel of the text stays dark (multiply blend, not an opaque fill).
    let darkest = |image: &image::RgbaImage| {
        let mut best = 255u32;
        for y in (region.y * SCALE) as u32..((region.y + region.h) * SCALE) as u32 {
            for x in (region.x * SCALE) as u32..((region.x + region.w) * SCALE) as u32 {
                let p = image.get_pixel(x, y).0;
                best = best.min(u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]));
            }
        }
        best
    };
    assert!(
        darkest(&before) < 150 && darkest(&after) < 200,
        "{} {}",
        darkest(&before),
        darkest(&after)
    );
}

#[test]
fn underline_and_strikeout_draw_a_line_inside_the_rect_bounds() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    for (kind, color, fraction) in [
        (MarkupKind::Underline, [0u8, 0, 255], 0.92f32),
        (MarkupKind::Strikeout, [220u8, 0, 0], 0.55f32),
    ] {
        let (doc, revision) = open(&w, text_lines_fixture(dir.path(), 0, None));
        let rects = hello(&w, doc);
        let before = render_page(&w, doc, 0, SCALE);
        w.add_markup(doc, 0, revision, spec(kind, color, rects.clone()))
            .unwrap();
        let after = render_page(&w, doc, 0, SCALE);
        let region = union(&rects);
        changes_only_inside(&before, &after, region, 2.0);
        let y = region.y + region.h * fraction;
        let hit = (0..region.w as u32 * 2).any(|i| {
            let p = px(&after, region.x + i as f32 / 2.0, y);
            let q = px(&before, region.x + i as f32 / 2.0, y);
            p != q
                && p[0].abs_diff(color[0]) < 90
                && p[1].abs_diff(color[1]) < 90
                && p[2].abs_diff(color[2]) < 90
        });
        assert!(
            hit,
            "{kind:?}: no {color:?} line at {fraction} of the rect height"
        );
        w.close(doc).unwrap();
    }
}

#[test]
fn the_annotation_is_one_undo_step_and_redo_reapplies_it() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, text_lines_fixture(dir.path(), 0, None));
    let before = render_page(&w, doc, 0, SCALE);
    let outcome = w
        .add_markup(
            doc,
            0,
            revision,
            spec(MarkupKind::Highlight, YELLOW, hello(&w, doc)),
        )
        .unwrap();
    assert!(outcome.info.dirty && outcome.info.can_undo && !outcome.info.can_redo);
    let marked = render_page(&w, doc, 0, SCALE);
    assert_ne!(marked, before);
    let undone = w.undo(doc).unwrap();
    assert!(!undone.dirty && !undone.can_undo && undone.can_redo);
    assert_eq!(render_page(&w, doc, 0, SCALE), before);
    let redone = w.redo(doc).unwrap();
    assert!(redone.dirty && redone.can_undo && !redone.can_redo);
    assert_eq!(render_page(&w, doc, 0, SCALE), marked);
}

#[test]
fn a_stale_revision_is_refused_and_changes_nothing() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, text_lines_fixture(dir.path(), 0, None));
    let rects = hello(&w, doc);
    let before = render_page(&w, doc, 0, SCALE);
    assert!(matches!(
        w.add_markup(
            doc,
            0,
            revision + 1,
            spec(MarkupKind::Highlight, YELLOW, rects)
        ),
        Err(CoreError::Stale)
    ));
    let info = w.info(doc).unwrap();
    assert!(!info.dirty && !info.can_undo);
    assert_eq!(render_page(&w, doc, 0, SCALE), before);
}

#[test]
fn rects_outside_the_page_or_nan_or_empty_are_refused_unchanged() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, text_lines_fixture(dir.path(), 0, None));
    let good = RectPt {
        x: 72.0,
        y: 80.0,
        w: 30.0,
        h: 12.0,
    };
    let many = vec![good; 501];
    for (what, rects) in [
        ("empty", vec![]),
        (
            "off the page",
            vec![RectPt {
                x: 700.0,
                y: 80.0,
                w: 30.0,
                h: 12.0,
            }],
        ),
        (
            "negative",
            vec![RectPt {
                x: -50.0,
                y: 80.0,
                w: 30.0,
                h: 12.0,
            }],
        ),
        (
            "NaN",
            vec![RectPt {
                x: f32::NAN,
                y: 80.0,
                w: 30.0,
                h: 12.0,
            }],
        ),
        (
            "zero width",
            vec![RectPt {
                x: 72.0,
                y: 80.0,
                w: 0.0,
                h: 12.0,
            }],
        ),
        (
            "one bad among good",
            vec![
                good,
                RectPt {
                    x: 72.0,
                    y: 9999.0,
                    w: 5.0,
                    h: 5.0,
                },
            ],
        ),
        ("too many", many),
    ] {
        assert!(
            matches!(
                w.add_markup(doc, 0, revision, spec(MarkupKind::Highlight, YELLOW, rects)),
                Err(CoreError::InvalidRequest(_))
            ),
            "{what}"
        );
    }
    let info = w.info(doc).unwrap();
    assert!(!info.dirty && !info.can_undo && info.revision == revision);
    assert!(matches!(
        w.add_markup(
            doc,
            7,
            revision,
            spec(MarkupKind::Highlight, YELLOW, vec![good])
        ),
        Err(CoreError::PageOutOfRange { .. })
    ));
}

#[test]
fn rotated_and_cropbox_pages_place_the_markup_on_the_displayed_text() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    for (rotate, crop, from, to) in [
        (90, None, (704.0, 75.0), (704.0, 95.0)),
        (0, Some([50, 50, 562, 742]), (24.0, 39.0), (45.0, 39.0)),
    ] {
        let (doc, revision) = open(&w, text_lines_fixture(dir.path(), rotate, crop));
        let rects = w.select_text(doc, 0, from, to).unwrap().rects;
        assert!(!rects.is_empty());
        let before = render_page(&w, doc, 0, SCALE);
        w.add_markup(
            doc,
            0,
            revision,
            spec(MarkupKind::Highlight, YELLOW, rects.clone()),
        )
        .unwrap();
        let after = render_page(&w, doc, 0, SCALE);
        let region = union(&rects);
        changes_only_inside(&before, &after, region, 2.0);
        assert!(
            is_yellowish(px(&after, region.x + 0.5, region.y + 0.5)),
            "rotate {rotate}"
        );
        w.close(doc).unwrap();
    }
}

// ---- saved-file checks ----

/// Two pages sharing one indirect `/Annots` array that holds a `Stamp` annotation with its own `/AP`.
fn shared_annots_fixture(dir: &std::path::Path) -> std::path::PathBuf {
    let mut pdf = Document::with_version("1.7");
    let pages = pdf.new_object_id();
    let font = pdf.add_object(
        dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" },
    );
    let appearance = pdf.add_object(Stream::new(
        dictionary! { "Type" => "XObject", "Subtype" => "Form",
        "BBox" => vec![0.into(), 0.into(), 40.into(), 20.into()] },
        b"0 0 1 rg 0 0 40 20 re f".to_vec(),
    ));
    let stamp = pdf.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Stamp", "F" => 4,
        "Rect" => vec![300.into(), 300.into(), 340.into(), 320.into()],
        "AP" => dictionary! { "N" => appearance },
    });
    let shared = pdf.add_object(Object::Array(vec![Object::Reference(stamp)]));
    let mut kids = Vec::new();
    for _ in 0..2 {
        let contents = pdf.add_object(Stream::new(
            dictionary! {},
            b"BT /F 12 Tf 72 700 Td (Hello world) Tj ET".to_vec(),
        ));
        kids.push(Object::Reference(pdf.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F" => font } },
            "Contents" => contents, "Annots" => shared,
        })));
    }
    pdf.set_object(
        pages,
        dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 2 },
    );
    let root = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    pdf.trailer.set("Root", root);
    let path = dir.join("shared.pdf");
    pdf.save(&path).unwrap();
    path
}

fn annots_of(doc: &Document, page: usize) -> Vec<lopdf::Dictionary> {
    let id = *doc.get_pages().values().nth(page).unwrap();
    let page = doc.get_dictionary(id).unwrap();
    let Ok(array) = page.get_deref(b"Annots", doc).and_then(Object::as_array) else {
        return Vec::new();
    };
    array
        .iter()
        .filter_map(|entry| doc.dereference(entry).ok()?.1.as_dict().ok().cloned())
        .collect()
}

#[test]
fn existing_annots_arrays_shared_or_indirect_keep_their_entries() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, shared_annots_fixture(dir.path()));
    let rects = hello(&w, doc);
    w.add_markup(doc, 0, revision, spec(MarkupKind::Highlight, YELLOW, rects))
        .unwrap();
    let saved = dir.path().join("saved.pdf");
    w.save_as(doc, saved.clone()).unwrap();
    let written = Document::load(&saved).unwrap();
    let first = annots_of(&written, 0);
    let second = annots_of(&written, 1);
    let subtypes = |list: &[lopdf::Dictionary]| -> Vec<String> {
        list.iter()
            .map(|d| {
                String::from_utf8_lossy(d.get(b"Subtype").and_then(Object::as_name).unwrap())
                    .into_owned()
            })
            .collect()
    };
    assert_eq!(subtypes(&first), ["Stamp", "Highlight"]);
    assert_eq!(
        subtypes(&second),
        ["Stamp"],
        "the other page shares the old array and keeps it"
    );
    assert!(first[0].has(b"AP") && first[1].has(b"AP"));
}

fn saved_highlight() -> (tempfile::TempDir, std::path::PathBuf) {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, text_lines_fixture(dir.path(), 0, None));
    w.add_markup(
        doc,
        0,
        revision,
        spec(MarkupKind::Highlight, YELLOW, hello(&w, doc)),
    )
    .unwrap();
    let saved = dir.path().join("marked.pdf");
    w.save_as(doc, saved.clone()).unwrap();
    w.close(doc).unwrap();
    (dir, saved)
}

#[test]
fn the_saved_file_passes_qpdf_check_when_qpdf_is_installed() {
    let (_dir, saved) = saved_highlight();
    let Ok(output) = std::process::Command::new("qpdf")
        .arg("--check")
        .arg(&saved)
        .output()
    else {
        return;
    };
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn the_annotation_still_draws_when_c_and_quadpoints_are_removed() {
    let w = worker();
    let (dir, saved) = saved_highlight();
    let mut pdf = Document::load(&saved).unwrap();
    let id = *pdf.get_pages().values().next().unwrap();
    let annot = pdf
        .get_dictionary(id)
        .unwrap()
        .get_deref(b"Annots", &pdf)
        .unwrap()
        .as_array()
        .unwrap()[0]
        .as_reference()
        .unwrap();
    let dict = pdf.get_dictionary_mut(annot).unwrap();
    assert!(dict.has(b"C") && dict.has(b"QuadPoints"));
    dict.remove(b"C");
    dict.remove(b"QuadPoints");
    let stripped = dir.path().join("stripped.pdf");
    pdf.save(&stripped).unwrap();
    let (doc, _) = open(&w, stripped);
    let image = render_page(&w, doc, 0, SCALE);
    // "Hello" begins at displayed x=72 on the line whose box top is near y=83.
    let found = (0..30).any(|i| is_yellowish(px(&image, 72.5 + i as f32, 84.0)));
    assert!(found, "the appearance stream alone must draw the highlight");
}

#[test]
fn no_need_appearances_is_set() {
    let (_dir, saved) = saved_highlight();
    let pdf = Document::load(&saved).unwrap();
    let catalog = pdf.catalog().unwrap();
    if let Ok(form) = catalog
        .get_deref(b"AcroForm", &pdf)
        .and_then(Object::as_dict)
    {
        assert!(!form.has(b"NeedAppearances"));
    }
}

// ---- Task 4: deleting annotations ----

/// Two pages; page 1 holds a note with a popup and a reply to it, a stamp and a link; page 2 holds
/// one text annotation of its own. Returns the path and the object numbers (note, popup, reply,
/// stamp, link, other).
fn deletable_fixture(dir: &std::path::Path) -> (std::path::PathBuf, [u32; 6]) {
    let mut pdf = Document::with_version("1.7");
    let pages = pdf.new_object_id();
    let rect = |v: [i64; 4]| Object::Array(v.iter().map(|n| Object::Integer(*n)).collect());
    let popup = pdf.new_object_id();
    let note = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Text",
        "Rect" => rect([100, 600, 120, 620]), "Popup" => popup, "Contents" => Object::string_literal("n") });
    pdf.set_object(
        popup,
        dictionary! { "Type" => "Annot", "Subtype" => "Popup",
        "Rect" => rect([200, 600, 300, 700]), "Parent" => note },
    );
    let reply = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Text",
        "Rect" => rect([100, 560, 120, 580]), "IRT" => note, "Contents" => Object::string_literal("r") });
    let stamp = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Stamp",
    "Rect" => rect([300, 300, 340, 320]) });
    let link = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Link",
    "Rect" => rect([10, 10, 50, 30]) });
    let other = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Text",
    "Rect" => rect([400, 400, 420, 420]) });
    let mut kids = Vec::new();
    for annots in [vec![note, popup, reply, stamp, link], vec![other]] {
        let contents = pdf.add_object(Stream::new(dictionary! {}, b"0 0 m".to_vec()));
        kids.push(Object::Reference(pdf.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! {}, "Contents" => contents,
            "Annots" => annots.into_iter().map(Object::Reference).collect::<Vec<_>>(),
        })));
    }
    pdf.set_object(
        pages,
        dictionary! { "Type" => "Pages", "Kids" => kids, "Count" => 2 },
    );
    let root = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
    pdf.trailer.set("Root", root);
    let path = dir.join("deletable.pdf");
    pdf.save(&path).unwrap();
    let n = |id: (u32, u16)| id.0;
    (
        path,
        [n(note), n(popup), n(reply), n(stamp), n(link), n(other)],
    )
}

#[test]
fn deleting_removes_only_that_annotation_and_its_popup_and_replies() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (path, [note, popup, reply, stamp, link, other]) = deletable_fixture(dir.path());
    let (doc, revision) = open(&w, path);
    let outcome = w.delete_annotation(doc, 0, revision, note).unwrap();
    assert_eq!(outcome.info.revision, revision + 1);
    let saved = dir.path().join("after.pdf");
    w.save_as(doc, saved.clone()).unwrap();
    let written = Document::load(&saved).unwrap();
    let subtypes = |page: usize| -> Vec<String> {
        annots_of(&written, page)
            .iter()
            .map(|d| {
                String::from_utf8_lossy(d.get(b"Subtype").and_then(Object::as_name).unwrap())
                    .into_owned()
            })
            .collect()
    };
    assert_eq!(subtypes(0), ["Stamp", "Link"]);
    assert_eq!(
        subtypes(1),
        ["Text"],
        "the other page keeps its own annotation"
    );
    for gone in [note, popup, reply] {
        assert!(
            written.get_object((gone, 0)).is_err(),
            "object {gone} should be dropped"
        );
    }
    let _ = (stamp, link, other);
}

#[test]
fn delete_is_one_undo_step_restoring_the_render() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, text_lines_fixture(dir.path(), 0, None));
    let clean = render_page(&w, doc, 0, SCALE);
    let added = w
        .add_markup(
            doc,
            0,
            revision,
            spec(MarkupKind::Highlight, YELLOW, hello(&w, doc)),
        )
        .unwrap();
    let marked = render_page(&w, doc, 0, SCALE);
    let id = w.list_annotations(doc, 0, added.info.revision).unwrap()[0].id;
    let removed = w
        .delete_annotation(doc, 0, added.info.revision, id)
        .unwrap();
    assert!(removed.info.can_undo);
    assert_eq!(render_page(&w, doc, 0, SCALE), clean);
    assert!(w
        .list_annotations(doc, 0, removed.info.revision)
        .unwrap()
        .is_empty());
    w.undo(doc).unwrap();
    assert_eq!(render_page(&w, doc, 0, SCALE), marked);
    w.redo(doc).unwrap();
    assert_eq!(render_page(&w, doc, 0, SCALE), clean);
}

#[test]
fn an_id_not_in_this_pages_annots_is_refused_unchanged() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (path, [_note, _popup, _reply, _stamp, _link, other]) = deletable_fixture(dir.path());
    let (doc, revision) = open(&w, path);
    for (what, id) in [
        ("another page's annotation", other),
        ("no such object", 99_999),
        ("zero", 0),
    ] {
        assert!(
            matches!(
                w.delete_annotation(doc, 0, revision, id),
                Err(CoreError::InvalidRequest(_))
            ),
            "{what}"
        );
    }
    assert!(matches!(
        w.delete_annotation(doc, 0, revision + 1, other),
        Err(CoreError::Stale)
    ));
    let info = w.info(doc).unwrap();
    assert!(!info.dirty && !info.can_undo && info.revision == revision);
}

#[test]
fn deleting_from_a_shared_annots_array_leaves_other_pages_unchanged() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, shared_annots_fixture(dir.path()));
    let id = w.list_annotations(doc, 0, revision).unwrap()[0].id;
    w.delete_annotation(doc, 0, revision, id).unwrap();
    let saved = dir.path().join("saved.pdf");
    w.save_as(doc, saved.clone()).unwrap();
    let written = Document::load(&saved).unwrap();
    assert!(annots_of(&written, 0).is_empty());
    assert_eq!(
        annots_of(&written, 1).len(),
        1,
        "page 2 still has the shared stamp"
    );
}

#[test]
fn deleting_a_link_or_popup_is_refused() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (path, [_note, popup, _reply, _stamp, link, _other]) = deletable_fixture(dir.path());
    let (doc, revision) = open(&w, path);
    for id in [link, popup] {
        assert!(matches!(
            w.delete_annotation(doc, 0, revision, id),
            Err(CoreError::InvalidRequest(_))
        ));
    }
    assert!(!w.info(doc).unwrap().dirty);
}

// ---- review follow-ups: hostile pages, UserUnit, gaps between lines ----

#[test]
fn add_and_delete_refuse_hostile_annots_and_never_panic() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    type Make = fn(&mut Document) -> Object;
    let cases: Vec<(&str, Make)> = vec![
        ("an integer", |_| Object::Integer(5)),
        ("a dictionary reference", |pdf| {
            Object::Reference(pdf.add_object(dictionary! { "Type" => "Annot" }))
        }),
        ("10001 entries", |pdf| {
            let one = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Square",
            "Rect" => vec![10.into(), 10.into(), 20.into(), 20.into()] });
            Object::Array(vec![Object::Reference(one); 10_001])
        }),
        ("a reply cycle", |pdf| {
            let a = pdf.new_object_id();
            let b = pdf.new_object_id();
            let rect = || {
                vec![
                    Object::Integer(10),
                    Object::Integer(10),
                    Object::Integer(20),
                    Object::Integer(20),
                ]
            };
            pdf.set_object(a, dictionary! { "Type" => "Annot", "Subtype" => "Text", "Rect" => rect(), "IRT" => b, "Popup" => b });
            pdf.set_object(b, dictionary! { "Type" => "Annot", "Subtype" => "Text", "Rect" => rect(), "IRT" => a, "Popup" => a });
            Object::Array(vec![Object::Reference(a), Object::Reference(b)])
        }),
    ];
    for (what, make) in cases {
        let (doc, revision) = open(
            &w,
            common::page_with_annots(dir.path(), "hostile.pdf", make),
        );
        let rects = hello(&w, doc);
        let added = w.add_markup(doc, 0, revision, spec(MarkupKind::Highlight, YELLOW, rects));
        let listed = w.list_annotations(doc, 0, revision).unwrap_or_default();
        let deleted = listed
            .first()
            .map(|a| w.delete_annotation(doc, 0, revision, a.id));
        // Either outcome is acceptable, a panic or a hung worker is not; the document stays usable.
        assert!(
            w.info(doc).is_ok(),
            "{what}: worker unusable after {added:?} / {deleted:?}"
        );
        if what == "10001 entries" || what == "a dictionary reference" {
            assert!(added.is_err(), "{what}: should refuse, got {added:?}");
        }
        w.close(doc).unwrap();
    }
}

/// Upright letter page drawn at UserUnit 2: every displayed point is twice the user-space one.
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
fn a_user_unit_page_places_the_markup_on_the_text_it_selected() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, user_unit_fixture(dir.path()));
    let size = w.info(doc).unwrap().pages[0].clone();
    let scale = size.width_pt / 612.0;
    let (from, to) = ((74.0 * scale, 88.0 * scale), (95.0 * scale, 88.0 * scale));
    let rects = w.select_text(doc, 0, from, to).unwrap().rects;
    assert!(
        !rects.is_empty(),
        "the drag on the text found nothing at UserUnit scale {scale}"
    );
    let before = render_page(&w, doc, 0, SCALE);
    w.add_markup(
        doc,
        0,
        revision,
        spec(MarkupKind::Highlight, YELLOW, rects.clone()),
    )
    .unwrap();
    let after = render_page(&w, doc, 0, SCALE);
    let region = union(&rects);
    changes_only_inside(&before, &after, region, 2.0);
    assert!(is_yellowish(px(&after, region.x + 0.5, region.y + 0.5)));
}

#[test]
fn a_two_line_highlight_leaves_the_gap_between_the_lines_untouched() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, text_lines_fixture(dir.path(), 0, None));
    let rects = w
        .select_text(doc, 0, (74.0, 88.0), (95.0, 108.0))
        .unwrap()
        .rects;
    assert_eq!(rects.len(), 2);
    let before = render_page(&w, doc, 0, SCALE);
    w.add_markup(
        doc,
        0,
        revision,
        spec(MarkupKind::Highlight, YELLOW, rects.clone()),
    )
    .unwrap();
    let after = render_page(&w, doc, 0, SCALE);
    // The strip between the two line boxes, away from their padding, is unchanged.
    let (top, bottom) = (rects[0].y + rects[0].h, rects[1].y);
    if bottom - top > 4.0 {
        let y = (top + bottom) / 2.0;
        for i in 0..40 {
            let x = rects[0].x + i as f32;
            assert_eq!(px(&before, x, y), px(&after, x, y), "gap pixel at x={x}");
        }
    }
}
