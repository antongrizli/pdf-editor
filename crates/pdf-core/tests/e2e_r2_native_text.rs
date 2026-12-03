mod e2e_support;

use std::path::{Path, PathBuf};
use std::sync::{atomic::AtomicBool, Arc};

use lopdf::{dictionary, Document, Object, Stream};
use pdf_core::{ComplexReason, CoreError, OcrPageResult, TextBlock};
use tempfile::TempDir;

fn block_text(block: &TextBlock) -> String {
    block
        .content
        .paragraphs
        .iter()
        .map(|p| p.runs.iter().map(|r| r.text.as_str()).collect::<String>())
        .collect::<Vec<_>>()
        .join("\n")
}

fn build_7_page_mixed_matrix_pdf(dir: &Path, name: &str) -> PathBuf {
    let mut pdf = Document::with_version("1.7");
    let parent = pdf.new_object_id();
    let image = pdf.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => 2,
            "Height" => 2,
            "ColorSpace" => "DeviceGray",
            "BitsPerComponent" => 8,
        },
        vec![0, 128, 255, 0],
    ));
    let font = pdf.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let form = pdf.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
            "Resources" => dictionary! { "XObject" => dictionary! { "Im" => image } },
        },
        b"100 0 0 100 0 0 cm /Im Do".to_vec(),
    ));
    let vector_form = pdf.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
        },
        b"0 0 100 100 re f".to_vec(),
    ));
    let resources = pdf.add_object(dictionary! {
        "XObject" => dictionary! { "Im" => image, "Fm" => form, "Vector" => vector_form },
        "Font" => dictionary! { "F" => font },
    });

    let mut kids = Vec::new();
    for (index, ops) in [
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
        let stream = pdf.add_object(Stream::new(dictionary! {}, ops.as_bytes().to_vec()));
        let mut page = dictionary! {
            "Type" => "Page",
            "Parent" => parent,
            "Resources" => resources,
            "Contents" => stream,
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
    let path = dir.join(name);
    pdf.save(&path).expect("save 7p matrix");
    path
}

fn build_220_line_plus_overprint_pdf(dir: &Path, name: &str) -> PathBuf {
    let mut pdf = Document::with_version("1.7");
    let pages_id = pdf.new_object_id();
    let font = pdf.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });

    let mut ops = String::new();
    for i in 0..220usize {
        let y = 5100 - (i as i64) * 22;
        ops.push_str(&format!(
            "BT /F 12 Tf 72 {y} Td (Unique line item {i:03} beta) Tj ET\n"
        ));
    }
    // One overprinted line at y = 100 (dx = 0.4 pt within 0.25 * 12 = 3.0 pt)
    ops.push_str("BT /F 12 Tf 72 100 Td (Overprint Stress Target) Tj ET\n");
    ops.push_str("BT /F 12 Tf 72.40 100 Td (Overprint Stress Target) Tj ET\n");

    let contents = pdf.add_object(Stream::new(dictionary! {}, ops.into_bytes()));
    let page = pdf.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => pages_id,
        "MediaBox" => vec![0.into(), 0.into(), 612.into(), 5200.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "F" => font } },
        "Contents" => contents,
    });
    pdf.set_object(
        pages_id,
        dictionary! { "Type" => "Pages", "Kids" => vec![Object::Reference(page)], "Count" => 1 },
    );
    let root = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    pdf.trailer.set("Root", root);
    let path = dir.join(name);
    pdf.save(&path).expect("save 220 line pdf");
    path
}

