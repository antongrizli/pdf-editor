//! Tile and thumbnail rendering. Rasterization runs on the worker thread; PNG encoding
//! runs off-worker.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder, RgbImage};
use pdfium_render::prelude::*;

use crate::document::OpenDoc;
use crate::error::{CoreError, CoreResult};
use crate::types::{DocId, RawImage, TileRequest};

/// Largest accepted render scale, in device pixels per point.
pub const MAX_SCALE: f32 = 32.0;
/// Largest accepted tile edge, in device pixels.
pub const MAX_TILE_PX: u32 = 2048;

/// Memory budget for the worker's full-page raster cache.
pub(crate) const PAGE_RASTER_CACHE_BYTES: usize = 128 << 20;
const MAX_FULL_PAGE_PIXELS: u64 = 16_000_000;
const MAX_FULL_PAGE_EDGE: u32 = 8192;

fn invalid(msg: impl Into<String>) -> CoreError {
    CoreError::InvalidRequest(msg.into())
}

fn pdfium_err(e: impl std::fmt::Debug) -> CoreError {
    CoreError::Pdfium(format!("{e:?}"))
}

pub(crate) fn get_page<'a>(doc: &'a OpenDoc, page: u32) -> CoreResult<PdfPage<'a>> {
    let pages = doc.doc.pages();
    let count = pages.len() as u32;
    if page >= count {
        return Err(CoreError::PageOutOfRange { page, count });
    }
    pages.get(page as PdfPageIndex).map_err(pdfium_err)
}

pub(crate) fn get_page_cached(open: &mut OpenDoc, page: u32) -> CoreResult<&PdfPage<'static>> {
    open.get_or_load_page(page)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct PageRasterKey {
    pub doc: DocId,
    pub page_rev: u64,
    pub page: u32,
    pub scale_milli: u32,
}

struct PageRasterEntry {
    image: Arc<RgbImage>,
    bytes: usize,
    seq: u64,
}

/// Bounded LRU cache of full-page RGB rasters kept on the worker thread.
pub(crate) struct PageRasterCache {
    max_bytes: usize,
    total_bytes: usize,
    next_seq: u64,
    map: HashMap<PageRasterKey, PageRasterEntry>,
    lru: BTreeMap<u64, PageRasterKey>,
}

impl PageRasterCache {
    pub(crate) fn new(max_bytes: usize) -> Self {
        Self {
            max_bytes,
            total_bytes: 0,
            next_seq: 0,
            map: HashMap::new(),
            lru: BTreeMap::new(),
        }
    }

    pub(crate) fn get(
        &mut self,
        key: PageRasterKey,
        expected_dims: (u32, u32),
    ) -> Option<Arc<RgbImage>> {
        let entry = self.map.get_mut(&key)?;
        if entry.image.dimensions() != expected_dims {
            return None;
        }
        self.lru.remove(&entry.seq);
        self.next_seq += 1;
        entry.seq = self.next_seq;
        self.lru.insert(entry.seq, key);
        Some(Arc::clone(&entry.image))
    }

    pub(crate) fn insert(&mut self, key: PageRasterKey, image: Arc<RgbImage>) {
        let bytes = image.as_raw().len();
        if bytes > self.max_bytes {
            return;
        }
        if let Some(old) = self.map.remove(&key) {
            self.lru.remove(&old.seq);
            self.total_bytes = self.total_bytes.saturating_sub(old.bytes);
        }
        while self.total_bytes + bytes > self.max_bytes {
            let Some((&oldest_seq, &oldest_key)) = self.lru.iter().next() else {
                break;
            };
            self.lru.remove(&oldest_seq);
            if let Some(removed) = self.map.remove(&oldest_key) {
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
            }
        }
        self.next_seq += 1;
        let seq = self.next_seq;
        self.total_bytes += bytes;
        self.map.insert(key, PageRasterEntry { image, bytes, seq });
        self.lru.insert(seq, key);
    }

    pub(crate) fn evict_doc(&mut self, doc: DocId) {
        let keys: Vec<PageRasterKey> = self.map.keys().copied().filter(|k| k.doc == doc).collect();
        for k in keys {
            if let Some(removed) = self.map.remove(&k) {
                self.lru.remove(&removed.seq);
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
            }
        }
    }

