mod common;

#[test]
fn finds_case_insensitive_hits_in_page_order() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    let hits = w.search(d, "alpha".into()).unwrap();
    assert_eq!(hits.iter().map(|h| h.page).collect::<Vec<_>>(), vec![0, 2]);
}

#[test]
fn hit_rect_is_near_text_origin() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    let r = w.search(d, "one".into()).unwrap()[0].rects[0];
    assert!(
        r.y > 50.0 && r.y < 90.0,
        "top-left origin expected, got {r:?}"
    );
    assert!(r.w > 5.0 && r.h > 5.0);
}

#[test]
fn rotated_page_hit_is_inside_displayed_bounds() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    let r = w.search(d, "three".into()).unwrap()[0].rects[0];
    assert!(r.x >= 0.0 && r.x + r.w <= 792.0 && r.y >= 0.0 && r.y + r.h <= 612.0);
}

#[test]
fn blank_query_returns_nothing() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    assert!(w.search(d, "   ".into()).unwrap().is_empty());
    assert!(w.search(d, "zzz".into()).unwrap().is_empty());
}

/// Minimal one-page PDF (no xref; PDFium rebuilds it) with the given page box and
/// text origin.
fn boxed_pdf(box_: [i32; 4], text_at: (i32, i32)) -> Vec<u8> {
    format!(
        "%PDF-1.4\n\
         1 0 obj\n<</Type/Catalog/Pages 2 0 R>>\nendobj\n\
         2 0 obj\n<</Type/Pages/Kids[3 0 R]/Count 1>>\nendobj\n\
         3 0 obj\n<</Type/Page/Parent 2 0 R/MediaBox[{} {} {} {}]/Contents 4 0 R\
         /Resources<</Font<</F1 5 0 R>>>>>>\nendobj\n\
         4 0 obj\n<</Length 44>>\nstream\nBT /F1 24 Tf {} {} Td (Hello one) Tj ET\nendstream\nendobj\n\
         5 0 obj\n<</Type/Font/Subtype/Type1/BaseFont/Helvetica>>\nendobj\n\
         trailer\n<</Root 1 0 R/Size 6>>\n%%EOF\n",
        box_[0], box_[1], box_[2], box_[3], text_at.0, text_at.1
    )
    .into_bytes()
}

fn open_bytes(
    name: &str,
    bytes: &[u8],
) -> (tempfile::TempDir, pdf_core::DocId, pdf_core::DocWorker) {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join(name);
    std::fs::write(&path, bytes).unwrap();
    let w = common::worker();
    let id = w.open(path, None).unwrap().id;
    (dir, id, w)
}

#[test]
fn page_box_origin_is_subtracted_and_hit_lands_on_ink() {
    let (_d0, zero, w) = open_bytes("zero.pdf", &boxed_pdf([0, 0, 612, 792], (72, 700)));
    let (_d1, off, _) = open_bytes("off.pdf", &boxed_pdf([10, 10, 622, 802], (82, 710)));
    let a = w.search(zero, "one".into()).unwrap()[0].rects[0];
    let b = w.search(off, "one".into()).unwrap()[0].rects[0];
    for (p, q) in [(a.x, b.x), (a.y, b.y), (a.w, b.w), (a.h, b.h)] {
        assert!(
            (p - q).abs() < 0.5,
            "zero-origin {a:?} vs offset-origin {b:?}"
        );
    }

    // The rect must cover ink in the rendered page (scale 1 => pixels == points).
    let png = w
        .render_tile(pdf_core::TileRequest {
            doc: off,
            page: 0,
            scale: 1.0,
            x: 0,
            y: 0,
            w: 612,
            h: 792,
        })
        .unwrap();
    let img = image::load_from_memory(&png).unwrap().into_luma8();
    let dark = (b.y as u32..(b.y + b.h) as u32)
        .flat_map(|y| (b.x as u32..(b.x + b.w) as u32).map(move |x| (x, y)))
        .filter(|&(x, y)| img.get_pixel(x, y)[0] < 128)
        .count();
    assert!(
        dark > 10,
        "hit rect {b:?} should cover dark pixels, got {dark}"
    );
}
