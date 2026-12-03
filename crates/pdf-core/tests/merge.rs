mod common;

use pdf_core::{CoreError, DocInfo};

fn sizes(i: &DocInfo) -> Vec<(f32, f32)> {
    i.pages.iter().map(|p| (p.width_pt, p.height_pt)).collect()
}

fn assert_untouched(i: &DocInfo) {
    assert!(
        i.pages.len() == 3 && !i.dirty && !i.can_undo && !i.can_redo && i.revision == 0,
        "document changed: {i:?}"
    );
}

#[test]
fn insert_file_at_end_merges() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    let i = w
        .insert_pages_from_file(d, 3, common::fixture("three_pages.pdf"), None)
        .unwrap();
    assert_eq!(i.pages.len(), 6);
    assert!(i.dirty && i.can_undo && i.revision > 0);
    assert_eq!(w.search(d, "alpha".into()).unwrap().len(), 4);
    assert_eq!(w.undo(d).unwrap().pages.len(), 3);
}

#[test]
fn insert_file_in_middle_keeps_order() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    let i = w
        .insert_pages_from_file(d, 1, common::fixture("three_pages.pdf"), None)
        .unwrap();
    assert_eq!(
        sizes(&i),
        vec![
            (612.0, 792.0),
            (612.0, 792.0),
            (842.0, 595.0),
            (792.0, 612.0),
            (842.0, 595.0),
            (792.0, 612.0)
        ]
    );
}

#[test]
fn insert_encrypted_source_needs_password() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    let src = common::fixture("encrypted.pdf");
    assert!(matches!(
        w.insert_pages_from_file(d, 3, src.clone(), None),
        Err(CoreError::PasswordRequired)
    ));
    assert!(matches!(
        w.insert_pages_from_file(d, 3, src.clone(), Some("nope".into())),
        Err(CoreError::WrongPassword)
    ));
    assert_untouched(&w.info(d).unwrap());
    let i = w
        .insert_pages_from_file(d, 3, src, Some("secret".into()))
        .unwrap();
    assert_eq!(i.pages.len(), 6);
}

#[test]
fn failed_insert_leaves_document_unchanged() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    for name in ["not_a_pdf.pdf", "truncated.pdf"] {
        let r = w.insert_pages_from_file(d, 3, common::fixture(name), None);
        assert!(matches!(r, Err(CoreError::InvalidPdf(_))), "{name}: {r:?}");
        assert_untouched(&w.info(d).unwrap());
    }
    // A missing source and an out-of-range position change nothing either.
    assert!(matches!(
        w.insert_pages_from_file(d, 3, common::fixture("missing.pdf"), None),
        Err(CoreError::Io(_))
    ));
    assert!(matches!(
        w.insert_pages_from_file(d, 4, common::fixture("three_pages.pdf"), None),
        Err(CoreError::InvalidRequest(_))
    ));
    assert_untouched(&w.info(d).unwrap());
}

#[test]
fn extract_writes_selected_pages_in_document_order() {
    let w = common::worker();
    let (dir, path) = common::copy_to_temp("three_pages.pdf", "doc.pdf");
    let d = w.open(path, None).unwrap().id;
    let dest = dir.path().join("Выдержка.pdf");
    assert_eq!(w.extract_pages(d, vec![2, 0], dest.clone()).unwrap(), dest);
    let out = w.open(dest, None).unwrap();
    assert_eq!(sizes(&out), vec![(612.0, 792.0), (792.0, 612.0)]);
    assert_untouched(&w.info(d).unwrap());
}

#[test]
fn extract_refuses_to_overwrite_open_document() {
    let w = common::worker();
    let (_dir, path) = common::copy_to_temp("three_pages.pdf", "doc.pdf");
    let before = std::fs::read(&path).unwrap();
    let d = w.open(path.clone(), None).unwrap().id;
    assert!(matches!(
        w.extract_pages(d, vec![0], path.clone()),
        Err(CoreError::InvalidRequest(_))
    ));
    assert_eq!(std::fs::read(&path).unwrap(), before);
    assert_untouched(&w.info(d).unwrap());
}

#[test]
fn extract_to_missing_folder_leaves_nothing() {
    let w = common::worker();
    let (dir, path) = common::copy_to_temp("three_pages.pdf", "doc.pdf");
    let d = w.open(path, None).unwrap().id;
    let entries = || {
        let mut v: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        v.sort();
        v
    };
    let before = entries();
    let r = w.extract_pages(d, vec![0], dir.path().join("nope").join("x.pdf"));
    assert!(matches!(r, Err(CoreError::Io(_))), "{r:?}");
    assert_eq!(entries(), before);
    assert_untouched(&w.info(d).unwrap());
}

#[test]
fn extract_rejects_bad_page_lists() {
    let w = common::worker();
    let (dir, path) = common::copy_to_temp("three_pages.pdf", "doc.pdf");
    let d = w.open(path, None).unwrap().id;
    let dest = dir.path().join("x.pdf");
    assert!(matches!(
        w.extract_pages(d, vec![], dest.clone()),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        w.extract_pages(d, vec![3], dest.clone()),
        Err(CoreError::PageOutOfRange { page: 3, count: 3 })
    ));
    assert!(!dest.exists());
}