    pub(crate) fn evict_stale_for_doc(&mut self, doc: DocId, page_revs: &[u64]) {
        let keys: Vec<PageRasterKey> = self
            .map
            .keys()
            .copied()
            .filter(|k| k.doc == doc && page_revs.get(k.page as usize).copied() != Some(k.page_rev))
            .collect();
        for k in keys {
            if let Some(removed) = self.map.remove(&k) {
                self.lru.remove(&removed.seq);
                self.total_bytes = self.total_bytes.saturating_sub(removed.bytes);
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn total_bytes(&self) -> usize {
        self.total_bytes
    }
}

pub(crate) fn encode_png_fast(raw: &RawImage) -> CoreResult<Vec<u8>> {
    let mut png = Vec::with_capacity((raw.width as usize * raw.height as usize).min(65536) + 256);
    // The fast compressor shrinks runs of zeros only; `Up` turns blank paper into them.
    let encoder = PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Up);
    encoder
        .write_image(&raw.rgb, raw.width, raw.height, ExtendedColorType::Rgb8)
        .map_err(|e| CoreError::Pdfium(e.to_string()))?;
    Ok(png)
}

fn slice_rgb(full: &RgbImage, origin: (u32, u32), size: (u32, u32)) -> RgbImage {
    let full_w = full.width() as usize;
    let tile_w = size.0 as usize;
    let tile_h = size.1 as usize;
    let ox = origin.0 as usize;
    let oy = origin.1 as usize;
    if ox == 0 && oy == 0 && tile_w == full_w && tile_h == full.height() as usize {
        return full.clone();
    }
    let src = full.as_raw();
    let src_stride = full_w * 3;
    let dst_stride = tile_w * 3;
    let mut out = vec![0u8; dst_stride * tile_h];
    for row in 0..tile_h {
        let s0 = (oy + row) * src_stride + ox * 3;
        let d0 = row * dst_stride;
        out[d0..d0 + dst_stride].copy_from_slice(&src[s0..s0 + dst_stride]);
    }
    RgbImage::from_raw(size.0, size.1, out).expect("tile dimensions match buffer")
}

pub(crate) fn raster_region(
    page: &PdfPage,
    page_px: (u32, u32),
    origin: (u32, u32),
    size: (u32, u32),
) -> CoreResult<RgbImage> {
    let to_px = |v: u32| Pixels::try_from(v).map_err(|_| invalid("pixel size too large"));
    let mut bitmap = PdfBitmap::empty(to_px(size.0)?, to_px(size.1)?, PdfBitmapFormat::BGRA)
        .map_err(pdfium_err)?;
    let config = PdfRenderConfig::new()
        .set_fixed_size(to_px(page_px.0)?, to_px(page_px.1)?)
        .set_origin(-(origin.0 as Pixels), -(origin.1 as Pixels))
        .set_clear_color(PdfColor::WHITE)
        .clear_before_rendering(true)
        .render_annotations(true);
    page.render_into_bitmap_with_config(&mut bitmap, &config)
        .map_err(pdfium_err)?;

    // Drop alpha in a single pass: PdfRenderConfig::new() sets FPDF_REVERSE_BYTE_ORDER,
    // so `PdfBitmapFormat::BGRA` already holds [R, G, B, A] bytes.
    let w = size.0 as usize;
    let h = size.1 as usize;
    let raw = bitmap.as_raw_bytes();
    let row_bytes = w * 4;
    let stride = raw.len().checked_div(h).unwrap_or(row_bytes);
    if stride < row_bytes || raw.len() < stride * h {
        return Err(pdfium_err("unexpected bitmap buffer size"));
    }
    let mut rgb = vec![0u8; w * h * 3];
    if stride == row_bytes {
        for (src, dst) in raw[..h * row_bytes]
            .as_chunks::<4>()
            .0
            .iter()
            .zip(rgb.as_chunks_mut::<3>().0.iter_mut())
        {
            dst[0] = src[0];
            dst[1] = src[1];
            dst[2] = src[2];
        }
    } else {
        for y in 0..h {
            let src_row = &raw[y * stride..y * stride + row_bytes];
            let dst_row = &mut rgb[y * w * 3..(y + 1) * w * 3];
            for (src, dst) in src_row
                .as_chunks::<4>()
                .0
                .iter()
                .zip(dst_row.as_chunks_mut::<3>().0.iter_mut())
            {
                dst[0] = src[0];
                dst[1] = src[1];
                dst[2] = src[2];
            }
        }
    }
    RgbImage::from_raw(size.0, size.1, rgb).ok_or_else(|| pdfium_err("rgb buffer size mismatch"))
}

pub(crate) fn render_tile_raw(
    doc: &mut OpenDoc,
    doc_id: DocId,
    req: TileRequest,
    cache: &mut PageRasterCache,
) -> CoreResult<RawImage> {
    if !(req.scale > 0.0 && req.scale <= MAX_SCALE) {
        return Err(invalid(format!(
            "scale {} outside (0, {MAX_SCALE}]",
            req.scale
        )));
    }
    if !(1..=MAX_TILE_PX).contains(&req.w) || !(1..=MAX_TILE_PX).contains(&req.h) {
        return Err(invalid(format!(
            "tile size {}x{} outside 1..={MAX_TILE_PX}",
            req.w, req.h
        )));
    }
    let page_rev = doc.page_revision(req.page);
    let page = get_page_cached(doc, req.page)?;
    let page_w = (page.width().value * req.scale).ceil() as u32;
    let page_h = (page.height().value * req.scale).ceil() as u32;
    if req.x >= page_w || req.y >= page_h {
        return Err(invalid(format!(
            "tile origin ({}, {}) outside page ({page_w}x{page_h} px)",
            req.x, req.y
        )));
    }
    let w = req.w.min(page_w - req.x);
    let h = req.h.min(page_h - req.y);

    let full_page_eligible = u64::from(page_w) * u64::from(page_h) <= MAX_FULL_PAGE_PIXELS
        && page_w <= MAX_FULL_PAGE_EDGE
        && page_h <= MAX_FULL_PAGE_EDGE;
    if full_page_eligible {
        let scale_milli = (req.scale * 1000.0).round() as u32;
        let key = PageRasterKey {
            doc: doc_id,
            page_rev,
            page: req.page,
            scale_milli,
        };
        if let Some(full) = cache.get(key, (page_w, page_h)) {
            return Ok(RawImage::from_rgb_image(slice_rgb(
                &full,
                (req.x, req.y),
                (w, h),
            )));
        }
        let full = Arc::new(raster_region(
            page,
            (page_w, page_h),
            (0, 0),
            (page_w, page_h),
        )?);
        cache.insert(key, Arc::clone(&full));
        return Ok(RawImage::from_rgb_image(slice_rgb(
            &full,
            (req.x, req.y),
            (w, h),
        )));
    }

    Ok(RawImage::from_rgb_image(raster_region(
        page,
        (page_w, page_h),
        (req.x, req.y),
        (w, h),
    )?))
}

pub(crate) fn render_thumbnail_raw(
    doc: &mut OpenDoc,
    page: u32,
    max_px: u32,
) -> CoreResult<RawImage> {
    if !(1..=MAX_TILE_PX).contains(&max_px) {
        return Err(invalid(format!(
            "max_px {max_px} outside 1..={MAX_TILE_PX}"
        )));
    }
    let page = get_page_cached(doc, page)?;
    let (w_pt, h_pt) = (page.width().value, page.height().value);
    let scale = max_px as f32 / w_pt.max(h_pt);
    let short = |pt: f32| ((pt * scale).round() as u32).max(1);
    let (w, h) = if w_pt >= h_pt {
        (max_px, short(h_pt))
    } else {
        (short(w_pt), max_px)
    };
    Ok(RawImage::from_rgb_image(raster_region(
        page,
        (w, h),
        (0, 0),
        (w, h),
    )?))
}

pub(crate) struct RasterPage {
    pub pixels: RgbImage,
    pub matrix: [f32; 6],
}

pub(crate) fn raster_page(doc: &OpenDoc, index: u32, dpi: u32) -> CoreResult<RasterPage> {
    const MAX_PAGE_PIXELS: u64 = 8_000_000;
    let page = get_page(doc, index)?;
    let frame = crate::geometry::PageFrame::of(&page)?;
    let (w, h) = (frame.displayed_width(), frame.displayed_height());
    let scale = dpi as f32 / 72.0;
    let (px_w, px_h) = ((w * scale).ceil() as u32, (h * scale).ceil() as u32);
    if !w.is_finite()
        || !h.is_finite()
        || px_w == 0
        || px_h == 0
        || px_w > 8192
        || px_h > 8192
        || u64::from(px_w) * u64::from(px_h) > MAX_PAGE_PIXELS
    {
        return Err(invalid("This page is too large to turn into an image."));
    }
    let matrix = frame.raster_matrix();
    let size = (px_w, px_h);
    Ok(RasterPage {
        pixels: raster_region(&page, size, (0, 0), size)?,
        matrix,
    })
}

/// Bounded OCR raster dimensions. Keep the requested DPI on ordinary paper sizes.
pub(crate) fn ocr_size(frame: crate::geometry::PageFrame, dpi: u32) -> CoreResult<(u32, u32)> {
    const LIMIT: f64 = 10_000_000.0;
    const SIDE: f64 = 8192.0;
    let (w, h) = (
        f64::from(frame.displayed_width()),
        f64::from(frame.displayed_height()),
    );
    if !w.is_finite() || !h.is_finite() || w <= 0.0 || h <= 0.0 || dpi == 0 {
        return Err(invalid("The scan page has invalid dimensions."));
    }
    let original_scale = f64::from(dpi) / 72.0;
    let pixel_w = (w * f64::from(dpi) / 72.0).ceil();
    let pixel_h = (h * f64::from(dpi) / 72.0).ceil();
    if pixel_w <= SIDE && pixel_h <= SIDE && pixel_w * pixel_h <= LIMIT {
        return Ok((pixel_w as u32, pixel_h as u32));
    }
    let scale = original_scale
        .min(SIDE / w)
        .min(SIDE / h)
        .min((LIMIT / (w * h)).sqrt());
    let width = (w * scale).floor().max(1.0) as u32;
    let height = (h * scale).floor().max(1.0) as u32;
    Ok((width, height))
}

#[cfg(test)]
mod ocr_tests {
    use super::*;
    use crate::geometry::PageFrame;

    #[test]
    fn a_blank_tile_encodes_small() {
        let white = RawImage::from_rgb_image(RgbImage::from_pixel(512, 512, image::Rgb([255; 3])));
        let png = encode_png_fast(&white).unwrap();
        assert!(png.len() < 20_000, "{} bytes", png.len());
    }

    #[test]
    fn page_raster_cache_evicts_lru_within_budget() {
        let mut cache = PageRasterCache::new(100);
        let k1 = PageRasterKey {
            doc: DocId(1),
            page_rev: 0,
            page: 0,
            scale_milli: 1000,
        };
        let k2 = PageRasterKey {
            doc: DocId(1),
            page_rev: 0,
            page: 1,
            scale_milli: 1000,
        };
        let k3 = PageRasterKey {
            doc: DocId(1),
            page_rev: 0,
            page: 2,
            scale_milli: 1000,
        };
        // 4x4 RGB = 48 bytes each; max 2 fit in 100 bytes.
        let img = Arc::new(RgbImage::new(4, 4));
        cache.insert(k1, Arc::clone(&img));
        cache.insert(k2, Arc::clone(&img));
        assert_eq!(cache.total_bytes(), 96);
        assert!(cache.get(k1, (4, 4)).is_some());
        cache.insert(k3, Arc::clone(&img));
        assert!(cache.get(k1, (4, 4)).is_some());
        assert!(cache.get(k2, (4, 4)).is_none());
        assert!(cache.get(k3, (4, 4)).is_some());
        assert_eq!(cache.total_bytes(), 96);
    }

    #[test]
    fn ocr_raster_keeps_standard_dpi_and_bounds_large_pages() {
        let frame = |w, h| PageFrame::for_test(0., 0., w, h, PdfPageRenderRotation::None);
        assert_eq!(ocr_size(frame(612., 792.), 300).unwrap(), (2550, 3300));
        assert_eq!(ocr_size(frame(595., 842.), 300).unwrap(), (2480, 3509));
        let (w, h) = ocr_size(frame(2000., 4000.), 300).unwrap();
        assert!(w <= 8192 && h <= 8192 && w * h <= 10_000_000);
        assert!((h as f64 / w as f64 - 2.0).abs() < 0.01);
    }
}
