mod common;

use common::{fixture, worker};
use pdf_core::CoreError;
use std::sync::{Mutex, MutexGuard};
use tempfile::TempDir;

/// Untitled numbers are shared by every document on the process-wide worker, so the tests
/// here, which all create untitled documents, run one at a time.
fn serial() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn close_enough(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

#[test]
fn new_document_has_requested_pages_and_sizes() {
    let _serial = serial();
    let w = worker();
    let info = w.new_document(595.28, 841.89, 3).unwrap();
    assert_eq!(info.pages.len(), 3);
    for p in &info.pages {
        assert!(close_enough(p.width_pt, 595.28) && close_enough(p.height_pt, 841.89));
        assert_eq!(p.rotation_deg, 0);
    }
    assert_eq!((info.path.clone(), info.title.as_str()), (None, "Untitled"));
    assert!(!info.dirty && !info.can_undo && info.revision == 0);
    let json = serde_json::to_value(&info).unwrap();
    assert!(json["path"].is_null());
    assert_eq!(json["title"], "Untitled");
    assert!(w.text_blocks(info.id, 0).unwrap().is_empty());
    assert!(w.search(info.id, "a".into()).unwrap().is_empty());
    w.close(info.id).unwrap();
}

#[test]
fn page_size_and_count_limits() {
    let _serial = serial();
    let w = worker();
    for (width, height, pages) in [(3.0, 3.0, 1), (14400.0, 14400.0, 1), (612.0, 792.0, 500)] {
        let info = w
            .new_document(width, height, pages)
            .unwrap_or_else(|e| panic!("{width}x{height}x{pages}: {e:?}"));
        assert_eq!(info.pages.len(), pages as usize);
        w.close(info.id).unwrap();
    }
    for (width, height, pages) in [
        (2.9, 792.0, 1),
        (612.0, 14400.1, 1),
        (f32::NAN, 792.0, 1),
        (612.0, f32::INFINITY, 1),
        (612.0, 792.0, 0),
        (612.0, 792.0, 501),
    ] {
        let result = w.new_document(width, height, pages);
        assert!(
            matches!(result, Err(CoreError::InvalidRequest(_))),
            "{width}x{height}x{pages}: {result:?}"
        );
    }
}

#[test]
fn untitled_titles_are_numbered_while_open() {
    let _serial = serial();
    let w = worker();
    let a = w.new_document(612.0, 792.0, 1).unwrap();
    let b = w.new_document(612.0, 792.0, 1).unwrap();
    assert_eq!(a.title, "Untitled");
    assert_eq!(b.title, "Untitled 2");
    w.close(a.id).unwrap();
    let c = w.new_document(612.0, 792.0, 1).unwrap();
    assert_eq!(c.title, "Untitled");
    w.close(b.id).unwrap();
    w.close(c.id).unwrap();
}

#[test]
fn save_without_path_is_refused_and_save_as_adopts_the_path() {
    let _serial = serial();
    let w = worker();
    let dir = TempDir::new().unwrap();
    let id = w.new_document(612.0, 792.0, 1).unwrap().id;
    assert!(w.rotate_pages(id, vec![0], 1).unwrap().dirty);
    match w.save(id) {
        Err(CoreError::InvalidRequest(m)) => assert!(m.contains("Save As"), "{m}"),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert!(w.info(id).unwrap().dirty);

    let dest = dir.path().join("Новый документ.pdf");
    let outcome = w.save_as(id, dest.clone()).unwrap();
    assert_eq!(outcome.backup, None);
    let info = w.info(id).unwrap();
    assert_eq!(info.path, Some(dest.clone()));
    assert_eq!(info.title, "Новый документ.pdf");
    assert!(!info.dirty);

    let reopened = w.open(dest.clone(), None).unwrap();
    assert_eq!(reopened.pages.len(), 1);
    let p = &reopened.pages[0];
    assert!(close_enough(p.width_pt, 792.0) && close_enough(p.height_pt, 612.0));
    w.close(reopened.id).unwrap();

    w.rotate_pages(id, vec![0], 1).unwrap();
    let outcome = w.save(id).unwrap();
    assert_eq!(outcome.backup, None);
    assert!(!dir.path().join("Новый документ.pdf.bak").exists());
    w.close(id).unwrap();
}

#[test]
fn undo_after_save_as_marks_dirty_and_keeps_path() {
    let _serial = serial();
    let w = worker();
    let dir = TempDir::new().unwrap();
    let id = w.new_document(612.0, 792.0, 1).unwrap().id;
    w.rotate_pages(id, vec![0], 1).unwrap();
    let dest = dir.path().join("saved.pdf");
    w.save_as(id, dest.clone()).unwrap();
    let info = w.undo(id).unwrap();
    assert!(info.dirty && info.can_redo);
    assert_eq!(info.path, Some(dest));
    assert_eq!(info.title, "saved.pdf");
    assert!(!w.redo(id).unwrap().dirty);
    w.close(id).unwrap();
}

#[test]
fn page_operations_work_on_an_untitled_document() {
    let _serial = serial();
    let w = worker();
    let dir = TempDir::new().unwrap();
    let id = w.new_document(612.0, 792.0, 2).unwrap().id;
    assert_eq!(
        w.insert_blank_page(id, 2, 595.0, 842.0)
            .unwrap()
            .pages
            .len(),
        3
    );
    assert_eq!(
        w.rotate_pages(id, vec![0], 1).unwrap().pages[0].rotation_deg,
        90
    );
    assert!(close_enough(
        w.move_pages(id, vec![2], 0).unwrap().pages[0].width_pt,
        595.0
    ));
    assert_eq!(w.delete_pages(id, vec![1]).unwrap().pages.len(), 2);
    let info = w
        .insert_pages_from_file(id, 2, fixture("three_pages.pdf"), None)
        .unwrap();
    assert_eq!(info.pages.len(), 5);

    let part = dir.path().join("part.pdf");
    assert_eq!(w.extract_pages(id, vec![0, 1], part.clone()).unwrap(), part);
    let extracted = w.open(part, None).unwrap();
    assert_eq!(extracted.pages.len(), 2);
    w.close(extracted.id).unwrap();
    let after = w.info(id).unwrap();
    assert_eq!(after.revision, info.revision);
    assert_eq!(after.pages, info.pages);
    assert_eq!((after.dirty, after.can_undo), (info.dirty, info.can_undo));

    let mut info = after;
    for _ in 0..5 {
        info = w.undo(id).unwrap();
    }
    assert_eq!(info.pages.len(), 2);
    for p in &info.pages {
        assert!(close_enough(p.width_pt, 612.0) && close_enough(p.height_pt, 792.0));
        assert_eq!(p.rotation_deg, 0);
    }
    assert!(!info.can_undo && !info.dirty);
    assert_eq!(info.path, None);
    w.close(id).unwrap();
}

#[test]
fn a_new_page_has_an_indexable_source() {
    let _serial = serial();
    let w = worker();
    let info = w.new_document(612.0, 792.0, 1).unwrap();
    assert!(w.text_blocks(info.id, 0).unwrap().is_empty());
    // Building the snapshot is read-only. Text-box tests verify indexing by inserting and reopening text.
    assert_eq!(w.source_builds(info.id).unwrap(), 1);
    w.close(info.id).unwrap();
}
