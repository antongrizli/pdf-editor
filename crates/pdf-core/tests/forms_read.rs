//! Task 1 of the 3c plan: reading an AcroForm.

mod common;

use common::{form_pdf, text_lines_fixture, worker, FormParts};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};
use pdf_core::{CoreError, DocId, DocWorker, FieldKind, FieldValue};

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

fn name(text: &str) -> Object {
    Object::Name(text.as_bytes().to_vec())
}

fn form(fields: Vec<ObjectId>, annots: Vec<ObjectId>) -> FormParts {
    FormParts {
        fields,
        annots: vec![annots],
        acroform: Dictionary::new(),
        page: Dictionary::new(),
    }
}

fn stream(pdf: &mut Document) -> ObjectId {
    pdf.add_object(Stream::new(
        dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => rect([0, 0, 10, 10]) },
        b"0 g 0 0 10 10 re f".to_vec(),
    ))
}

/// A widget that is also its own field.
fn widget(pdf: &mut Document, ft: &str, t: &str, r: [i64; 4], extra: Dictionary) -> ObjectId {
    let mut d = dictionary! { "Type" => "Annot", "Subtype" => "Widget", "FT" => ft, "T" => s(t),
    "Rect" => rect(r), "F" => 4 };
    for (k, v) in extra.iter() {
        d.set(k.clone(), v.clone());
    }
    pdf.add_object(d)
}

fn button_ap(pdf: &mut Document, on: &str) -> Object {
    let (a, b) = (stream(pdf), stream(pdf));
    dictionary! { "N" => dictionary! { on => a, "Off" => b } }.into()
}

#[test]
fn every_field_kind_is_listed_with_its_rect_name_and_value() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let path = form_pdf(dir.path(), "kinds.pdf", 1, |pdf| {
        let text = widget(
            pdf,
            "Tx",
            "name",
            [100, 700, 300, 720],
            dictionary! { "V" => s("Anna") },
        );
        let ap = button_ap(pdf, "Yes");
        let check = widget(
            pdf,
            "Btn",
            "agree",
            [100, 660, 115, 675],
            dictionary! { "V" => name("Yes"), "AS" => name("Yes"), "AP" => ap },
        );
        let radio = pdf.new_object_id();
        let (ap_a, ap_b) = (button_ap(pdf, "A"), button_ap(pdf, "B"));
        let ra = pdf.add_object(
            dictionary! { "Type" => "Annot", "Subtype" => "Widget", "Parent" => radio,
            "Rect" => rect([100, 620, 115, 635]), "AP" => ap_a, "AS" => name("Off") },
        );
        let rb = pdf.add_object(
            dictionary! { "Type" => "Annot", "Subtype" => "Widget", "Parent" => radio,
            "Rect" => rect([140, 620, 155, 635]), "AP" => ap_b, "AS" => name("B") },
        );
        pdf.set_object(
            radio,
            dictionary! { "FT" => "Btn", "Ff" => 1 << 15, "T" => s("choice"),
            "V" => name("B"), "Kids" => vec![Object::Reference(ra), Object::Reference(rb)] },
        );
        let combo = widget(
            pdf,
            "Ch",
            "country",
            [100, 580, 300, 600],
            dictionary! { "Ff" => 1 << 17,
            "Opt" => vec![s("Poland"), s("Germany")], "V" => s("Germany") },
        );
        let list = widget(
            pdf,
            "Ch",
            "colour",
            [100, 500, 300, 560],
            dictionary! {
            "Opt" => vec![Object::Array(vec![s("r"), s("Red")]), Object::Array(vec![s("g"), s("Green")])], "V" => s("g") },
        );
        let push = widget(
            pdf,
            "Btn",
            "go",
            [100, 460, 160, 480],
            dictionary! { "Ff" => 1 << 16 },
        );
        let sig = widget(pdf, "Sig", "sign", [100, 420, 300, 450], Dictionary::new());
        form(
            vec![text, check, radio, combo, list, push, sig],
            vec![text, check, ra, rb, combo, list, push, sig],
        )
    });
    let (doc, revision) = open(&w, path);
    let list = w.list_form_fields(doc, 0, revision).unwrap();
    let got: Vec<(&str, FieldKind)> = list.iter().map(|f| (f.name.as_str(), f.kind)).collect();
    assert_eq!(
        got,
        [
            ("name", FieldKind::Text),
            ("agree", FieldKind::Checkbox),
            ("choice", FieldKind::Radio),
            ("choice", FieldKind::Radio),
            ("country", FieldKind::Combo),
            ("colour", FieldKind::List),
            ("go", FieldKind::PushButton),
            ("sign", FieldKind::Signature)
        ]
    );
    assert_eq!(
        list[0].value,
        FieldValue::Text {
            text: "Anna".into()
        }
    );
    assert_eq!(list[0].rect.x, 100.0);
    assert!(
        (list[0].rect.y - 72.0).abs() < 0.01 && list[0].rect.w == 200.0 && list[0].rect.h == 20.0,
        "{:?}",
        list[0].rect
    );
    assert_eq!(list[1].value, FieldValue::Checked { on: true });
    assert_eq!(list[1].on_state.as_deref(), Some("Yes"));
    assert_eq!(
        list[2].value,
        FieldValue::Choice {
            values: vec!["B".into()]
        }
    );
    assert_eq!(
        (list[2].on_state.as_deref(), list[3].on_state.as_deref()),
        (Some("A"), Some("B"))
    );
    assert_eq!(
        list[4].value,
        FieldValue::Choice {
            values: vec!["Germany".into()]
        }
    );
    assert_eq!(
        list[5].value,
        FieldValue::Choice {
            values: vec!["g".into()]
        }
    );
    assert_eq!(
        list[5]
            .options
            .iter()
            .map(|o| (o.export.as_str(), o.label.as_str()))
            .collect::<Vec<_>>(),
        [("r", "Red"), ("g", "Green")]
    );
    assert_eq!(
        list[4]
            .options
            .iter()
            .map(|o| (o.export.as_str(), o.label.as_str()))
            .collect::<Vec<_>>(),
        [("Poland", "Poland"), ("Germany", "Germany")]
    );
    // The same listing as JSON for the UI.
    let json = serde_json::to_value(&list[0]).unwrap();
    assert_eq!(json["kind"], "text");
    assert_eq!(
        json["value"],
        serde_json::json!({ "kind": "text", "text": "Anna" })
    );
    assert!(json.get("readOnly").is_some() && json.get("maxLen").is_some());
}

