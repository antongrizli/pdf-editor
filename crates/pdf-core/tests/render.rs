mod common;

use image::RgbaImage;
use pdf_core::{CoreError, TileRequest};

fn png_dims(bytes: &[u8]) -> (u32, u32) {
    let img = image::load_from_memory(bytes).expect("decode png");
    (img.width(), img.height())
}

fn dark_pixel_count(bytes: &[u8]) -> usize {
    let img = image::load_from_memory(bytes)
        .expect("decode png")
        .to_luma8();
    img.pixels().filter(|p| p.0[0] < 128).count()
}

#[test]
fn full_page_tile_has_requested_size_and_text() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    let png = w
        .render_tile(TileRequest {
            doc: d,
            page: 0,
            scale: 1.0,
            x: 0,
            y: 0,
            w: 612,
            h: 792,
        })
        .unwrap();
    assert_eq!(png_dims(&png), (612, 792));
    assert!(dark_pixel_count(&png) > 50);
}

#[test]
fn tile_overhanging_edge_is_clipped() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    let png = w
        .render_tile(TileRequest {
            doc: d,
            page: 0,
            scale: 1.0,
            x: 512,
            y: 512,
            w: 512,
            h: 512,
        })
        .unwrap();
    assert_eq!(png_dims(&png), (100, 280));
}

#[test]
fn tiles_compose_to_full_render() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    let full = w
        .render_tile(TileRequest {
            doc: d,
            page: 0,
            scale: 2.0,
            x: 0,
            y: 0,
            w: 1224,
            h: 1584,
        })
        .unwrap();
    assert!(dark_pixel_count(&full) > 0, "full render must not be blank");
    let full = image::load_from_memory(&full).unwrap().to_rgba8();
    assert_eq!(full.dimensions(), (1224, 1584));

    let mut stitched = RgbaImage::new(1224, 1584);
    for (x, y) in [(0, 0), (612, 0), (0, 792), (612, 792)] {
        let png = w
            .render_tile(TileRequest {
                doc: d,
                page: 0,
                scale: 2.0,
                x,
                y,
                w: 612,
                h: 792,
            })
            .unwrap();
        let tile = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(tile.dimensions(), (612, 792));
        image::imageops::replace(&mut stitched, &tile, x as i64, y as i64);
    }

    let max_diff = full
        .pixels()
        .zip(stitched.pixels())
        .flat_map(|(a, b)| a.0.iter().zip(b.0.iter()).map(|(p, q)| p.abs_diff(*q)))
        .max()
        .unwrap();
    assert!(max_diff <= 2, "max channel diff {max_diff}");
}

#[test]
fn rotated_page_renders_upright() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    let png = w
        .render_tile(TileRequest {
            doc: d,
            page: 2,
            scale: 1.0,
            x: 0,
            y: 0,
            w: 792,
            h: 612,
        })
        .unwrap();
    assert_eq!(png_dims(&png), (792, 612));
    assert!(dark_pixel_count(&png) > 0, "rotated page must not be blank");

    // Bounding box of dark pixels. /Rotate 90 puts the text (written along the unrotated page's
    // top-left) in the right-hand part of the displayed 792x612 page; search sees "three" near
    // x~720, y~119 in displayed space.
    let img = image::load_from_memory(&png).unwrap().to_luma8();
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, p) in img.enumerate_pixels() {
        if p.0[0] < 128 {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    // Observed bbox: (716,73)-(732,249), a narrow vertical band at the right edge.
    assert!(
        x0 > 792 * 3 / 4,
        "text should sit at the right, got x0={x0}"
    );
    assert!(
        y0 < 612 / 2,
        "text should start in the upper half, got y0={y0}"
    );
    // Rotated text runs down the page: taller than wide.
    assert!(y1 - y0 > x1 - x0, "rotated text should be taller than wide");
}

#[test]
fn rejects_bad_requests() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    let r = |scale, x, w_, page| {
        w.render_tile(TileRequest {
            doc: d,
            page,
            scale,
            x,
            y: 0,
            w: w_,
            h: 10,
        })
    };
    assert!(matches!(
        r(64.0, 0, 10, 0),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        r(1.0, 0, 4096, 0),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        r(1.0, 5000, 10, 0),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(matches!(
        r(1.0, 0, 10, 9),
        Err(CoreError::PageOutOfRange { page: 9, count: 3 })
    ));
    assert!(matches!(
        r(0.0, 0, 10, 0),
        Err(CoreError::InvalidRequest(_))
    ));
}

#[test]
fn thumbnail_longest_side_is_max_px() {
    let w = common::worker();
    let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
    assert_eq!(
        png_dims(&w.render_thumbnail(d, 1, 160).unwrap()),
        (160, 113)
    );
}