fn build_30_page_mixed_pdf(dir: &Path, name: &str) -> PathBuf {
    let mut pdf = Document::with_version("1.7");
    let parent = pdf.new_object_id();
    let image = pdf.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => 2,
            "Height" => 2,
            "ColorSpace" => "DeviceGray",
            "BitsPerComponent" => 8,
        },
        vec![240, 230, 220, 210],
    ));
    let font = pdf.add_object(dictionary! {
        "Type" => "Font",
        "Subtype" => "Type1",
        "BaseFont" => "Helvetica",
    });
    let vector_form = pdf.add_object(Stream::new(
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Form",
            "BBox" => vec![0.into(), 0.into(), 100.into(), 100.into()],
        },
        b"0 0 100 100 re f".to_vec(),
    ));
    let resources = pdf.add_object(dictionary! {
        "XObject" => dictionary! { "Im" => image, "Vector" => vector_form },
        "Font" => dictionary! { "F" => font },
    });

    let mut kids = Vec::with_capacity(30);
    for i in 0..30usize {
        let (ops, rot) = match i % 5 {
            0 => (
                format!("BT /F 12 Tf 72 700 Td (Native Heading {i}) Tj ET\nBT /F 12 Tf 72 640 Td (Row {i} colA) Tj ET"),
                0,
            ),
            1 => ("612 0 0 792 0 0 cm /Im Do".to_owned(), 0),
            2 => (format!("BT /F 12 Tf 72 700 Td (Rotated Native {i}) Tj ET"), 90),
            3 => ("6 0 0 7 0 0 cm /Vector Do".to_owned(), 0),
            _ => (
                format!("q 612 0 0 792 0 0 cm /Im Do Q BT /F 12 Tf 40 50 Td 3 Tr (Hidden {i}) Tj ET"),
                0,
            ),
        };
        let stream = pdf.add_object(Stream::new(dictionary! {}, ops.into_bytes()));
        let mut page = dictionary! {
            "Type" => "Page",
            "Parent" => parent,
            "Resources" => resources,
            "Contents" => stream,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        };
        if rot != 0 {
            page.set("Rotate", rot);
        }
        kids.push(Object::Reference(pdf.add_object(page)));
    }
    pdf.set_object(
        parent,
        dictionary! { "Type" => "Pages", "Count" => kids.len() as i64, "Kids" => kids },
    );
    let root = pdf.add_object(dictionary! { "Type" => "Catalog", "Pages" => parent });
    pdf.trailer.set("Root", root);
    let path = dir.join(name);
    pdf.save(&path).expect("save 30p mixed");
    path
}

// ---------------------------------------------------------------------------
// F14 — Native text detection & scan-eligibility deduplication (5 T1 + 5 T2)
// ---------------------------------------------------------------------------

#[test]
fn f14_t1_text_blocks_and_text_tables_parity_and_cell_mapping() {
    let w = e2e_support::worker();
    let doc = w
        .open(e2e_support::fixture("text_blocks.pdf"), None)
        .expect("open text_blocks.pdf");
    let blocks = w.text_blocks(doc.id, 0).expect("text_blocks");
    let tables = w.text_tables(doc.id, 0).expect("text_tables");
    assert_eq!(tables.len(), 1);
    let table = &tables[0];
    assert_eq!((table.rows, table.cols), (3, 3));
    assert_eq!(table.cells.len(), 9);

    let cell_texts: Vec<String> = table
        .cells
        .iter()
        .map(|cell| {
            let b = blocks
                .iter()
                .find(|blk| blk.id == cell.block)
                .expect("cell block must exist in text_blocks");
            assert!(b.editable);
            block_text(b).trim().to_string()
        })
        .collect();
    assert_eq!(
        cell_texts,
        ["Name", "Qty", "Price", "Apple", "3", "1.20", "Pear", "5", "0.80"]
    );
    assert_eq!(
        w.text_tables(doc.id, 0).expect("repeat text_tables"),
        tables
    );
    assert_eq!(
        w.text_blocks(doc.id, 0).expect("repeat text_blocks"),
        blocks
    );
    let _ = w.close(doc.id);
}