#[test]
fn inherited_attributes_come_from_ancestors() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let path = form_pdf(dir.path(), "inherit.pdf", 1, |pdf| {
        let parent = pdf.new_object_id();
        let kid = pdf.add_object(
            dictionary! { "Type" => "Annot", "Subtype" => "Widget", "Parent" => parent,
            "T" => s("inner"), "Rect" => rect([100, 700, 300, 720]) },
        );
        pdf.set_object(
            parent,
            dictionary! { "T" => s("outer"), "FT" => "Tx", "Ff" => (1 << 12) | 1 | (1 << 1),
            "V" => s("hello"), "DA" => s("/Helv 10 Tf 0 g"), "Q" => 2, "MaxLen" => 40,
            "Kids" => vec![Object::Reference(kid)] },
        );
        form(vec![parent], vec![kid])
    });
    let (doc, revision) = open(&w, path);
    let list = w.list_form_fields(doc, 0, revision).unwrap();
    assert_eq!(list.len(), 1);
    let f = &list[0];
    assert_eq!((f.name.as_str(), f.kind), ("outer.inner", FieldKind::Text));
    assert_eq!(
        f.value,
        FieldValue::Text {
            text: "hello".into()
        }
    );
    assert!(f.multiline && f.read_only && f.required);
    assert_eq!((f.align, f.max_len), (2, Some(40)));
}

