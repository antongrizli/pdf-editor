//! Tasks 2-4 of the 3c plan: filling form fields.

mod common;

use common::{assert_same_outside, form_pdf, pixel_at, render_page, worker, FormParts};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};
use pdf_core::{CoreError, DocId, DocWorker, FieldPatch, FieldValue, RectPt};

const SCALE: f32 = 2.0;

fn open(w: &DocWorker, path: std::path::PathBuf) -> (DocId, u64) {
    let info = w.open(path, None).unwrap();
    (info.id, info.revision)
}

fn rect(v: [i64; 4]) -> Object {
    Object::Array(v.iter().map(|n| Object::Integer(*n)).collect())
}

fn s(text: &str) -> Object {
    Object::string_literal(text)
}

fn widget(pdf: &mut Document, ft: &str, t: &str, r: [i64; 4], extra: Dictionary) -> ObjectId {
    let mut d = dictionary! { "Type" => "Annot", "Subtype" => "Widget", "FT" => ft, "T" => s(t),
    "Rect" => rect(r), "F" => 4, "DA" => s("/Helv 12 Tf 0 g") };
    for (k, v) in extra.iter() {
        d.set(k.clone(), v.clone());
    }
    pdf.add_object(d)
}

fn single(
    dir: &std::path::Path,
    name: &str,
    ft: &str,
    r: [i64; 4],
    extra: Dictionary,
) -> std::path::PathBuf {
    form_pdf(dir, name, 1, move |pdf| {
        let w = widget(pdf, ft, "f", r, extra);
        FormParts {
            fields: vec![w],
            annots: vec![vec![w]],
            acroform: Dictionary::new(),
            page: Dictionary::new(),
        }
    })
}

fn text(t: &str) -> FieldValue {
    FieldValue::Text { text: t.into() }
}

fn fill(
    w: &DocWorker,
    doc: DocId,
    revision: u64,
    field: u32,
    value: FieldValue,
) -> Result<pdf_core::TextEditOutcome, CoreError> {
    w.set_field_value(doc, 0, revision, FieldPatch { field, value })
}

fn first(w: &DocWorker, doc: DocId, revision: u64) -> pdf_core::FormFieldInfo {
    w.list_form_fields(doc, 0, revision).unwrap().remove(0)
}

fn dark(image: &image::RgbaImage, r: RectPt) -> usize {
    let mut n = 0;
    for y in (r.y * SCALE) as u32..((r.y + r.h) * SCALE) as u32 {
        for x in (r.x * SCALE) as u32..((r.x + r.w) * SCALE) as u32 {
            let p = image.get_pixel(x, y).0;
            if p[0] < 110 && p[1] < 110 && p[2] < 110 {
                n += 1;
            }
        }
    }
    n
}

fn widget_dict(pdf: &Document, subtype_field: &str) -> Dictionary {
    pdf.objects
        .values()
        .filter_map(|o| o.as_dict().ok())
        .find(|d| d.get(b"T").ok().and_then(|t| t.as_str().ok()) == Some(subtype_field.as_bytes()))
        .unwrap()
        .clone()
}

fn saved(w: &DocWorker, doc: DocId, dir: &std::path::Path, name: &str) -> Document {
    let path = dir.join(name);
    w.save_as(doc, path.clone()).unwrap();
    Document::load(&path).unwrap()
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

// ---- Task 2: text fields ----

#[test]
fn a_text_value_is_written_as_a_text_string_with_a_new_appearance() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(
        &w,
        single(
            dir.path(),
            "t.pdf",
            "Tx",
            [100, 600, 300, 624],
            Dictionary::new(),
        ),
    );
    let field = first(&w, doc, revision);
    let before = render_page(&w, doc, 0, SCALE);
    let outcome = fill(&w, doc, revision, field.field, text("Hello")).unwrap();
    assert_eq!(outcome.info.revision, revision + 1);
    let after = render_page(&w, doc, 0, SCALE);
    assert_same_outside(&before, &after, SCALE, &[field.rect], 2.0);
    assert!(
        dark(&after, field.rect) > 20,
        "the text is drawn inside the widget"
    );
    assert_eq!(first(&w, doc, outcome.info.revision).value, text("Hello"));
    let pdf = saved(&w, doc, dir.path(), "out.pdf");
    let dict = widget_dict(&pdf, "f");
    assert_eq!(dict.get(b"V").unwrap().as_str().unwrap(), b"Hello");
    assert!(dict
        .get_deref(b"AP", &pdf)
        .unwrap()
        .as_dict()
        .unwrap()
        .has(b"N"));
    qpdf_ok(&dir.path().join("out.pdf"));
    let form = pdf
        .catalog()
        .unwrap()
        .get_deref(b"AcroForm", &pdf)
        .unwrap()
        .as_dict()
        .unwrap();
    assert!(!form.has(b"NeedAppearances"));
}

#[test]
fn cyrillic_and_latin_text_use_an_embedded_font() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(
        &w,
        single(
            dir.path(),
            "t.pdf",
            "Tx",
            [100, 600, 300, 624],
            Dictionary::new(),
        ),
    );
    let field = first(&w, doc, revision);
    let outcome = fill(&w, doc, revision, field.field, text("Привет Hello")).unwrap();
    assert!(dark(&render_page(&w, doc, 0, SCALE), field.rect) > 40);
    assert_eq!(
        first(&w, doc, outcome.info.revision).value,
        text("Привет Hello")
    );
    let pdf = saved(&w, doc, dir.path(), "out.pdf");
    let dict = widget_dict(&pdf, "f");
    let n = dict
        .get_deref(b"AP", &pdf)
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"N")
        .unwrap()
        .as_reference()
        .unwrap();
    let ap = pdf.get_object(n).unwrap().as_stream().unwrap();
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
}

