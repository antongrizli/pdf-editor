//! Transforms PDF user-space geometry into the displayed page coordinate system.

use pdfium_render::prelude::*;

use crate::error::{CoreError, CoreResult};
use crate::types::RectPt;

/// The page box PDFium renders (CropBox intersected with MediaBox).
#[derive(Clone, Copy, Debug)]
pub(crate) struct PageFrame {
    x0: f32,
    y0: f32,
    w: f32,
    h: f32,
    rotation: PdfPageRenderRotation,
}

impl PageFrame {
    pub(crate) fn of(page: &PdfPage) -> CoreResult<Self> {
        let pdfium_error = |error| CoreError::Pdfium(format!("{error:?}"));
        let rotation = page.rotation().map_err(pdfium_error)?;
        let bounds = page.boundaries().bounding().map_err(pdfium_error)?.bounds;
        Ok(Self {
            x0: bounds.left().value,
            y0: bounds.bottom().value,
            w: bounds.width().value,
            h: bounds.height().value,
            rotation,
        })
    }

    pub(crate) fn unrotated(w: f32, h: f32) -> Self {
        Self {
            x0: 0.0,
            y0: 0.0,
            w,
            h,
            rotation: PdfPageRenderRotation::None,
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test(
        x0: f32,
        y0: f32,
        w: f32,
        h: f32,
        rotation: PdfPageRenderRotation,
    ) -> Self {
        Self {
            x0,
            y0,
            w,
            h,
            rotation,
        }
    }

    /// Converts a point in unrotated PDF user space to displayed top-left points.
    pub(crate) fn to_displayed_point(self, x: f32, y: f32) -> (f32, f32) {
        let (x, y) = (x - self.x0, y - self.y0);
        match self.rotation {
            PdfPageRenderRotation::None => (x, self.h - y),
            PdfPageRenderRotation::Degrees90 => (y, x),
            PdfPageRenderRotation::Degrees180 => (self.w - x, y),
            PdfPageRenderRotation::Degrees270 => (self.h - y, self.w - x),
        }
    }

    /// Width of the page as displayed, after `/Rotate`.
    pub(crate) fn displayed_width(self) -> f32 {
        match self.rotation {
            PdfPageRenderRotation::Degrees90 | PdfPageRenderRotation::Degrees270 => self.h,
            _ => self.w,
        }
    }

    /// Height of the page as displayed, after `/Rotate`.
    pub(crate) fn displayed_height(self) -> f32 {
        match self.rotation {
            PdfPageRenderRotation::Degrees90 | PdfPageRenderRotation::Degrees270 => self.w,
            _ => self.h,
        }
    }

    /// Inverse of [`Self::to_displayed_point`].
    pub(crate) fn to_user_point(self, x: f32, y: f32) -> (f32, f32) {
        let (ux, uy) = match self.rotation {
            PdfPageRenderRotation::None => (x, self.h - y),
            PdfPageRenderRotation::Degrees90 => (y, x),
            PdfPageRenderRotation::Degrees180 => (self.w - x, y),
            PdfPageRenderRotation::Degrees270 => (self.w - y, self.h - x),
        };
        (ux + self.x0, uy + self.y0)
    }

    /// Maps a unit image containing the displayed page back into PDF user space.
    pub(crate) fn raster_matrix(self) -> [f32; 6] {
        let (x, y, w, h) = (self.x0, self.y0, self.w, self.h);
        match self.rotation {
            PdfPageRenderRotation::None => [w, 0.0, 0.0, h, x, y],
            PdfPageRenderRotation::Degrees90 => [0.0, h, -w, 0.0, x + w, y],
            PdfPageRenderRotation::Degrees180 => [-w, 0.0, 0.0, -h, x + w, y + h],
            PdfPageRenderRotation::Degrees270 => [0.0, -h, w, 0.0, x, y + h],
        }
    }

    /// Text-space → user-space matrix [a b c d e f] for text that reads upright in the
    /// displayed orientation with its origin at displayed point (x, baseline).
    pub(crate) fn upright_text_matrix(self, x: f32, baseline: f32) -> PdfMatrix {
        let (e, f) = self.to_user_point(x, baseline);
        // Text-space +x is displayed right; text-space +y is displayed up.
        let (rx, ry) = self.to_user_point(x + 1.0, baseline);
        let (ux, uy) = self.to_user_point(x, baseline - 1.0);
        PdfMatrix::new(rx - e, ry - f, ux - e, uy - f, e, f)
    }

    /// Unit-square → user-space matrix [a b c d e f] that draws an image (or anything in a unit
    /// square) upright in the displayed orientation, filling displayed rectangle `rect`: unit
    /// (0, 0) lands on its displayed bottom-left corner and unit (1, 1) on its top-right.
    pub(crate) fn rect_matrix(self, rect: RectPt) -> [f32; 6] {
        let bottom = rect.y + rect.h;
        let (e, f) = self.to_user_point(rect.x, bottom);
        let (rx, ry) = self.to_user_point(rect.x + rect.w, bottom);
        let (ux, uy) = self.to_user_point(rect.x, rect.y);
        [rx - e, ry - f, ux - e, uy - f, e, f]
    }

    pub(crate) fn to_displayed_rect(self, rect: &PdfRect) -> RectPt {
        let (ax, ay) = self.to_displayed_point(rect.left().value, rect.bottom().value);
        let (bx, by) = self.to_displayed_point(rect.right().value, rect.top().value);
        RectPt {
            x: ax.min(bx),
            y: ay.min(by),
            w: (ax - bx).abs(),
            h: (ay - by).abs(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn conv(rotation: PdfPageRenderRotation) -> RectPt {
        let page = PageFrame {
            rotation,
            x0: 10.0,
            y0: 20.0,
            w: 100.0,
            h: 200.0,
        };
        // left, right, bottom, top = 15, 25, 30, 50 -> relative to origin (5, 15, 10, 30).
        let rect = PdfRect::new_from_values(30.0, 15.0, 50.0, 25.0);
        page.to_displayed_rect(&rect)
    }

    fn rect(x: f32, y: f32, w: f32, h: f32) -> RectPt {
        RectPt { x, y, w, h }
    }

    #[test]
    fn maps_each_rotation_with_nonzero_origin() {
        assert_eq!(
            conv(PdfPageRenderRotation::None),
            rect(5.0, 170.0, 10.0, 20.0)
        );
        assert_eq!(
            conv(PdfPageRenderRotation::Degrees90),
            rect(10.0, 5.0, 20.0, 10.0)
        );
        assert_eq!(
            conv(PdfPageRenderRotation::Degrees180),
            rect(85.0, 10.0, 10.0, 20.0)
        );
        assert_eq!(
            conv(PdfPageRenderRotation::Degrees270),
            rect(170.0, 85.0, 20.0, 10.0)
        );
    }

    #[test]
    fn rect_matrix_fills_the_displayed_rect_upright_for_every_rotation() {
        for rotation in [
            PdfPageRenderRotation::None,
            PdfPageRenderRotation::Degrees90,
            PdfPageRenderRotation::Degrees180,
            PdfPageRenderRotation::Degrees270,
        ] {
            let frame = PageFrame {
                rotation,
                x0: 36.0,
                y0: 20.0,
                w: 540.0,
                h: 720.0,
            };
            let target = rect(50.0, 80.0, 120.0, 40.0);
            let [a, b, c, d, e, f] = frame.rect_matrix(target);
            let apply =
                |u: f32, v: f32| frame.to_displayed_point(a * u + c * v + e, b * u + d * v + f);
            let close = |(ax, ay): (f32, f32), (bx, by): (f32, f32)| {
                (ax - bx).abs() <= 0.01 && (ay - by).abs() <= 0.01
            };
            // Unit (0, 1) is the image's top-left: the rect's displayed top-left.
            assert!(close(apply(0.0, 1.0), (50.0, 80.0)), "{rotation:?}");
            assert!(close(apply(1.0, 1.0), (170.0, 80.0)), "{rotation:?}");
            assert!(close(apply(0.0, 0.0), (50.0, 120.0)), "{rotation:?}");
            assert!(close(apply(1.0, 0.0), (170.0, 120.0)), "{rotation:?}");
        }
    }

    #[test]
    fn upright_text_matrix_maps_origin_for_every_rotation() {
        for rotation in [
            PdfPageRenderRotation::None,
            PdfPageRenderRotation::Degrees90,
            PdfPageRenderRotation::Degrees180,
            PdfPageRenderRotation::Degrees270,
        ] {
            let frame = PageFrame {
                rotation,
                x0: 36.0,
                y0: 36.0,
                w: 540.0,
                h: 720.0,
            };
            let (x, baseline) = (72.0, 90.0);
            let m = frame.upright_text_matrix(x, baseline);
            let apply = |tx: f32, ty: f32| {
                let (ux, uy) = m.apply_to_points(PdfPoints::new(tx), PdfPoints::new(ty));
                frame.to_displayed_point(ux.value, uy.value)
            };
            let close = |(ax, ay): (f32, f32), (bx, by): (f32, f32)| {
                (ax - bx).abs() <= 0.01 && (ay - by).abs() <= 0.01
            };
            assert!(close(apply(0.0, 0.0), (x, baseline)), "{rotation:?}: {m:?}");
            // Text advances to the displayed right and ascends to the displayed top.
            assert!(
                close(apply(1.0, 0.0), (x + 1.0, baseline)),
                "{rotation:?}: {m:?}"
            );
            assert!(
                close(apply(0.0, 1.0), (x, baseline - 1.0)),
                "{rotation:?}: {m:?}"
            );
        }
    }
}