#[test]
fn a_field_with_two_widgets_lists_both_with_the_same_field_id() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let path = form_pdf(dir.path(), "two.pdf", 2, |pdf| {
        let field = pdf.new_object_id();
        let a = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Widget", "Parent" => field, "Rect" => rect([100, 700, 200, 720]) });
        let b = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Widget", "Parent" => field, "Rect" => rect([100, 600, 200, 620]) });
        pdf.set_object(
            field,
            dictionary! { "FT" => "Tx", "T" => s("dup"), "V" => s("same"),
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
    let one = w.list_form_fields(doc, 0, revision).unwrap();
    let two = w.list_form_fields(doc, 1, revision).unwrap();
    assert_eq!((one.len(), two.len()), (1, 1));
    assert_eq!(one[0].field, two[0].field);
    assert_ne!(one[0].widget, two[0].widget);
    assert_eq!(w.form_info(doc).unwrap().fields, 1);
    assert_eq!(w.form_info(doc).unwrap().widgets, 2);
}

#[test]
fn flags_and_options_are_read_and_a_missing_value_is_empty() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let path = form_pdf(dir.path(), "flags.pdf", 1, |pdf| {
        let password = widget(
            pdf,
            "Tx",
            "pw",
            [10, 700, 110, 720],
            dictionary! { "Ff" => 1 << 13 },
        );
        let comb = widget(
            pdf,
            "Tx",
            "comb",
            [10, 660, 110, 680],
            dictionary! { "Ff" => 1 << 24, "MaxLen" => 8 },
        );
        let multi = widget(
            pdf,
            "Ch",
            "multi",
            [10, 600, 110, 650],
            dictionary! { "Ff" => 1 << 21, "Opt" => vec![s("a"), s("b")],
            "V" => vec![s("a"), s("b")] },
        );
        let editable = widget(
            pdf,
            "Ch",
            "ed",
            [10, 560, 110, 580],
            dictionary! { "Ff" => (1 << 17) | (1 << 18) },
        );
        let check = widget(pdf, "Btn", "off", [10, 520, 25, 535], Dictionary::new());
        form(
            vec![password, comb, multi, editable, check],
            vec![password, comb, multi, editable, check],
        )
    });
    let (doc, revision) = open(&w, path);
    let list = w.list_form_fields(doc, 0, revision).unwrap();
    assert!(list[0].password && !list[0].multiline);
    assert!(list[1].comb && list[1].max_len == Some(8));
    assert!(list[2].multi_select);
    assert_eq!(
        list[2].value,
        FieldValue::Choice {
            values: vec!["a".into(), "b".into()]
        }
    );
    assert!(list[3].editable && list[3].kind == FieldKind::Combo);
    assert_eq!(list[3].value, FieldValue::Choice { values: vec![] });
    assert_eq!(list[4].value, FieldValue::Checked { on: false });
    assert_eq!(
        list[0].value,
        FieldValue::Text {
            text: String::new()
        }
    );
}

#[test]
fn tab_order_follows_the_pages_tabs_entry() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let build = |tabs: Option<&'static str>, file: &'static str| {
        form_pdf(dir.path(), file, 1, move |pdf| {
            // Document order: bottom-right, top-left, top-right, bottom-left.
            let br = widget(pdf, "Tx", "br", [300, 100, 400, 120], Dictionary::new());
            let tl = widget(pdf, "Tx", "tl", [100, 700, 200, 720], Dictionary::new());
            let tr = widget(pdf, "Tx", "tr", [300, 700, 400, 720], Dictionary::new());
            let bl = widget(pdf, "Tx", "bl", [100, 100, 200, 120], Dictionary::new());
            let mut parts = form(vec![br, tl, tr, bl], vec![br, tl, tr, bl]);
            if let Some(t) = tabs {
                parts.page.set("Tabs", name(t));
            }
            parts
        })
    };
    let order = |path| {
        let (doc, revision) = open(&w, path);
        let mut list = w.list_form_fields(doc, 0, revision).unwrap();
        list.sort_by_key(|f| f.tab);
        list.iter().map(|f| f.name.clone()).collect::<Vec<_>>()
    };
    assert_eq!(order(build(None, "r.pdf")), ["tl", "tr", "bl", "br"]);
    assert_eq!(order(build(Some("R"), "r2.pdf")), ["tl", "tr", "bl", "br"]);
    assert_eq!(order(build(Some("C"), "c.pdf")), ["tl", "bl", "tr", "br"]);
    assert_eq!(order(build(Some("S"), "s.pdf")), ["br", "tl", "tr", "bl"]);
}

#[test]
fn form_info_counts_fields_widgets_xfa_and_signature_fields() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let path = form_pdf(dir.path(), "info.pdf", 1, |pdf| {
        let a = widget(pdf, "Tx", "a", [10, 700, 110, 720], Dictionary::new());
        let sig = widget(pdf, "Sig", "s", [10, 600, 110, 650], Dictionary::new());
        let mut parts = form(vec![a, sig], vec![a, sig]);
        parts
            .acroform
            .set("XFA", Object::Array(vec![s("template"), Object::Null]));
        parts
    });
    let (doc, _) = open(&w, path);
    let info = w.form_info(doc).unwrap();
    assert_eq!(
        (
            info.fields,
            info.widgets,
            info.xfa,
            info.has_signature_fields
        ),
        (2, 2, true, true)
    );
    let json = serde_json::to_value(info).unwrap();
    assert_eq!(json["hasSignatureFields"], true);
    let (plain, _) = open(&w, text_lines_fixture(dir.path(), 0, None));
    assert_eq!(w.form_info(plain).unwrap().fields, 0);
}