#[test]
fn a_character_the_font_lacks_is_refused_naming_it() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(
        &w,
        single(
            dir.path(),
            "t.pdf",
            "Tx",
            [100, 600, 300, 624],
            Dictionary::new(),
        ),
    );
    let field = first(&w, doc, revision);
    match fill(&w, doc, revision, field.field, text("ok 中")) {
        Err(CoreError::InvalidRequest(m)) => assert!(m.contains('中'), "{m}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
    let info = w.info(doc).unwrap();
    assert!(!info.dirty && info.revision == revision);
}

#[test]
fn max_len_and_the_10000_character_limit_are_enforced_unchanged() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(
        &w,
        single(
            dir.path(),
            "t.pdf",
            "Tx",
            [100, 600, 300, 624],
            dictionary! { "MaxLen" => 5 },
        ),
    );
    let field = first(&w, doc, revision);
    assert!(matches!(
        fill(&w, doc, revision, field.field, text("toolong")),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(!w.info(doc).unwrap().dirty);
    fill(&w, doc, revision, field.field, text("fives")).unwrap();
    let (doc2, rev2) = open(
        &w,
        single(
            dir.path(),
            "t2.pdf",
            "Tx",
            [100, 600, 300, 624],
            Dictionary::new(),
        ),
    );
    let f2 = first(&w, doc2, rev2);
    assert!(matches!(
        fill(&w, doc2, rev2, f2.field, text(&"x".repeat(10_001))),
        Err(CoreError::InvalidRequest(_))
    ));
}

#[test]
fn read_only_signature_and_push_button_fields_are_refused() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    for (what, ft, extra) in [
        ("read only", "Tx", dictionary! { "Ff" => 1 }),
        ("signature", "Sig", Dictionary::new()),
        ("push button", "Btn", dictionary! { "Ff" => 1 << 16 }),
    ] {
        let (doc, revision) = open(
            &w,
            single(dir.path(), "r.pdf", ft, [100, 600, 300, 624], extra),
        );
        let field = first(&w, doc, revision);
        assert!(
            matches!(
                fill(&w, doc, revision, field.field, text("x")),
                Err(CoreError::InvalidRequest(_))
            ),
            "{what}"
        );
        assert!(!w.info(doc).unwrap().dirty, "{what}");
        w.close(doc).unwrap();
    }
}

#[test]
fn multiline_text_wraps_inside_the_widget_and_is_clipped() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(
        &w,
        single(
            dir.path(),
            "m.pdf",
            "Tx",
            [100, 600, 250, 660],
            dictionary! { "Ff" => 1 << 12 },
        ),
    );
    let field = first(&w, doc, revision);
    let before = render_page(&w, doc, 0, SCALE);
    fill(
        &w,
        doc,
        revision,
        field.field,
        text(&"alpha beta gamma delta ".repeat(30)),
    )
    .unwrap();
    let after = render_page(&w, doc, 0, SCALE);
    assert_same_outside(&before, &after, SCALE, &[field.rect], 2.0);
    let lower = RectPt {
        y: field.rect.y + field.rect.h * 0.6,
        h: field.rect.h * 0.35,
        ..field.rect
    };
    assert!(
        dark(&after, lower) > 20,
        "wrapped lines reach the lower part of the box"
    );
}

#[test]
fn comb_fields_draw_one_character_per_cell() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(
        &w,
        single(
            dir.path(),
            "c.pdf",
            "Tx",
            [100, 600, 260, 624],
            dictionary! { "Ff" => 1 << 24, "MaxLen" => 8 },
        ),
    );
    let field = first(&w, doc, revision);
    fill(&w, doc, revision, field.field, text("ABC")).unwrap();
    let image = render_page(&w, doc, 0, SCALE);
    let cell = field.rect.w / 8.0;
    let cell_rect = |i: usize| RectPt {
        x: field.rect.x + cell * i as f32 + 1.0,
        y: field.rect.y,
        w: cell - 2.0,
        h: field.rect.h,
    };
    for i in 0..3 {
        assert!(dark(&image, cell_rect(i)) > 5, "cell {i} has a character");
    }
    assert_eq!(dark(&image, cell_rect(5)), 0, "cell 5 is empty");
}

#[test]
fn q_alignment_moves_the_text() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let mut spans = Vec::new();
    for q in [0, 1, 2] {
        let (doc, revision) = open(
            &w,
            single(
                dir.path(),
                "q.pdf",
                "Tx",
                [100, 600, 400, 624],
                dictionary! { "Q" => q },
            ),
        );
        let field = first(&w, doc, revision);
        fill(&w, doc, revision, field.field, text("Hi")).unwrap();
        let image = render_page(&w, doc, 0, SCALE);
        let third = field.rect.w / 3.0;
        let part = |i: usize| RectPt {
            x: field.rect.x + third * i as f32,
            w: third,
            ..field.rect
        };
        spans.push([
            dark(&image, part(0)),
            dark(&image, part(1)),
            dark(&image, part(2)),
        ]);
        w.close(doc).unwrap();
    }
    assert!(spans[0][0] > 5 && spans[0][2] == 0, "left: {:?}", spans[0]);
    assert!(
        spans[1][1] > 5 && spans[1][0] == 0 && spans[1][2] == 0,
        "centre: {:?}",
        spans[1]
    );
    assert!(spans[2][2] > 5 && spans[2][0] == 0, "right: {:?}", spans[2]);
}

#[test]
fn a_password_field_draws_dots_but_stores_the_text() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(
        &w,
        single(
            dir.path(),
            "p.pdf",
            "Tx",
            [100, 600, 300, 624],
            dictionary! { "Ff" => 1 << 13 },
        ),
    );
    let field = first(&w, doc, revision);
    let outcome = fill(&w, doc, revision, field.field, text("secret")).unwrap();
    assert!(dark(&render_page(&w, doc, 0, SCALE), field.rect) > 10);
    assert_eq!(first(&w, doc, outcome.info.revision).value, text("secret"));
    let pdf = saved(&w, doc, dir.path(), "out.pdf");
    let dict = widget_dict(&pdf, "f");
    let n = dict
        .get_deref(b"AP", &pdf)
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"N")
        .unwrap()
        .as_reference()
        .unwrap();
    let content = pdf
        .get_object(n)
        .unwrap()
        .as_stream()
        .unwrap()
        .decompressed_content()
        .unwrap();
    assert!(!String::from_utf8_lossy(&content).contains("secret"));
}

#[test]
fn both_widgets_of_a_field_update_together() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let path = form_pdf(dir.path(), "two.pdf", 2, |pdf| {
        let field = pdf.new_object_id();
        let a = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Widget", "Parent" => field, "Rect" => rect([100, 600, 300, 624]) });
        let b = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Widget", "Parent" => field, "Rect" => rect([100, 500, 300, 524]) });
        pdf.set_object(
            field,
            dictionary! { "FT" => "Tx", "T" => s("dup"), "DA" => s("/Helv 12 Tf 0 g"),
            "Kids" => vec![Object::Reference(a), Object::Reference(b)] },
        );
        FormParts {
            fields: vec![field],
            annots: vec![vec![a], vec![b]],
            acroform: Dictionary::new(),
            page: Dictionary::new(),
        }
    });
    let (doc, revision) = open(&w, path);
    let one = w.list_form_fields(doc, 0, revision).unwrap().remove(0);
    let two = w.list_form_fields(doc, 1, revision).unwrap().remove(0);
    let outcome = fill(&w, doc, revision, one.field, text("shared")).unwrap();
    assert!(dark(&render_page(&w, doc, 0, SCALE), one.rect) > 10);
    assert!(
        dark(&render_page(&w, doc, 1, SCALE), two.rect) > 10,
        "the second page's widget shows the value too"
    );
    assert_eq!(
        w.list_form_fields(doc, 1, outcome.info.revision).unwrap()[0].value,
        text("shared")
    );
}

