mod common;

use pdf_core::{CoreError, DocInfo};

fn sizes(i: &DocInfo) -> Vec<(f32, f32)> {
    i.pages.iter().map(|p| (p.width_pt, p.height_pt)).collect()
}

#[test]
fn delete_then_undo_redo() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap();
    assert!(!d.dirty && !d.can_undo && d.revision == 0);
    let a = w.delete_pages(d.id, vec![1]).unwrap();
    assert_eq!(sizes(&a), vec![(612.0, 792.0), (792.0, 612.0)]);
    assert!(a.dirty && a.can_undo && !a.can_redo && a.revision > d.revision);
    let b = w.undo(d.id).unwrap();
    assert_eq!(b.pages.len(), 3);
    assert!(!b.dirty && !b.can_undo && b.can_redo && b.revision > a.revision);
    let c = w.redo(d.id).unwrap();
    assert_eq!(c.pages.len(), 2);
    assert!(c.dirty);
}

#[test]
fn deleting_every_page_is_refused_and_changes_nothing() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    assert!(matches!(
        w.delete_pages(d, vec![0, 1, 2]),
        Err(CoreError::InvalidRequest(_))
    ));
    let i = w.info(d).unwrap();
    assert!(i.pages.len() == 3 && !i.dirty && !i.can_undo && i.revision == 0);
}

#[test]
fn invalid_page_lists() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    assert!(matches!(
        w.delete_pages(d, vec![]),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        w.delete_pages(d, vec![5]),
        Err(CoreError::PageOutOfRange { page: 5, count: 3 })
    ));
    assert!(matches!(
        w.delete_pages(d, vec![1, 1]),
        Err(CoreError::InvalidRequest(_))
    ));
    let i = w.info(d).unwrap();
    assert!(i.pages.len() == 3 && !i.dirty && !i.can_undo && i.revision == 0);
}

#[test]
fn search_follows_deleted_pages() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    w.delete_pages(d, vec![0]).unwrap();
    let hits = w.search(d, "alpha".into()).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].page, 1);
}

#[test]
fn new_edit_clears_redo() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    w.delete_pages(d, vec![0]).unwrap();
    assert!(w.undo(d).unwrap().can_redo);
    let i = w.delete_pages(d, vec![2]).unwrap();
    assert!(!i.can_redo && i.can_undo);
}

#[test]
fn undo_with_empty_history_is_noop() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    let i = w.undo(d).unwrap();
    assert!(i.revision == 0 && i.pages.len() == 3 && !i.dirty);
    let i = w.redo(d).unwrap();
    assert!(i.revision == 0 && i.pages.len() == 3 && !i.dirty);
}

#[test]
fn save_clears_dirty_and_undo_after_save_dirties() {
    let (dir, src) = common::copy_to_temp("three_pages.pdf", "in.pdf");
    let w = common::worker();
    let d = w.open(src, None).unwrap().id;
    assert!(w.delete_pages(d, vec![0]).unwrap().dirty);
    let dest = dir.path().join("Без имени.pdf");
    w.save_as(d, dest.clone()).unwrap();
    assert!(!w.info(d).unwrap().dirty);
    let reopened = w.open(dest, None).unwrap();
    assert_eq!(reopened.pages.len(), 2);
    let u = w.undo(d).unwrap();
    assert!(u.dirty && u.pages.len() == 3);
}

#[test]
fn encrypted_document_undo_reloads_with_password() {
    let w = common::worker();
    let d = w
        .open(common::fixture("encrypted.pdf"), Some("secret".into()))
        .unwrap()
        .id;
    w.delete_pages(d, vec![0]).unwrap();
    assert_eq!(w.undo(d).unwrap().pages.len(), 3);
    assert_eq!(w.redo(d).unwrap().pages.len(), 2);
}

#[test]
fn tiny_budget_keeps_only_newest_undo() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    w.set_undo_budget(d, 1).unwrap();
    w.delete_pages(d, vec![0]).unwrap();
    w.delete_pages(d, vec![0]).unwrap();
    let u = w.undo(d).unwrap();
    assert_eq!(u.pages.len(), 2);
    assert!(!u.can_undo);
}

