//! The colour of the paper around a scanned text box, so the patch that hides the old scan text
//! does not show up as a white rectangle on tinted or grey paper.
//!
//! The ring of pixels just outside the box is read from a render of the unedited page and the
//! per-channel median is taken: a few neighbouring glyphs or specks in the ring do not move it.

use image::RgbImage;
use pdfium_render::prelude::*;

use crate::error::CoreResult;
use crate::render::raster_region;
use crate::types::RectPt;

/// Resolution of the sampling render (pixels per point).
const SCALE: f32 = 2.0;
/// Width of the sampled ring around the box, in points.
const RING_PT: f32 = 4.0;
/// Fewer ring pixels than this and the sample is not trusted.
const MIN_SAMPLES: usize = 8;

/// A pixel rectangle `[left, top, right, bottom)`.
type PxRect = (u32, u32, u32, u32);

/// The paper colour around `rect` (displayed page points), white when it cannot be sampled
/// (a box that fills the page, or a page too large to render at sampling resolution).
pub(crate) fn paper_colour(page: &PdfPage, rect: RectPt) -> CoreResult<[u8; 3]> {
    Ok(sample(page, rect, false, &[])?.unwrap_or([255; 3]))
}

pub(super) fn strict_paper_colour(
    page: &PdfPage,
    rect: RectPt,
    protected: &[RectPt],
) -> CoreResult<Option<[u8; 3]>> {
    sample(page, rect, true, protected)
}

fn sample(
    page: &PdfPage,
    rect: RectPt,
    strict: bool,
    protected: &[RectPt],
) -> CoreResult<Option<[u8; 3]>> {
    let (page_w, page_h) = (page.width().value, page.height().value);
    if !(page_w.is_finite() && page_h.is_finite() && page_w > 0.0 && page_h > 0.0) {
        return Ok(None);
    }
    let page_px = (
        (page_w * SCALE).ceil() as u32,
        (page_h * SCALE).ceil() as u32,
    );
    let Some((outer, inner)) = ring_rects(rect, page_px) else {
        return Ok(None);
    };
    let size = (outer.2 - outer.0, outer.3 - outer.1);
    let image = raster_region(page, page_px, (outer.0, outer.1), size)?;
    // `outer`/`inner` are in page pixels; the image starts at `outer`'s corner.
    let shift = |r: PxRect| (r.0 - outer.0, r.1 - outer.1, r.2 - outer.0, r.3 - outer.1);
    let excluded: Vec<_> = protected
        .iter()
        .filter_map(|rect| {
            let (l, t, r, b) = pixel_rect(*rect, page_px);
            let overlap = (
                l.max(outer.0),
                t.max(outer.1),
                r.min(outer.2),
                b.min(outer.3),
            );
            (overlap.0 < overlap.2 && overlap.1 < overlap.3).then(|| shift(overlap))
        })
        .collect();
    Ok(ring_colour(&image, shift(inner), strict, &excluded))
}

/// The ring's outer rectangle and the box itself in page pixels, both clamped to the page; `None`
/// when the box is empty, off the page or the render would be oversized.
fn ring_rects(rect: RectPt, page_px: (u32, u32)) -> Option<(PxRect, PxRect)> {
    if ![rect.x, rect.y, rect.w, rect.h]
        .iter()
        .all(|v| v.is_finite())
    {
        return None;
    }
    let inner = pixel_rect(rect, page_px);
    let outer = pixel_rect(
        RectPt {
            x: rect.x - RING_PT,
            y: rect.y - RING_PT,
            w: rect.w + 2.0 * RING_PT,
            h: rect.h + 2.0 * RING_PT,
        },
        page_px,
    );
    let pixels = u64::from(outer.2 - outer.0) * u64::from(outer.3 - outer.1);
    (inner.2 > inner.0 && inner.3 > inner.1 && pixels > 0 && pixels <= 16_000_000)
        .then_some((outer, inner))
}

fn pixel_rect(rect: RectPt, page_px: (u32, u32)) -> PxRect {
    let clamp = |value: f32, max: u32| value.max(0.0).min(max as f32) as u32;
    (
        clamp((rect.x * SCALE).floor(), page_px.0),
        clamp((rect.y * SCALE).floor(), page_px.1),
        clamp(((rect.x + rect.w) * SCALE).ceil(), page_px.0),
        clamp(((rect.y + rect.h) * SCALE).ceil(), page_px.1),
    )
}