#[test]
fn other_widgets_unknown_keys_and_the_field_setup_are_untouched() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let path = form_pdf(dir.path(), "two.pdf", 1, |pdf| {
        let a = widget(
            pdf,
            "Tx",
            "a",
            [100, 600, 300, 624],
            dictionary! { "PEExtra" => s("keep"), "Q" => 1, "MK" => dictionary! { "BG" => vec![Object::Real(0.9)] } },
        );
        let b = widget(
            pdf,
            "Tx",
            "b",
            [100, 500, 300, 524],
            dictionary! { "V" => s("untouched") },
        );
        FormParts {
            fields: vec![a, b],
            annots: vec![vec![a, b]],
            acroform: Dictionary::new(),
            page: Dictionary::new(),
        }
    });
    let (doc, revision) = open(&w, path);
    let list = w.list_form_fields(doc, 0, revision).unwrap();
    let before = render_page(&w, doc, 0, SCALE);
    let outcome = fill(&w, doc, revision, list[0].field, text("filled")).unwrap();
    let after = render_page(&w, doc, 0, SCALE);
    assert_same_outside(&before, &after, SCALE, &[list[0].rect], 2.0);
    assert_eq!(
        w.list_form_fields(doc, 0, outcome.info.revision).unwrap()[1].value,
        text("untouched")
    );
    let pdf = saved(&w, doc, dir.path(), "out.pdf");
    let a = widget_dict(&pdf, "a");
    assert_eq!(a.get(b"PEExtra").unwrap().as_str().unwrap(), b"keep");
    assert_eq!(a.get(b"Q").unwrap().as_i64().unwrap(), 1);
    assert_eq!(a.get(b"DA").unwrap().as_str().unwrap(), b"/Helv 12 Tf 0 g");
    assert!(a.has(b"MK") && a.has(b"Subtype") && a.has(b"Rect"));
}

#[test]
fn a_background_from_mk_is_kept_in_the_new_appearance() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let extra = dictionary! { "MK" => dictionary! { "BG" => vec![Object::Real(1.0), Object::Real(0.9), Object::Real(0.0)],
    "BC" => vec![Object::Real(0.0)] }, "BS" => dictionary! { "W" => 1 } };
    let (doc, revision) = open(
        &w,
        single(dir.path(), "bg.pdf", "Tx", [100, 600, 300, 624], extra),
    );
    let field = first(&w, doc, revision);
    fill(&w, doc, revision, field.field, text("x")).unwrap();
    let image = render_page(&w, doc, 0, SCALE);
    let p = pixel_at(&image, SCALE, field.rect.x + 40.0, field.rect.y + 4.0);
    assert!(
        p[0] > 200 && p[1] > 180 && p[2] < 80,
        "the yellow background survives: {p:?}"
    );
}

#[test]
fn one_undo_step_restores_the_render_and_the_old_value() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(
        &w,
        single(
            dir.path(),
            "u.pdf",
            "Tx",
            [100, 600, 300, 624],
            dictionary! { "V" => s("old") },
        ),
    );
    let field = first(&w, doc, revision);
    let before = render_page(&w, doc, 0, SCALE);
    let outcome = fill(&w, doc, revision, field.field, text("new")).unwrap();
    assert!(outcome.info.can_undo);
    let undone = w.undo(doc).unwrap();
    assert_eq!(render_page(&w, doc, 0, SCALE), before);
    assert_eq!(first(&w, doc, undone.revision).value, text("old"));
    let redone = w.redo(doc).unwrap();
    assert_eq!(first(&w, doc, redone.revision).value, text("new"));
}

#[test]
fn a_stale_revision_or_unknown_field_is_refused() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(
        &w,
        single(
            dir.path(),
            "s.pdf",
            "Tx",
            [100, 600, 300, 624],
            Dictionary::new(),
        ),
    );
    let field = first(&w, doc, revision);
    assert!(matches!(
        fill(&w, doc, revision + 1, field.field, text("x")),
        Err(CoreError::Stale)
    ));
    assert!(matches!(
        fill(&w, doc, revision, 99_999, text("x")),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        w.set_field_value(
            doc,
            5,
            revision,
            FieldPatch {
                field: field.field,
                value: text("x")
            }
        ),
        Err(CoreError::PageOutOfRange { .. })
    ));
    assert!(matches!(
        fill(
            &w,
            doc,
            revision,
            field.field,
            FieldValue::Checked { on: true }
        ),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(!w.info(doc).unwrap().dirty);
}

#[test]
fn a_rotated_page_keeps_the_text_upright_in_the_widget() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    // Displayed rectangle (300, 300, 180, 24) on a letter page.
    let upright = single(
        dir.path(),
        "up.pdf",
        "Tx",
        [300, 468, 480, 492],
        Dictionary::new(),
    );
    let rotated = form_pdf(dir.path(), "rot.pdf", 1, |pdf| {
        // Rotate 90: displayed (x, y) = user (y, x), so user = [300, 300, 324, 480].
        let w = widget(pdf, "Tx", "f", [300, 300, 324, 480], Dictionary::new());
        let mut page = Dictionary::new();
        page.set("Rotate", 90);
        FormParts {
            fields: vec![w],
            annots: vec![vec![w]],
            acroform: Dictionary::new(),
            page,
        }
    });
    let (a, ra) = open(&w, upright);
    let fa = first(&w, a, ra);
    fill(&w, a, ra, fa.field, text("Upright text")).unwrap();
    let reference = render_page(&w, a, 0, SCALE);
    let (b, rb) = open(&w, rotated);
    let fb = first(&w, b, rb);
    assert!(
        (fb.rect.x - 300.0).abs() < 0.1 && (fb.rect.w - 180.0).abs() < 0.1,
        "{:?}",
        fb.rect
    );
    fill(&w, b, rb, fb.field, text("Upright text")).unwrap();
    let image = render_page(&w, b, 0, SCALE);
    let (mut total, mut same) = (0, 0);
    for dy in 0..(24.0 * SCALE) as u32 {
        for dx in 0..(180.0 * SCALE) as u32 {
            let (x, y) = (300.0 + dx as f32 / SCALE, 300.0 + dy as f32 / SCALE);
            let (p, q) = (
                pixel_at(&image, SCALE, x, y),
                pixel_at(&reference, SCALE, x, y),
            );
            total += 1;
            if p.iter().zip(q).all(|(m, n)| m.abs_diff(n) <= 60) {
                same += 1;
            }
        }
    }
    assert!(same as f32 / total as f32 > 0.97, "{same}/{total}");
}