#[test]
fn f14_t1_source_builds_cache_hits_across_repeated_blocks_and_tables() {
    let w = e2e_support::worker();
    let doc = w
        .open(e2e_support::fixture("text_blocks.pdf"), None)
        .expect("open");
    assert_eq!(w.source_builds(doc.id).expect("source_builds"), 0);

    let b0 = w.text_blocks(doc.id, 0).expect("tb p0");
    let t0 = w.text_tables(doc.id, 0).expect("tt p0");
    let _b1 = w.text_blocks(doc.id, 1).expect("tb p1");
    let _t1 = w.text_tables(doc.id, 1).expect("tt p1");
    assert_eq!(w.text_blocks(doc.id, 0).expect("tb p0 repeat"), b0);
    assert_eq!(w.text_tables(doc.id, 0).expect("tt p0 repeat"), t0);
    assert_eq!(w.source_builds(doc.id).expect("source_builds"), 1);

    let rotated = w.rotate_pages(doc.id, vec![2], 1).expect("rotate page 2");
    assert_eq!(rotated.revision, doc.revision + 1);
    w.text_blocks(doc.id, 0).expect("tb after rotate");
    w.text_tables(doc.id, 0).expect("tt after rotate");
    assert_eq!(w.source_builds(doc.id).expect("source_builds"), 2);

    let edited = w
        .insert_text_block(
            doc.id,
            3,
            rotated.revision,
            e2e_support::rect(72.0, 500.0, 200.0, 30.0),
            e2e_support::para_doc("Inserted cache bust"),
        )
        .expect("insert")
        .info;
    w.text_tables(doc.id, 0).expect("tt after insert");
    assert_eq!(w.source_builds(doc.id).expect("source_builds"), 3);

    let undone = w.undo(edited.id).expect("undo");
    assert_eq!(undone.revision, edited.revision + 1);
    w.text_blocks(doc.id, 0).expect("tb after undo");
    assert_eq!(w.source_builds(doc.id).expect("source_builds"), 4);
    let _ = w.close(doc.id);
}

#[test]
fn f14_t1_overprinted_text_triggers_duplicated_text_while_distant_does_not() {
    let w = e2e_support::worker();
    let dir = TempDir::new().expect("tempdir");

    let dup_path =
        e2e_support::overprinted_native_pdf(dir.path(), "dup.pdf", "Overprint 0417", 0.5);
    let dup_doc = w.open(dup_path, None).expect("open dup");
    let dup_blocks = w.text_blocks(dup_doc.id, 0).expect("tb dup");
    assert!(!dup_blocks.is_empty());
    assert!(
        dup_blocks[0]
            .reasons
            .contains(&ComplexReason::DuplicatedText),
        "expected DuplicatedText: {:?}",
        dup_blocks[0].reasons
    );
    assert!(!dup_blocks[0].editable);
    let _ = w.close(dup_doc.id);

    let sep_path =
        e2e_support::overprinted_native_pdf(dir.path(), "sep.pdf", "Separate 0417", 10.0);
    let sep_doc = w.open(sep_path, None).expect("open sep");
    let sep_blocks = w.text_blocks(sep_doc.id, 0).expect("tb sep");
    assert!(!sep_blocks.is_empty());
    for b in &sep_blocks {
        assert!(!b.reasons.contains(&ComplexReason::DuplicatedText), "{b:?}");
        assert!(b.editable, "{b:?}");
    }
    let _ = w.close(sep_doc.id);
}

#[test]
fn f14_t1_ocr_pages_and_scan_edit_pages_on_mixed_7_page_matrix() {
    let w = e2e_support::worker();
    let dir = TempDir::new().expect("tempdir");
    let path = build_7_page_mixed_matrix_pdf(dir.path(), "matrix7.pdf");
    let doc = w.open(path, None).expect("open matrix7");

    let ocr_list = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages");
    let edit_list = w
        .scan_edit_pages(doc.id, doc.revision)
        .expect("scan_edit_pages");
    let expected = [true, false, false, false, true, false, false];
    assert_eq!(
        ocr_list
            .pages
            .iter()
            .map(|p| p.eligible)
            .collect::<Vec<_>>(),
        expected
    );
    assert_eq!(
        edit_list
            .pages
            .iter()
            .map(|p| p.eligible)
            .collect::<Vec<_>>(),
        expected
    );
    let _ = w.close(doc.id);
}

