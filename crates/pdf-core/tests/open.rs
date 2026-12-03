mod common;

use pdf_core::CoreError;

#[test]
fn opens_three_page_fixture() {
    let w = common::worker();
    let info = w.open(common::fixture("three_pages.pdf"), None).unwrap();
    assert_eq!(info.pages.len(), 3);
    assert_eq!(
        (info.pages[0].width_pt, info.pages[0].height_pt),
        (612.0, 792.0)
    );
    assert_eq!(
        (info.pages[1].width_pt, info.pages[1].height_pt),
        (842.0, 595.0)
    );
    assert!(!info.encrypted);
}

#[test]
fn rotated_page_reports_displayed_size() {
    let info = common::worker()
        .open(common::fixture("three_pages.pdf"), None)
        .unwrap();
    assert_eq!(info.pages[2].rotation_deg, 90);
    assert_eq!(
        (info.pages[2].width_pt, info.pages[2].height_pt),
        (792.0, 612.0)
    );
}

#[test]
fn encrypted_requires_password() {
    let w = common::worker();
    assert!(matches!(
        w.open(common::fixture("encrypted.pdf"), None),
        Err(CoreError::PasswordRequired)
    ));
    assert!(matches!(
        w.open(common::fixture("encrypted.pdf"), Some("nope".into())),
        Err(CoreError::WrongPassword)
    ));
    let info = w
        .open(common::fixture("encrypted.pdf"), Some("secret".into()))
        .unwrap();
    assert!(info.encrypted);
}

#[test]
fn invalid_files_are_rejected() {
    let w = common::worker();
    assert!(matches!(
        w.open(common::fixture("not_a_pdf.pdf"), None),
        Err(CoreError::InvalidPdf(_))
    ));
    assert!(matches!(
        w.open(common::fixture("truncated.pdf"), None),
        Err(CoreError::InvalidPdf(_))
    ));
    assert!(matches!(
        w.open("/no/such/file.pdf".into(), None),
        Err(CoreError::Io(_))
    ));
}

#[test]
fn cyrillic_path_opens() {
    let (_d, p) = common::copy_to_temp("three_pages.pdf", "Мой документ тест.pdf");
    assert_eq!(common::worker().open(p, None).unwrap().pages.len(), 3);
}

#[test]
fn closed_doc_is_unknown() {
    let w = common::worker();
    let info = w.open(common::fixture("three_pages.pdf"), None).unwrap();
    w.close(info.id).unwrap();
    assert!(matches!(w.info(info.id), Err(CoreError::UnknownDoc(_))));
}

#[test]
fn worker_is_shareable_across_threads() {
    let w = common::worker();
    let handles: Vec<_> = (0..4)
        .map(|_| {
            let w = w.clone();
            std::thread::spawn(move || {
                w.open(common::fixture("three_pages.pdf"), None)
                    .unwrap()
                    .pages
                    .len()
            })
        })
        .collect();
    for h in handles {
        assert_eq!(h.join().unwrap(), 3);
    }
}

#[test]
fn owner_password_only_pdf_opens_and_reports_encrypted() {
    let info = common::worker()
        .open(common::fixture("owner_only.pdf"), None)
        .unwrap();
    assert_eq!(info.pages.len(), 3);
    assert!(info.encrypted, "owner-password-only files are encrypted");
}