#[test]
fn an_existing_appearance_is_replaced_not_duplicated() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let path = form_pdf(dir.path(), "ap.pdf", 1, |pdf| {
        let old = pdf.add_object(Stream::new(
            dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => rect([0, 0, 200, 24]) },
            b"% OLD-APPEARANCE\n1 0 0 rg 0 0 200 24 re f".to_vec(),
        ));
        let wgt = widget(
            pdf,
            "Tx",
            "f",
            [100, 600, 300, 624],
            dictionary! { "AP" => dictionary! { "N" => old, "D" => old } },
        );
        FormParts {
            fields: vec![wgt],
            annots: vec![vec![wgt]],
            acroform: Dictionary::new(),
            page: Dictionary::new(),
        }
    });
    let (doc, revision) = open(&w, path);
    let field = first(&w, doc, revision);
    fill(&w, doc, revision, field.field, text("new")).unwrap();
    let pdf = saved(&w, doc, dir.path(), "out.pdf");
    let streams_with_marker = pdf
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .filter(|s| {
            s.decompressed_content()
                .is_ok_and(|c| String::from_utf8_lossy(&c).contains("OLD-APPEARANCE"))
        })
        .count();
    assert_eq!(
        streams_with_marker, 1,
        "only the untouched /D appearance keeps the old stream"
    );
    let dict = widget_dict(&pdf, "f");
    let ap = dict.get_deref(b"AP", &pdf).unwrap().as_dict().unwrap();
    assert!(ap.has(b"N") && ap.has(b"D"), "other AP keys are kept");
}

// ---- Task 3: checkboxes and radio groups ----

fn black_square(pdf: &mut Document) -> ObjectId {
    pdf.add_object(Stream::new(
        dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => rect([0, 0, 16, 16]) },
        b"0 g 0 0 16 16 re f".to_vec(),
    ))
}

fn blank_square(pdf: &mut Document) -> ObjectId {
    pdf.add_object(Stream::new(
        dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => rect([0, 0, 16, 16]) },
        b"q Q".to_vec(),
    ))
}

fn with_states(pdf: &mut Document, on: &str) -> Object {
    let (a, b) = (black_square(pdf), blank_square(pdf));
    dictionary! { "N" => dictionary! { on => a, "Off" => b } }.into()
}

fn check_fixture(dir: &std::path::Path, on: Option<&str>, v: Option<&str>) -> std::path::PathBuf {
    let (on, v) = (on.map(str::to_owned), v.map(str::to_owned));
    form_pdf(dir, "check.pdf", 1, move |pdf| {
        let mut extra = Dictionary::new();
        if let Some(on) = &on {
            extra.set("AP", with_states(pdf, on));
        }
        let state = v.clone().unwrap_or_else(|| "Off".into());
        extra.set("AS", Object::Name(state.clone().into_bytes()));
        if let Some(v) = &v {
            extra.set("V", Object::Name(v.clone().into_bytes()));
        }
        let wgt = widget(pdf, "Btn", "f", [100, 600, 116, 616], extra);
        FormParts {
            fields: vec![wgt],
            annots: vec![vec![wgt]],
            acroform: Dictionary::new(),
            page: Dictionary::new(),
        }
    })
}

fn checked(on: bool) -> FieldValue {
    FieldValue::Checked { on }
}

fn choice(values: &[&str]) -> FieldValue {
    FieldValue::Choice {
        values: values.iter().map(|v| (*v).to_owned()).collect(),
    }
}

fn name_of(dict: &Dictionary, key: &[u8]) -> String {
    String::from_utf8_lossy(dict.get(key).unwrap().as_name().unwrap()).into_owned()
}

#[test]
fn checking_a_box_sets_v_and_as_to_the_on_state_name_and_unchecking_sets_off() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, check_fixture(dir.path(), Some("Yes"), None));
    let field = first(&w, doc, revision);
    let before = render_page(&w, doc, 0, SCALE);
    assert_eq!(dark(&before, field.rect), 0);
    let outcome = fill(&w, doc, revision, field.field, checked(true)).unwrap();
    let after = render_page(&w, doc, 0, SCALE);
    assert_same_outside(&before, &after, SCALE, &[field.rect], 2.0);
    assert!(
        dark(&after, field.rect) > 50,
        "the on-state square is drawn"
    );
    assert_eq!(first(&w, doc, outcome.info.revision).value, checked(true));
    let pdf = saved(&w, doc, dir.path(), "on.pdf");
    let dict = widget_dict(&pdf, "f");
    assert_eq!(
        (name_of(&dict, b"V"), name_of(&dict, b"AS")),
        ("Yes".into(), "Yes".into())
    );
    qpdf_ok(&dir.path().join("on.pdf"));
    let off = fill(&w, doc, outcome.info.revision, field.field, checked(false)).unwrap();
    assert_eq!(render_page(&w, doc, 0, SCALE), before);
    let pdf = saved(&w, doc, dir.path(), "off.pdf");
    let dict = widget_dict(&pdf, "f");
    assert_eq!(
        (name_of(&dict, b"V"), name_of(&dict, b"AS")),
        ("Off".into(), "Off".into())
    );
    assert_eq!(first(&w, doc, off.info.revision).value, checked(false));
}

#[test]
fn a_custom_on_state_name_is_kept() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    for state in ["On", "1", "Choice1"] {
        let (doc, revision) = open(&w, check_fixture(dir.path(), Some(state), None));
        let field = first(&w, doc, revision);
        assert_eq!(field.on_state.as_deref(), Some(state));
        fill(&w, doc, revision, field.field, checked(true)).unwrap();
        let pdf = saved(&w, doc, dir.path(), "c.pdf");
        let dict = widget_dict(&pdf, "f");
        assert_eq!(
            (name_of(&dict, b"V"), name_of(&dict, b"AS")),
            (state.to_owned(), state.to_owned())
        );
        w.close(doc).unwrap();
    }
}