#[test]
fn f14_t1_encrypted_user_password_pdf_blocks_tables_and_eligibility() {
    let w = e2e_support::worker();
    let plain_doc = w
        .open(e2e_support::fixture("text_blocks.pdf"), None)
        .expect("open plain");
    let plain_blocks = w.text_blocks(plain_doc.id, 0).expect("plain blocks");
    let plain_tables = w.text_tables(plain_doc.id, 0).expect("plain tables");
    let _ = w.close(plain_doc.id);

    let enc_doc = w
        .open(
            e2e_support::fixture("text_encrypted.pdf"),
            Some("secret".into()),
        )
        .expect("open encrypted");
    assert!(enc_doc.encrypted);
    let enc_blocks = w.text_blocks(enc_doc.id, 0).expect("enc blocks");
    let enc_tables = w.text_tables(enc_doc.id, 0).expect("enc tables");
    assert_eq!(enc_blocks, plain_blocks);
    assert_eq!(enc_tables, plain_tables);
    assert_eq!(w.source_builds(enc_doc.id).expect("source_builds"), 1);

    let ocr_list = w
        .ocr_pages(enc_doc.id, enc_doc.revision)
        .expect("ocr_pages");
    let edit_list = w
        .scan_edit_pages(enc_doc.id, enc_doc.revision)
        .expect("scan_edit_pages");
    assert!(ocr_list.pages.iter().all(|p| !p.eligible));
    assert!(edit_list.pages.iter().all(|p| !p.eligible));
    let _ = w.close(enc_doc.id);
}

#[test]
fn f14_t2_has_overprinted_copy_multi_show_stress_200_lines() {
    let w = e2e_support::worker();
    let dir = TempDir::new().expect("tempdir");
    let path = build_220_line_plus_overprint_pdf(dir.path(), "stress220.pdf");
    let doc = w.open(path, None).expect("open stress220");
    let blocks = w.text_blocks(doc.id, 0).expect("text_blocks 220");

    let dup_blocks: Vec<_> = blocks
        .iter()
        .filter(|b| b.reasons.contains(&ComplexReason::DuplicatedText))
        .collect();
    assert_eq!(
        dup_blocks.len(),
        1,
        "expected exactly 1 DuplicatedText block"
    );
    assert!(block_text(dup_blocks[0]).contains("Overprint Stress Target"));
    assert!(!dup_blocks[0].editable);

    let editable_count = blocks
        .iter()
        .filter(|b| block_text(b).contains("Unique line item"))
        .inspect(|b| {
            assert!(
                !b.reasons.contains(&ComplexReason::DuplicatedText),
                "unexpected DuplicatedText on {b:?}"
            );
            assert!(b.editable, "expected editable unique block: {b:?}");
        })
        .count();
    assert_eq!(editable_count, 220);
    let _ = w.close(doc.id);
}

#[test]
fn f14_t2_owner_only_encrypted_pdf_degrades_gracefully_across_apis() {
    let w = e2e_support::worker();
    let doc = w
        .open(e2e_support::fixture("owner_only.pdf"), None)
        .expect("open owner_only");
    assert!(doc.encrypted);

    let blocks = w.text_blocks(doc.id, 0).expect("owner_only text_blocks");
    assert!(!blocks.is_empty());
    assert!(blocks
        .iter()
        .any(|b| block_text(b).contains("Page one alpha")));
    let _tables = w.text_tables(doc.id, 0).expect("owner_only text_tables");
    let ocr = w
        .ocr_pages(doc.id, doc.revision)
        .expect("owner_only ocr_pages");
    let edit = w
        .scan_edit_pages(doc.id, doc.revision)
        .expect("owner_only scan_edit_pages");
    assert_eq!(ocr.pages.len(), doc.pages.len());
    assert_eq!(edit.pages.len(), doc.pages.len());
    let _ = w.close(doc.id);
}

#[test]
fn f14_t2_corrupted_and_truncated_pdfs_rejected_and_worker_stays_healthy() {
    let w = e2e_support::worker();
    for bad in ["not_a_pdf.pdf", "truncated.pdf"] {
        let res = w.open(e2e_support::fixture(bad), None);
        assert!(
            matches!(res, Err(CoreError::InvalidPdf(_))),
            "expected InvalidPdf for {bad}, got {res:?}"
        );
    }

    let healthy = w
        .open(e2e_support::fixture("text_blocks.pdf"), None)
        .expect("worker still healthy");
    let blocks = w.text_blocks(healthy.id, 0).expect("tb");
    let tables = w.text_tables(healthy.id, 0).expect("tt");
    let ocr = w
        .ocr_pages(healthy.id, healthy.revision)
        .expect("ocr_pages");
    let edit = w
        .scan_edit_pages(healthy.id, healthy.revision)
        .expect("scan_edit_pages");
    assert!(!blocks.is_empty());
    assert_eq!(tables.len(), 1);
    assert!(ocr.pages.iter().all(|p| !p.eligible));
    assert!(edit.pages.iter().all(|p| !p.eligible));
    let _ = w.close(healthy.id);
}

