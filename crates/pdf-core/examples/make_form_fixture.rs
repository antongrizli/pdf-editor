//! Writes `tests/fixtures/form.pdf`: one page with a text field, a checkbox, a radio group, a
//! dropdown and a list box. Run: `cargo run -p pdf-core --example make_form_fixture`.

use lopdf::{dictionary, Dictionary, Document, Object, Stream};

fn rect(v: [i64; 4]) -> Object {
    Object::Array(v.iter().map(|n| Object::Integer(*n)).collect())
}

fn s(text: &str) -> Object {
    Object::string_literal(text)
}

fn main() {
    let mut pdf = Document::with_version("1.7");
    let pages = pdf.new_object_id();
    let helv = pdf.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Name" => "Helv" });
    let contents = pdf.add_object(Stream::new(
        dictionary! {},
        b"BT /Helv 12 Tf 72 740 Td (Name) Tj 0 -40 Td (Agree) Tj 0 -40 Td (Choice A / B) Tj 0 -40 Td (Country) Tj 0 -40 Td (Colour) Tj ET".to_vec(),
    ));
    let state = |pdf: &mut Document, body: &str| {
        pdf.add_object(Stream::new(
            dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => rect([0, 0, 16, 16]) },
            body.as_bytes().to_vec(),
        ))
    };
    let widget = |pdf: &mut Document, ft: &str, t: &str, r: [i64; 4], extra: Dictionary| {
        let mut d = dictionary! { "Type" => "Annot", "Subtype" => "Widget", "FT" => ft, "T" => s(t), "Rect" => rect(r),
        "F" => 4, "DA" => s("/Helv 12 Tf 0 g"), "MK" => dictionary! { "BC" => vec![Object::Real(0.0)] } };
        for (k, v) in extra.iter() {
            d.set(k.clone(), v.clone());
        }
        pdf.add_object(d)
    };
    let name = widget(
        &mut pdf,
        "Tx",
        "name",
        [160, 736, 360, 756],
        Dictionary::new(),
    );
    let (yes, off) = (
        state(&mut pdf, "0 g 3 3 10 10 re f"),
        state(&mut pdf, "q Q"),
    );
    let agree = widget(
        &mut pdf,
        "Btn",
        "agree",
        [160, 696, 176, 712],
        dictionary! {
        "AP" => dictionary! { "N" => dictionary! { "Yes" => yes, "Off" => off } }, "AS" => Object::Name(b"Off".to_vec()) },
    );
    let group = pdf.new_object_id();
    let (a_on, a_off, b_on, b_off) = (
        state(&mut pdf, "0 g 3 3 10 10 re f"),
        state(&mut pdf, "q Q"),
        state(&mut pdf, "0 g 3 3 10 10 re f"),
        state(&mut pdf, "q Q"),
    );
    let ra = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Widget", "Parent" => group, "F" => 4,
        "Rect" => rect([160, 656, 176, 672]), "AP" => dictionary! { "N" => dictionary! { "A" => a_on, "Off" => a_off } },
        "AS" => Object::Name(b"Off".to_vec()) });
    let rb = pdf.add_object(dictionary! { "Type" => "Annot", "Subtype" => "Widget", "Parent" => group, "F" => 4,
        "Rect" => rect([200, 656, 216, 672]), "AP" => dictionary! { "N" => dictionary! { "B" => b_on, "Off" => b_off } },
        "AS" => Object::Name(b"Off".to_vec()) });
    pdf.set_object(
        group,
        dictionary! { "FT" => "Btn", "Ff" => 1 << 15, "T" => s("choice"),
        "Kids" => vec![Object::Reference(ra), Object::Reference(rb)] },
    );
    let country = widget(
        &mut pdf,
        "Ch",
        "country",
        [160, 616, 360, 636],
        dictionary! { "Ff" => 1 << 17,
        "Opt" => Object::Array(vec![s("Poland"), s("Germany"), s("France")]) },
    );
    let colour = widget(
        &mut pdf,
        "Ch",
        "colour",
        [160, 540, 360, 600],
        dictionary! {
        "Opt" => Object::Array(vec![
            Object::Array(vec![s("r"), s("Red")]), Object::Array(vec![s("g"), s("Green")]),
            Object::Array(vec![s("b"), s("Blue")]), Object::Array(vec![s("y"), s("Yellow")]),
        ]) },
    );
    let page = pdf.add_object(dictionary! {
        "Type" => "Page", "Parent" => pages, "MediaBox" => rect([0, 0, 612, 792]),
        "Resources" => dictionary! { "Font" => dictionary! { "Helv" => helv } }, "Contents" => contents,
        "Annots" => vec![Object::Reference(name), Object::Reference(agree), Object::Reference(ra), Object::Reference(rb),
            Object::Reference(country), Object::Reference(colour)],
    });
    pdf.set_object(
        pages,
        dictionary! { "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1 },
    );
    let form = dictionary! {
        "Fields" => vec![Object::Reference(name), Object::Reference(agree), Object::Reference(group),
            Object::Reference(country), Object::Reference(colour)],
        "DA" => s("/Helv 0 Tf 0 g"),
        "DR" => dictionary! { "Font" => dictionary! { "Helv" => helv } },
    };
    let root =
        pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages, "AcroForm" => form });
    pdf.trailer.set("Root", root);
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/form.pdf");
    pdf.save(&out).unwrap();
    println!("wrote {}", out.display());
}