#[test]
fn missing_appearance_states_are_generated_and_render_a_mark() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, check_fixture(dir.path(), None, None));
    let field = first(&w, doc, revision);
    let before = render_page(&w, doc, 0, SCALE);
    let on = fill(&w, doc, revision, field.field, checked(true)).unwrap();
    let after = render_page(&w, doc, 0, SCALE);
    assert_same_outside(&before, &after, SCALE, &[field.rect], 2.0);
    assert!(dark(&after, field.rect) > 8, "a check mark is drawn");
    let pdf = saved(&w, doc, dir.path(), "gen.pdf");
    let dict = widget_dict(&pdf, "f");
    let ap = dict.get_deref(b"AP", &pdf).unwrap().as_dict().unwrap();
    let n = ap.get_deref(b"N", &pdf).unwrap().as_dict().unwrap();
    assert!(n.has(b"Yes") && n.has(b"Off"));
    assert_eq!(name_of(&dict, b"AS"), "Yes");
    fill(&w, doc, on.info.revision, field.field, checked(false)).unwrap();
    assert_eq!(dark(&render_page(&w, doc, 0, SCALE), field.rect), 0);
}

fn radio_fixture(
    dir: &std::path::Path,
    states: &[&str],
    ff: i64,
    v: Option<&str>,
) -> std::path::PathBuf {
    let states: Vec<String> = states.iter().map(|s| (*s).to_owned()).collect();
    let v = v.map(str::to_owned);
    form_pdf(dir, "radio.pdf", 1, move |pdf| {
        let group = pdf.new_object_id();
        let mut kids = Vec::new();
        for (i, state) in states.iter().enumerate() {
            let ap = with_states(pdf, state);
            let on = v.as_deref() == Some(state.as_str());
            let x = 100 + 40 * i as i64;
            kids.push(pdf.add_object(
                dictionary! { "Type" => "Annot", "Subtype" => "Widget", "Parent" => group,
                "Rect" => rect([x, 600, x + 16, 616]), "AP" => ap,
                "AS" => Object::Name(if on { state.clone() } else { "Off".into() }.into_bytes()) },
            ));
        }
        let mut field = dictionary! { "FT" => "Btn", "Ff" => ff, "T" => s("f"),
        "Kids" => kids.iter().map(|k| Object::Reference(*k)).collect::<Vec<_>>() };
        if let Some(v) = &v {
            field.set("V", Object::Name(v.clone().into_bytes()));
        }
        pdf.set_object(group, field);
        FormParts {
            fields: vec![group],
            annots: vec![kids],
            acroform: Dictionary::new(),
            page: Dictionary::new(),
        }
    })
}

fn states_of(pdf: &Document, field: &str) -> (String, Vec<String>) {
    let group = widget_dict(pdf, field);
    let v = name_of(&group, b"V");
    let kids = group.get(b"Kids").unwrap().as_array().unwrap();
    let states = kids
        .iter()
        .map(|k| {
            name_of(
                pdf.get_dictionary(k.as_reference().unwrap()).unwrap(),
                b"AS",
            )
        })
        .collect();
    (v, states)
}

#[test]
fn a_radio_group_selects_one_widget_and_clears_the_others() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(
        &w,
        radio_fixture(dir.path(), &["A", "B", "C"], 1 << 15, Some("A")),
    );
    let list = w.list_form_fields(doc, 0, revision).unwrap();
    assert_eq!(list.len(), 3);
    let group = list[0].field;
    let before = render_page(&w, doc, 0, SCALE);
    let outcome = fill(&w, doc, revision, group, choice(&["B"])).unwrap();
    let after = render_page(&w, doc, 0, SCALE);
    assert_same_outside(&before, &after, SCALE, &[list[0].rect, list[1].rect], 2.0);
    assert!(
        dark(&before, list[0].rect) > 50 && dark(&after, list[0].rect) == 0,
        "A is cleared"
    );
    assert!(dark(&after, list[1].rect) > 50, "B is on");
    let listed = w.list_form_fields(doc, 0, outcome.info.revision).unwrap();
    assert!(listed.iter().all(|f| f.value == choice(&["B"])));
    let pdf = saved(&w, doc, dir.path(), "r.pdf");
    assert_eq!(
        states_of(&pdf, "f"),
        ("B".into(), vec!["Off".into(), "B".into(), "Off".into()])
    );
    fill(&w, doc, outcome.info.revision, group, choice(&["A"])).unwrap();
    let pdf = saved(&w, doc, dir.path(), "r2.pdf");
    assert_eq!(
        states_of(&pdf, "f"),
        ("A".into(), vec!["A".into(), "Off".into(), "Off".into()])
    );
}

#[test]
fn radios_sharing_an_on_state_follow_radios_in_unison() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(
        &w,
        radio_fixture(dir.path(), &["X", "X", "Y"], (1 << 15) | (1 << 25), None),
    );
    let group = w.list_form_fields(doc, 0, revision).unwrap()[0].field;
    fill(&w, doc, revision, group, choice(&["X"])).unwrap();
    let pdf = saved(&w, doc, dir.path(), "u.pdf");
    assert_eq!(
        states_of(&pdf, "f"),
        ("X".into(), vec!["X".into(), "X".into(), "Off".into()])
    );
}

#[test]
fn no_toggle_to_off_refuses_clearing_and_otherwise_clearing_works() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(
        &w,
        radio_fixture(dir.path(), &["A", "B"], (1 << 15) | (1 << 14), Some("A")),
    );
    let group = w.list_form_fields(doc, 0, revision).unwrap()[0].field;
    assert!(matches!(
        fill(&w, doc, revision, group, choice(&[])),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(!w.info(doc).unwrap().dirty);
    let (free, rev) = open(
        &w,
        radio_fixture(dir.path(), &["A", "B"], 1 << 15, Some("A")),
    );
    let group = w.list_form_fields(free, 0, rev).unwrap()[0].field;
    fill(&w, free, rev, group, choice(&[])).unwrap();
    let pdf = saved(&w, free, dir.path(), "cleared.pdf");
    assert_eq!(
        states_of(&pdf, "f"),
        ("Off".into(), vec!["Off".into(), "Off".into()])
    );
}

#[test]
fn an_export_value_that_is_not_a_widget_state_or_a_wrong_kind_of_value_is_refused_unchanged() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, radio_fixture(dir.path(), &["A", "B"], 1 << 15, None));
    let group = w.list_form_fields(doc, 0, revision).unwrap()[0].field;
    for value in [
        choice(&["Z"]),
        choice(&["A", "B"]),
        checked(true),
        text("A"),
    ] {
        assert!(matches!(
            fill(&w, doc, revision, group, value),
            Err(CoreError::InvalidRequest(_))
        ));
    }
    let (cb, rev) = open(&w, check_fixture(dir.path(), Some("Yes"), None));
    let field = first(&w, cb, rev);
    for value in [choice(&["Yes"]), text("Yes")] {
        assert!(matches!(
            fill(&w, cb, rev, field.field, value),
            Err(CoreError::InvalidRequest(_))
        ));
    }
    assert!(!w.info(doc).unwrap().dirty && !w.info(cb).unwrap().dirty);
}