#[test]
fn f14_t2_scan_edit_pages_diverges_from_ocr_pages_after_commit_searchable() {
    let w = e2e_support::worker();
    let (doc, lines) = e2e_support::tinted_multiline_scan(&w, [229, 215, 184], false);

    let before_ocr = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages before");
    let before_edit = w
        .scan_edit_pages(doc.id, doc.revision)
        .expect("scan_edit_pages before");
    assert!(before_ocr.pages[0].eligible);
    assert!(before_edit.pages[0].eligible);

    let after = w
        .commit_searchable(
            doc.id,
            before_ocr.source,
            vec![OcrPageResult {
                page: 0,
                lines: vec![lines[0].clone()],
            }],
            Arc::new(AtomicBool::new(false)),
        )
        .expect("commit_searchable");

    let after_ocr = w
        .ocr_pages(doc.id, after.revision)
        .expect("ocr_pages after");
    let after_edit = w
        .scan_edit_pages(doc.id, after.revision)
        .expect("scan_edit_pages after");
    assert!(!after_ocr.pages[0].eligible);
    assert!(after_edit.pages[0].eligible);

    let blocks = w.text_blocks(doc.id, 0).expect("text_blocks after ocr");
    assert_eq!(blocks.len(), 1);
    assert!(blocks[0].reasons.contains(&ComplexReason::InvisibleText));
    assert!(blocks[0].scan_patch.is_some());
    assert!(!blocks[0].editable);
    let _ = w.close(doc.id);
}

#[test]
fn f14_t2_repeated_eligibility_and_native_detection_across_30_page_mixed_doc() {
    let w = e2e_support::worker();
    let dir = TempDir::new().expect("tempdir");
    let path = build_30_page_mixed_pdf(dir.path(), "mixed30.pdf");
    let doc = w.open(path, None).expect("open mixed30");
    assert_eq!(doc.pages.len(), 30);

    let ocr_a = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages 1");
    let ocr_b = w.ocr_pages(doc.id, doc.revision).expect("ocr_pages 2");
    let edit_a = w
        .scan_edit_pages(doc.id, doc.revision)
        .expect("scan_edit_pages 1");
    let edit_b = w
        .scan_edit_pages(doc.id, doc.revision)
        .expect("scan_edit_pages 2");

    for p in 0..30usize {
        let expected_eligible = p % 5 == 1;
        assert_eq!(ocr_a.pages[p].eligible, expected_eligible, "ocr page {p}");
        assert_eq!(ocr_b.pages[p].eligible, expected_eligible, "ocr2 page {p}");
        assert_eq!(edit_a.pages[p].eligible, expected_eligible, "edit page {p}");
        assert_eq!(
            edit_b.pages[p].eligible, expected_eligible,
            "edit2 page {p}"
        );
    }

    let mut first_blocks = Vec::with_capacity(30);
    let mut first_tables = Vec::with_capacity(30);
    for p in 0..30u32 {
        let blocks = w.text_blocks(doc.id, p).expect("tb");
        let tables = w.text_tables(doc.id, p).expect("tt");
        match p % 5 {
            0 => assert!(blocks
                .iter()
                .any(|b| b.editable && block_text(b).contains("Native Heading"))),
            1 | 3 => assert!(blocks.is_empty(), "expected no text blocks on page {p}"),
            2 => assert!(blocks.iter().any(|b| !b.editable
                && b.reasons.contains(&ComplexReason::Rotated)
                && block_text(b).contains("Rotated Native"))),
            _ => assert!(blocks
                .iter()
                .any(|b| b.reasons.contains(&ComplexReason::InvisibleText))),
        }
        first_blocks.push(blocks);
        first_tables.push(tables);
    }

    for p in 0..30u32 {
        assert_eq!(
            w.text_blocks(doc.id, p).expect("tb2"),
            first_blocks[p as usize]
        );
        assert_eq!(
            w.text_tables(doc.id, p).expect("tt2"),
            first_tables[p as usize]
        );
    }
    assert!(
        w.source_builds(doc.id).expect("source_builds") <= 1,
        "expected cached lopdf source across 30-page inspection"
    );
    let _ = w.close(doc.id);
}