#[test]
fn edits_on_unknown_doc_fail() {
    let w = common::worker();
    let bad = pdf_core::DocId(u64::MAX);
    assert!(matches!(
        w.delete_pages(bad, vec![0]),
        Err(CoreError::UnknownDoc(_))
    ));
    assert!(matches!(w.undo(bad), Err(CoreError::UnknownDoc(_))));
    assert!(matches!(w.redo(bad), Err(CoreError::UnknownDoc(_))));
    assert!(matches!(
        w.set_undo_budget(bad, 1),
        Err(CoreError::UnknownDoc(_))
    ));
}

fn rots(i: &DocInfo) -> Vec<u16> {
    i.pages.iter().map(|p| p.rotation_deg).collect()
}

/// Asserts `bad` fails with `InvalidRequest` and leaves the document exactly as it
/// was: saved bytes, pages, revision, dirty flag and undo/redo history.
fn assert_rejected_unchanged(
    w: &pdf_core::DocWorker,
    d: pdf_core::DocId,
    bad: impl FnOnce() -> pdf_core::CoreResult<DocInfo>,
) {
    let dir = tempfile::TempDir::new().unwrap();
    let before = w.info(d).unwrap();
    let a = dir.path().join("a.pdf");
    w.save_as(d, a.clone()).unwrap();
    let saved = w.info(d).unwrap();
    assert!(matches!(bad(), Err(CoreError::InvalidRequest(_))));
    let after = w.info(d).unwrap();
    let b = dir.path().join("b.pdf");
    w.save_as(d, b.clone()).unwrap();
    assert_eq!(std::fs::read(a).unwrap(), std::fs::read(b).unwrap());
    assert_eq!(sizes(&after), sizes(&before));
    assert_eq!(rots(&after), rots(&before));
    assert_eq!(after.revision, saved.revision);
    assert_eq!(after.dirty, saved.dirty);
    assert_eq!(after.can_undo, before.can_undo);
    assert_eq!(after.can_redo, before.can_redo);
}

#[test]
fn rotate_adds_quarter_turns() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    let orig = w.info(d).unwrap();
    assert_eq!(rots(&orig), vec![0, 0, 90]);
    let i = w.rotate_pages(d, vec![0], 1).unwrap();
    assert_eq!(i.pages[0].rotation_deg, 90);
    assert_eq!(sizes(&i)[0], (792.0, 612.0));
    assert!(i.dirty && i.can_undo);
    let i = w.rotate_pages(d, vec![2], -1).unwrap();
    assert_eq!(i.pages[2].rotation_deg, 0);
    assert_eq!(sizes(&i)[2], (612.0, 792.0));
    let i = w.rotate_pages(d, vec![1], 5).unwrap();
    assert_eq!(i.pages[1].rotation_deg, 90);
    w.undo(d).unwrap();
    w.undo(d).unwrap();
    let u = w.undo(d).unwrap();
    assert_eq!(sizes(&u), sizes(&orig));
    assert_eq!(rots(&u), rots(&orig));
    assert!(!u.dirty && !u.can_undo);
}

#[test]
fn rotate_several_pages_and_extreme_turns() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    let i = w.rotate_pages(d, vec![2, 0], 2).unwrap();
    assert_eq!(rots(&i), vec![180, 0, 270]);
    let i = w.rotate_pages(d, vec![1], i32::MIN).unwrap();
    assert_eq!(rots(&i), vec![180, 0, 270]);
    let i = w.rotate_pages(d, vec![1], i32::MAX).unwrap();
    assert_eq!(rots(&i), vec![180, 270, 270]);
}

#[test]
fn rotate_rejects_bad_input() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    assert_rejected_unchanged(&w, d, || w.rotate_pages(d, vec![], 1));
    assert_rejected_unchanged(&w, d, || w.rotate_pages(d, vec![0, 0], 1));
    let before = w.info(d).unwrap();
    assert!(matches!(
        w.rotate_pages(d, vec![0, 3], 1),
        Err(CoreError::PageOutOfRange { page: 3, count: 3 })
    ));
    let after = w.info(d).unwrap();
    assert_eq!(rots(&after), rots(&before));
    assert!(after.revision == before.revision && !after.can_undo);
}