#[test]
fn a_checkbox_with_widgets_on_two_pages_updates_both() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let path = form_pdf(dir.path(), "two.pdf", 2, |pdf| {
        let field = pdf.new_object_id();
        let (ap_a, ap_b) = (with_states(pdf, "Yes"), with_states(pdf, "Yes"));
        let a = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Widget", "Parent" => field, "Rect" => rect([100, 600, 116, 616]), "AP" => ap_a, "AS" => Object::Name(b"Off".to_vec()) });
        let b = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Widget", "Parent" => field, "Rect" => rect([100, 500, 116, 516]), "AP" => ap_b, "AS" => Object::Name(b"Off".to_vec()) });
        pdf.set_object(field, dictionary! { "FT" => "Btn", "T" => s("f"), "Kids" => vec![Object::Reference(a), Object::Reference(b)] });
        FormParts {
            fields: vec![field],
            annots: vec![vec![a], vec![b]],
            acroform: Dictionary::new(),
            page: Dictionary::new(),
        }
    });
    let (doc, revision) = open(&w, path);
    let one = w.list_form_fields(doc, 0, revision).unwrap().remove(0);
    let two = w.list_form_fields(doc, 1, revision).unwrap().remove(0);
    fill(&w, doc, revision, one.field, checked(true)).unwrap();
    assert!(dark(&render_page(&w, doc, 0, SCALE), one.rect) > 50);
    assert!(dark(&render_page(&w, doc, 1, SCALE), two.rect) > 50);
}

#[test]
fn undo_restores_v_as_and_the_render() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, check_fixture(dir.path(), Some("Yes"), Some("Yes")));
    let field = first(&w, doc, revision);
    let before = render_page(&w, doc, 0, SCALE);
    let outcome = fill(&w, doc, revision, field.field, checked(false)).unwrap();
    assert!(outcome.info.can_undo);
    let undone = w.undo(doc).unwrap();
    assert_eq!(render_page(&w, doc, 0, SCALE), before);
    assert_eq!(first(&w, doc, undone.revision).value, checked(true));
}

#[test]
fn a_rotated_page_keeps_a_generated_mark_upright() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let build = |rotated: bool, name: &'static str| {
        form_pdf(dir.path(), name, 1, move |pdf| {
            // Displayed rectangle (300, 300, 18, 18).
            let r = if rotated {
                [300, 300, 318, 318]
            } else {
                [300, 474, 318, 492]
            };
            let wgt = widget(pdf, "Btn", "f", r, Dictionary::new());
            let mut page = Dictionary::new();
            if rotated {
                page.set("Rotate", 90);
            }
            FormParts {
                fields: vec![wgt],
                annots: vec![vec![wgt]],
                acroform: Dictionary::new(),
                page,
            }
        })
    };
    let (a, ra) = open(&w, build(false, "up.pdf"));
    let fa = first(&w, a, ra);
    fill(&w, a, ra, fa.field, checked(true)).unwrap();
    let reference = render_page(&w, a, 0, SCALE);
    let (b, rb) = open(&w, build(true, "rot.pdf"));
    let fb = first(&w, b, rb);
    assert!(
        (fb.rect.x - 300.0).abs() < 0.1 && (fb.rect.y - 300.0).abs() < 0.1,
        "{:?}",
        fb.rect
    );
    fill(&w, b, rb, fb.field, checked(true)).unwrap();
    let image = render_page(&w, b, 0, SCALE);
    let (mut total, mut same) = (0, 0);
    for dy in 0..(18.0 * SCALE) as u32 {
        for dx in 0..(18.0 * SCALE) as u32 {
            let (x, y) = (300.0 + dx as f32 / SCALE, 300.0 + dy as f32 / SCALE);
            let (p, q) = (
                pixel_at(&image, SCALE, x, y),
                pixel_at(&reference, SCALE, x, y),
            );
            total += 1;
            if p.iter().zip(q).all(|(m, n)| m.abs_diff(n) <= 60) {
                same += 1;
            }
        }
    }
    assert!(same as f32 / total as f32 > 0.95, "{same}/{total}");
}

// ---- Task 4: dropdowns and list boxes ----

fn options(values: &[&str]) -> Object {
    Object::Array(values.iter().map(|v| s(v)).collect())
}

fn pairs(values: &[(&str, &str)]) -> Object {
    Object::Array(
        values
            .iter()
            .map(|(e, l)| Object::Array(vec![s(e), s(l)]))
            .collect(),
    )
}

fn choice_fixture(
    dir: &std::path::Path,
    ff: i64,
    opt: Object,
    r: [i64; 4],
    extra: Dictionary,
) -> std::path::PathBuf {
    let mut extra = extra;
    extra.set("Ff", ff);
    extra.set("Opt", opt);
    single(dir, "choice.pdf", "Ch", r, extra)
}

const COMBO: i64 = 1 << 17;
const EDIT: i64 = 1 << 18;
const MULTI: i64 = 1 << 21;

fn v_of(dict: &Dictionary) -> Object {
    dict.get(b"V").unwrap().clone()
}

fn indices(dict: &Dictionary) -> Vec<i64> {
    dict.get(b"I")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_i64().unwrap())
        .collect()
}

