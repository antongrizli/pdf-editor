mod common;

use lopdf::{dictionary, Document, Object, Stream};
use pdf_core::CoreError;
use tempfile::tempdir;

#[test]
fn detects_scans_and_recurses_into_transformed_forms() {
    let dir = tempdir().unwrap();
    let mut pdf = Document::with_version("1.7");
    let parent = pdf.new_object_id();
    let image = pdf.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Image", "Width" => 2, "Height" => 2,
            "ColorSpace" => "DeviceGray", "BitsPerComponent" => 8,
        },
        vec![0, 128, 255, 0],
    ));
    let font = pdf.add_object(
        dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" },
    );
    let form = pdf.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
            "Resources" => dictionary! { "XObject" => dictionary! { "Im" => image } },
        },
        b"100 0 0 100 0 0 cm /Im Do".to_vec(),
    ));
    let vector_form = pdf.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
        },
        b"0 0 100 100 re f".to_vec(),
    ));
    let resources = pdf.add_object(dictionary! {
        "XObject" => dictionary! { "Im" => image, "Fm" => form, "Vector" => vector_form },
        "Font" => dictionary! { "F" => font },
    });
    let mut kids = Vec::new();
    for (index, operators) in [
        "612 0 0 792 0 0 cm /Im Do",
        "",
        "BT /F 12 Tf 20 50 Td (Live text) Tj ET",
        "q 612 0 0 792 0 0 cm /Im Do Q BT /F 12 Tf 40 50 Td 3 Tr (Hidden) Tj ET",
        "6 0 0 7 0 0 cm /Fm Do",
        "6 0 0 7 0 0 cm /Vector Do",
        "612 0 0 792 -200 0 cm /Im Do",
    ]
    .iter()
    .enumerate()
    {
        let stream = pdf.add_object(Stream::new(dictionary! {}, operators.as_bytes().to_vec()));
        let mut page = dictionary! {
            "Type" => "Page", "Parent" => parent, "Resources" => resources, "Contents" => stream,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        };
        if index == 4 {
            page.set("Rotate", 90);
            page.set(
                "CropBox",
                vec![20.into(), 30.into(), 580.into(), 690.into()],
            );
        }
        kids.push(Object::Reference(pdf.add_object(page)));
    }
    pdf.set_object(
        parent,
        dictionary! { "Type" => "Pages", "Count" => kids.len() as i64, "Kids" => kids },
    );
    let root = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => parent });
    pdf.trailer.set("Root", root);
    let path = dir.path().join("scans.pdf");
    pdf.save(&path).unwrap();

    let worker = common::worker();
    let doc = worker.open(path, None).unwrap();
    let list = worker.ocr_pages(doc.id, doc.revision).unwrap();
    assert_eq!(
        list.pages
            .iter()
            .map(|page| page.eligible)
            .collect::<Vec<_>>(),
        [true, false, false, false, true, false, false]
    );
    assert_eq!(
        worker
            .ocr_raster(doc.id, list.source, 0)
            .unwrap()
            .pixels
            .dimensions(),
        // The placeholder image holds only a few pixels, so the 100 DPI floor applies.
        (850, 1100)
    );
    let rotated = worker.ocr_raster(doc.id, list.source, 4).unwrap();
    assert_eq!(rotated.matrix, [0.0, 660.0, -560.0, 0.0, 580.0, 30.0]);
    worker.save_as(doc.id, dir.path().join("copy.pdf")).unwrap();
    assert!(matches!(
        worker.ocr_raster(doc.id, list.source, 0),
        Err(CoreError::Stale)
    ));
    assert!(matches!(
        worker.ocr_pages(doc.id, doc.revision + 1),
        Err(CoreError::Stale)
    ));
    worker.close(doc.id).unwrap();
}

#[test]
fn a_scan_edit_source_is_available_without_rasterizing() {
    let worker = common::worker();
    let doc = worker.new_document(100.0, 100.0, 1).unwrap();
    // A blank page has no scan to edit.
    assert!(matches!(
        worker.scan_edit_source(doc.id, doc.revision, 0),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        worker.scan_edit_source(doc.id, doc.revision + 1, 0),
        Err(CoreError::Stale)
    ));
    worker.close(doc.id).unwrap();
}