/// Per-channel median of the pixels of `image` that are outside `inner`.
fn ring_colour(
    image: &RgbImage,
    inner: PxRect,
    strict: bool,
    excluded: &[PxRect],
) -> Option<[u8; 3]> {
    let mut channels: [Vec<u8>; 3] = Default::default();
    for (x, y, pixel) in image.enumerate_pixels() {
        let contains =
            |(left, top, right, bottom)| x >= left && x < right && y >= top && y < bottom;
        if contains(inner) || excluded.iter().copied().any(contains) {
            continue;
        }
        for (list, value) in channels.iter_mut().zip(pixel.0) {
            list.push(value);
        }
    }
    if channels[0].len() < MIN_SAMPLES {
        return None;
    }
    if strict {
        for list in &mut channels {
            let tenth = list.len() / 10;
            let ninth = list.len() - 1 - tenth;
            let low = *list.select_nth_unstable(tenth).1;
            let high = *list.select_nth_unstable(ninth).1;
            if high - low > 24 {
                return None;
            }
        }
    }
    Some(channels.map(|mut list| {
        let middle = list.len() / 2;
        *list.select_nth_unstable(middle).1
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn median_ring(image: &RgbImage, inner: PxRect) -> Option<[u8; 3]> {
        ring_colour(image, inner, false, &[])
    }

    fn flat(w: u32, h: u32, colour: [u8; 3]) -> RgbImage {
        RgbImage::from_pixel(w, h, image::Rgb(colour))
    }

    #[test]
    fn the_median_ignores_the_inside_of_the_box() {
        let mut image = flat(20, 20, [230, 210, 120]);
        for y in 5..15 {
            for x in 5..15 {
                image.put_pixel(x, y, image::Rgb([0, 0, 0]));
            }
        }
        assert_eq!(median_ring(&image, (5, 5, 15, 15)), Some([230, 210, 120]));
    }

    #[test]
    fn specks_and_a_neighbouring_line_do_not_move_the_median() {
        let mut image = flat(40, 20, [200, 200, 205]);
        // A neighbouring line of dark text along the bottom edge of the ring.
        for x in 0..40 {
            image.put_pixel(x, 19, image::Rgb([20, 20, 20]));
        }
        image.put_pixel(2, 2, image::Rgb([0, 0, 0]));
        assert_eq!(median_ring(&image, (8, 6, 32, 14)), Some([200, 200, 205]));
    }

    #[test]
    fn too_few_ring_pixels_are_not_trusted() {
        let image = flat(4, 4, [10, 10, 10]);
        assert_eq!(median_ring(&image, (0, 0, 4, 4)), None);
        assert_eq!(median_ring(&image, (0, 0, 3, 3)), None); // 7 ring pixels
        assert_eq!(ring_colour(&image, (0, 0, 3, 3), true, &[]), None);
    }

    #[test]
    fn strict_sampling_allows_sparse_specks_but_refuses_two_tones() {
        let paper = [230, 210, 120];
        let mut image = flat(20, 20, paper);
        let inner = (5, 5, 15, 15);
        image.put_pixel(1, 1, image::Rgb([0; 3]));
        assert_eq!(ring_colour(&image, inner, true, &[]), Some(paper));
        for y in 0..20 {
            for x in 0..10 {
                image.put_pixel(x, y, image::Rgb([160; 3]));
            }
        }
        assert_eq!(ring_colour(&image, inner, true, &[]), None);
    }

    #[test]
    fn strict_sampling_excludes_recognized_neighbouring_ink() {
        let paper = [230, 210, 180];
        let mut image = flat(40, 20, paper);
        for y in 16..20 {
            for x in 0..40 {
                image.put_pixel(x, y, image::Rgb([20; 3]));
            }
        }
        let inner = (8, 6, 32, 14);
        assert_eq!(ring_colour(&image, inner, true, &[]), None);
        assert_eq!(
            ring_colour(&image, inner, true, &[(0, 16, 40, 20)]),
            Some(paper)
        );
    }

    #[test]
    fn the_ring_is_clamped_to_the_page_and_rejects_empty_or_huge_boxes() {
        let page = (400, 400);
        let rect = RectPt {
            x: 0.0,
            y: 0.0,
            w: 20.0,
            h: 10.0,
        };
        let (outer, inner) = ring_rects(rect, page).unwrap();
        assert_eq!(outer.0, 0);
        assert_eq!(outer.1, 0);
        assert_eq!(inner, (0, 0, 40, 20));
        assert!(outer.2 > inner.2 && outer.3 > inner.3);
        let empty = RectPt {
            x: 5.0,
            y: 5.0,
            w: 0.0,
            h: 10.0,
        };
        assert!(ring_rects(empty, page).is_none());
        let nan = RectPt {
            x: f32::NAN,
            y: 5.0,
            w: 10.0,
            h: 10.0,
        };
        assert!(ring_rects(nan, page).is_none());
        let huge = RectPt {
            x: 0.0,
            y: 0.0,
            w: 1e6,
            h: 1e6,
        };
        assert!(ring_rects(huge, (4_000_000, 4_000_000)).is_none());
    }
}