#[test]
fn hostile_forms_never_panic() {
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
            form(vec![a], vec![])
        }),
        ("parent loop", |pdf| {
            let a = pdf.new_object_id();
            pdf.set_object(a, dictionary! { "FT" => "Tx", "T" => s("a"), "Parent" => a, "Subtype" => "Widget", "Rect" => rect([1, 1, 50, 20]) });
            form(vec![a], vec![a])
        }),
        ("depth 40", |pdf| {
            let mut child = widget(pdf, "Tx", "leaf", [1, 1, 50, 20], Dictionary::new());
            let leaf = child;
            for _ in 0..40 {
                child = pdf.add_object(
                    dictionary! { "T" => s("n"), "Kids" => vec![Object::Reference(child)] },
                );
            }
            form(vec![child], vec![leaf])
        }),
        ("6000 fields", |pdf| {
            let ids: Vec<ObjectId> = (0..6000)
                .map(|i| {
                    widget(
                        pdf,
                        "Tx",
                        &format!("f{i}"),
                        [1, 1, 50, 20],
                        Dictionary::new(),
                    )
                })
                .collect();
            form(ids.clone(), ids)
        }),
        ("no rect", |pdf| {
            let a = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "T" => s("norect") });
            form(vec![a], vec![a])
        }),
        ("odd opt and value", |pdf| {
            let a = widget(
                pdf,
                "Ch",
                "odd",
                [1, 1, 50, 20],
                dictionary! { "Opt" => Object::Integer(3), "V" => Object::Integer(7) },
            );
            let b = widget(
                pdf,
                "Tx",
                "odd2",
                [1, 30, 50, 50],
                dictionary! { "V" => Object::Array(vec![Object::Integer(1)]) },
            );
            let c = widget(
                pdf,
                "Ch",
                "odd3",
                [1, 60, 50, 80],
                dictionary! { "Opt" => vec![Object::Integer(1), Object::Array(vec![s("x")])] },
            );
            form(vec![a, b, c], vec![a, b, c])
        }),
        ("fields is not an array", |pdf| {
            let mut parts = form(vec![], vec![]);
            parts.acroform.set("Fields", Object::Integer(3));
            let _ = pdf;
            parts
        }),
    ];
    for (what, make) in cases {
        let (doc, revision) = open(&w, form_pdf(dir.path(), "hostile.pdf", 1, make));
        let list = w
            .list_form_fields(doc, 0, revision)
            .unwrap_or_else(|e| panic!("{what}: {e}"));
        assert!(list.len() <= 1000, "{what}: {}", list.len());
        let info = w.form_info(doc).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert!(info.fields <= 5000, "{what}: {}", info.fields);
        for f in &list {
            assert!(
                f.rect.w >= 0.0 && f.rect.h >= 0.0 && f.rect.x.is_finite(),
                "{what}: {f:?}"
            );
        }
        if what == "odd opt and value" {
            assert_eq!(list[0].value, FieldValue::None);
            assert_eq!(list[1].value, FieldValue::None);
            assert!(list[2].options.len() <= 2);
        }
        w.close(doc).unwrap();
    }
}

#[test]
fn stale_revision_bad_page_and_no_form_are_handled() {
    let w = worker();
    let dir = tempfile::tempdir().unwrap();
    let (doc, revision) = open(&w, text_lines_fixture(dir.path(), 0, None));
    assert!(w.list_form_fields(doc, 0, revision).unwrap().is_empty());
    assert!(matches!(
        w.list_form_fields(doc, 0, revision + 1),
        Err(CoreError::Stale)
    ));
    assert!(matches!(
        w.list_form_fields(doc, 9, revision),
        Err(CoreError::PageOutOfRange { .. })
    ));
    let form = form_pdf(dir.path(), "f.pdf", 1, |pdf| {
        let a = widget(pdf, "Tx", "a", [1, 1, 50, 20], Dictionary::new());
        form(vec![a], vec![a])
    });
    let (fdoc, frev) = open(&w, form);
    assert!(matches!(
        w.list_form_fields(fdoc, 0, frev + 1),
        Err(CoreError::Stale)
    ));
}