#[test]
fn a_combo_value_is_stored_and_its_label_is_drawn() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let path = choice_fixture(
        dir.path(),
        COMBO,
        pairs(&[("us", "United States"), ("pl", "Poland")]),
        [100, 600, 300, 624],
        Dictionary::new(),
    );
    let (doc, revision) = open(&w, path);
    let field = first(&w, doc, revision);
    let before = render_page(&w, doc, 0, SCALE);
    let outcome = fill(&w, doc, revision, field.field, choice(&["pl"])).unwrap();
    let after = render_page(&w, doc, 0, SCALE);
    assert_same_outside(&before, &after, SCALE, &[field.rect], 2.0);
    assert!(dark(&after, field.rect) > 20, "the label is drawn");
    assert_eq!(first(&w, doc, outcome.info.revision).value, choice(&["pl"]));
    let pdf = saved(&w, doc, dir.path(), "combo.pdf");
    let dict = widget_dict(&pdf, "f");
    assert_eq!(
        v_of(&dict).as_str().unwrap(),
        b"pl",
        "the export value is stored, not the label"
    );
    qpdf_ok(&dir.path().join("combo.pdf"));
}

#[test]
fn an_editable_combo_accepts_free_text_and_a_closed_one_does_not() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (open_doc, rev) = open(
        &w,
        choice_fixture(
            dir.path(),
            COMBO | EDIT,
            options(&["a", "b"]),
            [100, 600, 300, 624],
            Dictionary::new(),
        ),
    );
    let f = first(&w, open_doc, rev);
    fill(&w, open_doc, rev, f.field, choice(&["typed by hand"])).unwrap();
    assert_eq!(
        first(&w, open_doc, w.info(open_doc).unwrap().revision).value,
        choice(&["typed by hand"])
    );
    let (closed, rev2) = open(
        &w,
        choice_fixture(
            dir.path(),
            COMBO,
            options(&["a", "b"]),
            [100, 600, 300, 624],
            Dictionary::new(),
        ),
    );
    let g = first(&w, closed, rev2);
    assert!(matches!(
        fill(&w, closed, rev2, g.field, choice(&["typed by hand"])),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        fill(&w, closed, rev2, g.field, choice(&["a", "b"])),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(!w.info(closed).unwrap().dirty);
}

#[test]
fn a_list_box_highlights_the_selected_option_and_stores_the_index() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let path = choice_fixture(
        dir.path(),
        0,
        options(&["a", "b", "c", "d"]),
        [100, 560, 250, 640],
        Dictionary::new(),
    );
    let (doc, revision) = open(&w, path);
    let field = first(&w, doc, revision);
    let before = render_page(&w, doc, 0, SCALE);
    fill(&w, doc, revision, field.field, choice(&["c"])).unwrap();
    let after = render_page(&w, doc, 0, SCALE);
    assert_same_outside(&before, &after, SCALE, &[field.rect], 2.0);
    let bluish = (0..(field.rect.h * SCALE) as u32).any(|y| {
        let p = after
            .get_pixel(
                (field.rect.x * SCALE) as u32 + 100,
                (field.rect.y * SCALE) as u32 + y,
            )
            .0;
        u16::from(p[2]) > u16::from(p[0]) + 30
    });
    assert!(bluish, "the selected line has a blue highlight");
    assert!(dark(&after, field.rect) > 20, "the options are drawn");
    let pdf = saved(&w, doc, dir.path(), "list.pdf");
    let dict = widget_dict(&pdf, "f");
    assert_eq!(v_of(&dict).as_str().unwrap(), b"c");
    assert_eq!(indices(&dict), [2]);
}

#[test]
fn multi_select_stores_an_array_and_sorted_indices_and_single_select_refuses_two() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(
        &w,
        choice_fixture(
            dir.path(),
            MULTI,
            options(&["a", "b", "c", "d"]),
            [100, 560, 250, 640],
            Dictionary::new(),
        ),
    );
    let field = first(&w, doc, revision);
    let outcome = fill(&w, doc, revision, field.field, choice(&["d", "b"])).unwrap();
    assert_eq!(
        first(&w, doc, outcome.info.revision).value,
        choice(&["b", "d"])
    );
    let pdf = saved(&w, doc, dir.path(), "multi.pdf");
    let dict = widget_dict(&pdf, "f");
    let stored = v_of(&dict);
    let v: Vec<&[u8]> = stored
        .as_array()
        .unwrap()
        .iter()
        .map(|o| o.as_str().unwrap())
        .collect();
    assert_eq!(v, [b"b".as_slice(), b"d".as_slice()]);
    assert_eq!(indices(&dict), [1, 3]);
    let (single_doc, rev) = open(
        &w,
        choice_fixture(
            dir.path(),
            0,
            options(&["a", "b"]),
            [100, 560, 250, 640],
            Dictionary::new(),
        ),
    );
    let f = first(&w, single_doc, rev);
    assert!(matches!(
        fill(&w, single_doc, rev, f.field, choice(&["a", "b"])),
        Err(CoreError::InvalidRequest(_))
    ));
}

#[test]
fn more_than_500_options_or_a_malformed_opt_is_refused_without_panic() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let many: Vec<String> = (0..501).map(|i| format!("o{i}")).collect();
    let many_refs: Vec<&str> = many.iter().map(String::as_str).collect();
    for (what, opt) in [
        ("501 options", options(&many_refs)),
        ("opt is an integer", Object::Integer(3)),
        (
            "opt of integers",
            Object::Array(vec![Object::Integer(1), Object::Integer(2)]),
        ),
    ] {
        let (doc, revision) = open(
            &w,
            choice_fixture(
                dir.path(),
                COMBO,
                opt,
                [100, 600, 300, 624],
                Dictionary::new(),
            ),
        );
        let f = first(&w, doc, revision);
        assert!(
            matches!(
                fill(&w, doc, revision, f.field, choice(&["o3"])),
                Err(CoreError::InvalidRequest(_))
            ),
            "{what}"
        );
        assert!(!w.info(doc).unwrap().dirty, "{what}");
        w.close(doc).unwrap();
    }
}

#[test]
fn clearing_a_choice_removes_v_and_i_and_undo_restores_them_and_the_render() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let extra = dictionary! { "V" => s("b"), "I" => vec![Object::Integer(1)] };
    let (doc, revision) = open(
        &w,
        choice_fixture(
            dir.path(),
            0,
            options(&["a", "b", "c"]),
            [100, 560, 250, 640],
            extra,
        ),
    );
    let field = first(&w, doc, revision);
    assert_eq!(field.value, choice(&["b"]));
    let before = render_page(&w, doc, 0, SCALE);
    let outcome = fill(&w, doc, revision, field.field, choice(&[])).unwrap();
    let pdf = saved(&w, doc, dir.path(), "cleared.pdf");
    let dict = widget_dict(&pdf, "f");
    assert!(!dict.has(b"V") && !dict.has(b"I"));
    assert_eq!(first(&w, doc, outcome.info.revision).value, choice(&[]));
    let undone = w.undo(doc).unwrap();
    assert_eq!(render_page(&w, doc, 0, SCALE), before);
    assert_eq!(first(&w, doc, undone.revision).value, choice(&["b"]));
}

