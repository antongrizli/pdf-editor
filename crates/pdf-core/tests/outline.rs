mod common;

use pdf_core::OutlineItem;

fn count_all(items: &[OutlineItem]) -> usize {
    items.iter().map(|i| 1 + count_all(&i.children)).sum()
}

fn open(w: &pdf_core::DocWorker, name: &str) -> pdf_core::DocId {
    w.open(common::fixture(name), None).unwrap().id
}

#[test]
fn reads_nested_outline_with_pages() {
    let w = common::worker();
    let o = w.outline(open(&w, "outline.pdf")).unwrap();
    assert_eq!(o.len(), 2);
    assert_eq!((o[0].title.as_str(), o[0].page), ("Chapter 1", Some(0)));
    assert_eq!(
        (o[0].children[0].title.as_str(), o[0].children[0].page),
        ("Section 1.1", Some(1))
    );
    assert_eq!((o[1].title.as_str(), o[1].page), ("Глава 3", Some(2))); // GoTo action
}

#[test]
fn no_outline_is_empty() {
    let w = common::worker();
    assert!(w.outline(open(&w, "three_pages.pdf")).unwrap().is_empty());
}

#[test]
fn outline_follows_page_edits() {
    let w = common::worker();
    let d = open(&w, "outline.pdf");
    w.delete_pages(d, vec![0]).unwrap();
    let o = w.outline(d).unwrap();
    assert_eq!(o[0].page, None);
    assert_eq!(o[0].children[0].page, Some(0));
    assert_eq!(o[1].page, Some(1));
}

#[test]
fn cyclic_outline_terminates() {
    let w = common::worker();
    let o = w.outline(open(&w, "outline_cycle.pdf")).unwrap();
    let total = count_all(&o);
    assert!((2..=pdf_core::MAX_OUTLINE_ITEMS).contains(&total));
}