#[test]
fn move_single_page_to_front() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    let i = w.move_pages(d, vec![2], 0).unwrap();
    assert_eq!(
        sizes(&i),
        vec![(792.0, 612.0), (612.0, 792.0), (842.0, 595.0)]
    );
    assert!(i.dirty && i.can_undo);
    let u = w.undo(d).unwrap();
    assert_eq!(
        sizes(&u),
        vec![(612.0, 792.0), (842.0, 595.0), (792.0, 612.0)]
    );
}

#[test]
fn move_several_pages_keeps_their_order() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    let i = w.move_pages(d, vec![2, 0], 1).unwrap();
    assert_eq!(
        sizes(&i),
        vec![(842.0, 595.0), (612.0, 792.0), (792.0, 612.0)]
    );
    let mut pages: Vec<u32> = w
        .search(d, "alpha".into())
        .unwrap()
        .iter()
        .map(|h| h.page)
        .collect();
    pages.sort_unstable();
    assert_eq!(pages, vec![1, 2]);
}

#[test]
fn move_to_current_position_still_records_undo() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    let i = w.move_pages(d, vec![1], 1).unwrap();
    assert_eq!(
        sizes(&i),
        vec![(612.0, 792.0), (842.0, 595.0), (792.0, 612.0)]
    );
    assert!(i.can_undo && i.revision == 1);
}

#[test]
fn move_rejects_destination_past_end() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    assert_rejected_unchanged(&w, d, || w.move_pages(d, vec![0], 3));
    assert_rejected_unchanged(&w, d, || w.move_pages(d, vec![0, 1], 2));
    assert_rejected_unchanged(&w, d, || w.move_pages(d, vec![0], u32::MAX));
    assert_rejected_unchanged(&w, d, || w.move_pages(d, vec![], 0));
    assert_rejected_unchanged(&w, d, || w.move_pages(d, vec![1, 1], 0));
    assert!(matches!(
        w.move_pages(d, vec![7], 0),
        Err(CoreError::PageOutOfRange { page: 7, count: 3 })
    ));
    assert!(!w.info(d).unwrap().can_undo);
}

#[test]
fn insert_blank_page_and_render_it() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    let i = w.insert_blank_page(d, 1, 300.0, 400.0).unwrap();
    assert_eq!(i.pages.len(), 4);
    assert_eq!(
        (
            i.pages[1].width_pt,
            i.pages[1].height_pt,
            i.pages[1].rotation_deg
        ),
        (300.0, 400.0, 0)
    );
    assert!(i.dirty && i.can_undo);
    let tile = w.render_tile(pdf_core::TileRequest {
        doc: d,
        page: 1,
        scale: 1.0,
        x: 0,
        y: 0,
        w: 64,
        h: 64,
    });
    assert!(tile.is_ok());
    let i = w.insert_blank_page(d, 4, 612.0, 792.0).unwrap();
    assert_eq!(i.pages.len(), 5);
    assert_eq!(sizes(&i)[4], (612.0, 792.0));
    w.undo(d).unwrap();
    assert_eq!(w.undo(d).unwrap().pages.len(), 3);
}

#[test]
fn insert_blank_accepts_size_bounds() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    let i = w.insert_blank_page(d, 0, 3.0, 14400.0).unwrap();
    assert_eq!(sizes(&i)[0], (3.0, 14400.0));
}

#[test]
fn insert_blank_rejects_bad_input() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    assert_rejected_unchanged(&w, d, || w.insert_blank_page(d, 4, 300.0, 400.0));
    assert_rejected_unchanged(&w, d, || w.insert_blank_page(d, u32::MAX, 300.0, 400.0));
    for bad in [0.0, 2.99, f32::NAN, f32::INFINITY, -300.0, 14400.5, 20000.0] {
        assert_rejected_unchanged(&w, d, || w.insert_blank_page(d, 0, bad, 400.0));
        assert_rejected_unchanged(&w, d, || w.insert_blank_page(d, 0, 300.0, bad));
    }
}
