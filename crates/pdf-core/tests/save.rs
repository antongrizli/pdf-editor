mod common;

use pdf_core::{CoreError, TileRequest};

#[test]
fn save_as_round_trips() {
    let (dir, src) = common::copy_to_temp("three_pages.pdf", "in.pdf");
    let w = common::worker();
    let d = w.open(src, None).unwrap().id;
    let dest = dir.path().join("Копия файла.pdf");
    let out = w.save_as(d, dest.clone()).unwrap();
    assert_eq!(out.path, dest);
    assert!(out.backup.is_none());
    assert_eq!(w.info(d).unwrap().path, Some(dest.clone()));
    let d2 = w.open(dest, None).unwrap().id;
    assert_eq!(w.search(d2, "beta".into()).unwrap().len(), 2);
}

#[test]
fn save_as_onto_itself_keeps_doc_usable() {
    let (_dir, src) = common::copy_to_temp("three_pages.pdf", "self.pdf");
    let w = common::worker();
    let d = w.open(src.clone(), None).unwrap().id;
    w.save_as(d, src.clone()).unwrap();
    assert_eq!(w.search(d, "beta".into()).unwrap().len(), 2);
    assert!(w
        .render_tile(TileRequest {
            doc: d,
            page: 1,
            scale: 1.0,
            x: 0,
            y: 0,
            w: 64,
            h: 64
        })
        .is_ok());
    assert_eq!(w.open(src.clone(), None).unwrap().pages.len(), 3);
    w.save_as(d, src.clone()).unwrap();
    w.save(d).unwrap();
    assert_eq!(w.open(src, None).unwrap().pages.len(), 3);
}

#[test]
fn save_creates_backup_once() {
    let (dir, src) = common::copy_to_temp("three_pages.pdf", "doc.pdf");
    let original = std::fs::read(&src).unwrap();
    let w = common::worker();
    let d = w.open(src, None).unwrap().id;
    let bak = dir.path().join("doc.pdf.bak");
    assert_eq!(w.save(d).unwrap().backup, Some(bak.clone()));
    assert_eq!(std::fs::read(&bak).unwrap(), original);
    std::fs::write(&bak, b"sentinel").unwrap();
    assert_eq!(w.save(d).unwrap().backup, None);
    assert_eq!(std::fs::read(&bak).unwrap(), b"sentinel");
}

#[cfg(unix)]
#[test]
fn failed_save_leaves_no_partial_files() {
    let (dir, src) = common::copy_to_temp("three_pages.pdf", "ro.pdf");
    let w = common::worker();
    let d = w.open(src, None).unwrap().id;
    let locked = dir.path().join("locked");
    std::fs::create_dir(&locked).unwrap();
    std::fs::set_permissions(&locked, std::os::unix::fs::PermissionsExt::from_mode(0o500)).unwrap();
    assert!(matches!(
        w.save_as(d, locked.join("x.pdf")),
        Err(CoreError::Io(_))
    ));
    assert_eq!(std::fs::read_dir(&locked).unwrap().count(), 0);
}

#[test]
fn encrypted_save_reports_encryption_status() {
    let (dir, src) = common::copy_to_temp("encrypted.pdf", "enc.pdf");
    let w = common::worker();
    let d = w.open(src, Some("secret".into())).unwrap().id;
    let dest = dir.path().join("out.pdf");
    let out = w.save_as(d, dest.clone()).unwrap();
    let reopened_without_password = w.open(dest.clone(), None).is_ok();
    // Observed PDFium behaviour (checked empirically): FPDF_SaveAsCopy on a document opened with the
    // user password keeps the original security handler, so the saved copy is still password
    // protected. Reopening it without a password fails and encryption_dropped is false. Both values
    // are pinned (not derived from each other) so a change in PDFium or in our detection is caught.
    assert!(
        !out.encryption_dropped,
        "encryption_dropped should be false"
    );
    assert!(
        !reopened_without_password,
        "output should still require a password"
    );
    assert_eq!(out.encryption_dropped, reopened_without_password);
    assert!(
        w.open(dest, Some("secret".into())).is_ok(),
        "output opens with the original password"
    );
}

#[cfg(unix)]
fn mode(p: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(p).unwrap().permissions().mode() & 0o777
}

#[cfg(unix)]
#[test]
fn save_preserves_file_mode() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, src) = common::copy_to_temp("three_pages.pdf", "private.pdf");
    std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o600)).unwrap();
    let w = common::worker();
    let d = w.open(src.clone(), None).unwrap().id;
    w.save(d).unwrap();
    assert_eq!(mode(&src), 0o600);

    let dest = dir.path().join("existing.pdf");
    std::fs::write(&dest, b"old").unwrap();
    std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o640)).unwrap();
    w.save_as(d, dest.clone()).unwrap();
    assert_eq!(mode(&dest), 0o640);
}

#[cfg(unix)]
#[test]
fn failed_backup_aborts_save_without_leftovers() {
    use std::os::unix::fs::PermissionsExt;
    let (dir, src) = common::copy_to_temp("three_pages.pdf", "nobak.pdf");
    let original = std::fs::read(&src).unwrap();
    let w = common::worker();
    let d = w.open(src.clone(), None).unwrap().id;
    // Unreadable source makes the backup copy fail (the open handle is unaffected).
    std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o000)).unwrap();
    let result = w.save(d);
    std::fs::set_permissions(&src, std::fs::Permissions::from_mode(0o600)).unwrap();
    assert!(matches!(result, Err(CoreError::Io(_))));
    assert_eq!(std::fs::read(&src).unwrap(), original);
    let names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, vec![std::ffi::OsString::from("nobak.pdf")]);
}

#[test]
fn owner_only_save_reports_encryption_kept() {
    let (dir, src) = common::copy_to_temp("owner_only.pdf", "owner.pdf");
    let w = common::worker();
    let d = w.open(src, None).unwrap().id;
    let dest = dir.path().join("out.pdf");
    let out = w.save_as(d, dest.clone()).unwrap();
    let reopened = w.open(dest, None).unwrap();
    // Pin the observed PDFium behaviour (as M0 did for encrypted.pdf), and keep both values consistent.
    assert_eq!(out.encryption_dropped, !reopened.encrypted);
    assert!(!out.encryption_dropped);
}