#[test]
fn cyrillic_labels_render() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let path = choice_fixture(
        dir.path(),
        COMBO,
        pairs(&[("m", "Москва"), ("k", "Київ")]),
        [100, 600, 300, 624],
        Dictionary::new(),
    );
    let (doc, revision) = open(&w, path);
    let field = first(&w, doc, revision);
    fill(&w, doc, revision, field.field, choice(&["k"])).unwrap();
    assert!(dark(&render_page(&w, doc, 0, SCALE), field.rect) > 20);
}

// ---- review follow-ups ----

#[test]
fn radio_widgets_without_appearances_report_and_use_option_or_position_names() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    for (opt, expected) in [(Some(vec!["x", "y"]), ["x", "y"]), (None, ["0", "1"])] {
        let path = form_pdf(dir.path(), "noap.pdf", 1, move |pdf| {
            let group = pdf.new_object_id();
            let kids: Vec<ObjectId> = (0..2)
                .map(|i| {
                    pdf.add_object(
                        dictionary! { "Type" => "Annot", "Subtype" => "Widget", "Parent" => group,
                        "Rect" => rect([100 + 40 * i, 600, 116 + 40 * i, 616]) },
                    )
                })
                .collect();
            let mut field = dictionary! { "FT" => "Btn", "Ff" => 1 << 15, "T" => s("f"),
            "Kids" => kids.iter().map(|k| Object::Reference(*k)).collect::<Vec<_>>() };
            if let Some(opt) = &opt {
                field.set("Opt", Object::Array(opt.iter().map(|o| s(o)).collect()));
            }
            pdf.set_object(group, field);
            FormParts {
                fields: vec![group],
                annots: vec![kids],
                acroform: Dictionary::new(),
                page: Dictionary::new(),
            }
        });
        let (doc, revision) = open(&w, path);
        let list = w.list_form_fields(doc, 0, revision).unwrap();
        let states: Vec<_> = list
            .iter()
            .map(|f| f.on_state.clone().unwrap_or_default())
            .collect();
        assert_eq!(states, expected);
        let outcome = fill(&w, doc, revision, list[0].field, choice(&[expected[1]])).unwrap();
        let after = w.list_form_fields(doc, 0, outcome.info.revision).unwrap();
        assert!(after.iter().all(|f| f.value == choice(&[expected[1]])));
        w.close(doc).unwrap();
    }
}

#[test]
fn filling_a_rich_text_field_removes_its_stale_rv() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let extra =
        dictionary! { "Ff" => 1 << 25, "RV" => s("<body><p>old</p></body>"), "V" => s("old") };
    let (doc, revision) = open(
        &w,
        single(dir.path(), "rv.pdf", "Tx", [100, 600, 300, 624], extra),
    );
    let field = first(&w, doc, revision);
    fill(&w, doc, revision, field.field, text("new")).unwrap();
    let pdf = saved(&w, doc, dir.path(), "out.pdf");
    let dict = widget_dict(&pdf, "f");
    assert!(!dict.has(b"RV"));
    assert_eq!(dict.get(b"V").unwrap().as_str().unwrap(), b"new");
}

#[test]
fn a_cropped_page_places_the_appearance_in_the_widget() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let path = form_pdf(dir.path(), "crop.pdf", 1, |pdf| {
        let wgt = widget(pdf, "Tx", "f", [100, 600, 300, 624], Dictionary::new());
        let mut page = Dictionary::new();
        page.set("CropBox", rect([50, 50, 562, 742]));
        FormParts {
            fields: vec![wgt],
            annots: vec![vec![wgt]],
            acroform: Dictionary::new(),
            page,
        }
    });
    let (doc, revision) = open(&w, path);
    let field = first(&w, doc, revision);
    assert!(
        (field.rect.x - 50.0).abs() < 0.1 && (field.rect.y - 118.0).abs() < 0.1,
        "{:?}",
        field.rect
    );
    let before = render_page(&w, doc, 0, SCALE);
    fill(&w, doc, revision, field.field, text("Cropped")).unwrap();
    let after = render_page(&w, doc, 0, SCALE);
    assert_same_outside(&before, &after, SCALE, &[field.rect], 2.0);
    assert!(dark(&after, field.rect) > 20);
}

#[test]
fn filling_on_hostile_forms_is_refused_or_works_and_never_panics() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    type Make = fn(&mut Document) -> FormParts;
    let cases: Vec<(&str, Make)> = vec![
        ("kids cycle", |pdf| {
            let a = pdf.new_object_id();
            let b = pdf.new_object_id();
            pdf.set_object(
                a,
                dictionary! { "FT" => "Tx", "T" => s("a"), "Kids" => vec![Object::Reference(b)] },
            );
            pdf.set_object(
                b,
                dictionary! { "T" => s("b"), "Parent" => a, "Kids" => vec![Object::Reference(a)] },
            );
            FormParts {
                fields: vec![a],
                annots: vec![vec![]],
                acroform: Dictionary::new(),
                page: Dictionary::new(),
            }
        }),
        ("depth 40", |pdf| {
            let leaf = widget(pdf, "Tx", "leaf", [1, 1, 50, 20], Dictionary::new());
            let mut child = leaf;
            for _ in 0..40 {
                child = pdf.add_object(
                    dictionary! { "T" => s("n"), "Kids" => vec![Object::Reference(child)] },
                );
            }
            FormParts {
                fields: vec![child],
                annots: vec![vec![leaf]],
                acroform: Dictionary::new(),
                page: Dictionary::new(),
            }
        }),
        ("no rect", |pdf| {
            let a = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "T" => s("norect") });
            FormParts {
                fields: vec![a],
                annots: vec![vec![a]],
                acroform: Dictionary::new(),
                page: Dictionary::new(),
            }
        }),
    ];
    for (what, make) in cases {
        let (doc, revision) = open(&w, form_pdf(dir.path(), "h.pdf", 1, make));
        let fields = w.list_form_fields(doc, 0, revision).unwrap_or_default();
        let target = fields.first().map_or(1, |f| f.field);
        let result = fill(&w, doc, revision, target, text("x"));
        assert!(
            result.is_ok() || matches!(result, Err(CoreError::InvalidRequest(_))),
            "{what}: {result:?}"
        );
        assert!(w.info(doc).is_ok(), "{what}");
        w.close(doc).unwrap();
    }
}
