//! Resampling and encoding of decoded image pixels (R3, R5, R6).

use flate2::{write::ZlibEncoder, Compression};
use image::{codecs::jpeg::JpegEncoder, imageops::FilterType, DynamicImage, ExtendedColorType};
use std::io::Write;

/// Bytes handed to the Flate encoder at a time, so a capped encode can stop early.
const FLATE_CHUNK: usize = 64 << 10;

/// Resample only when an axis exceeds its target by more than this factor (R3).
const THRESHOLD: f64 = 1.2;

/// R3: `None` means "do not resample" (the image keeps its pixel size but is still
/// re-encoded). Otherwise the per-axis `min(px, ceil(inches * dpi))`, at least 1.
/// Garbage sizes (zero, negative, non-finite) never resample.
pub(crate) fn target_pixels(px: (u32, u32), inches: (f32, f32), dpi: u32) -> Option<(u32, u32)> {
    let axis = |inches: f32| -> Option<u32> {
        let inches = f64::from(inches);
        if !inches.is_finite() || inches <= 0.0 || dpi == 0 {
            return None;
        }
        let t = (inches * f64::from(dpi))
            .ceil()
            .clamp(1.0, f64::from(u32::MAX));
        Some(t as u32)
    };
    let tw = axis(inches.0)?;
    let th = axis(inches.1)?;
    let over = |px: u32, t: u32| f64::from(px) > THRESHOLD * f64::from(t);
    if !over(px.0, tw) && !over(px.1, th) {
        return None;
    }
    Some((px.0.min(tw).max(1), px.1.min(th).max(1)))
}

/// Downscales with a triangle filter. The colour type (L8 or Rgb8) is kept.
pub(crate) fn resample(img: &DynamicImage, w: u32, h: u32) -> DynamicImage {
    img.resize_exact(w, h, FilterType::Triangle)
}

/// Baseline JPEG of an 8-bit gray or RGB image; `None` for any other colour type or
/// an encoder error.
pub(crate) fn encode_jpeg(img: &DynamicImage, quality: u8) -> Option<Vec<u8>> {
    let ct = match img {
        DynamicImage::ImageLuma8(_) => ExtendedColorType::L8,
        DynamicImage::ImageRgb8(_) => ExtendedColorType::Rgb8,
        _ => return None,
    };
    let mut out = Vec::new();
    JpegEncoder::new_with_quality(&mut out, quality.clamp(1, 100))
        .encode(img.as_bytes(), img.width(), img.height(), ct)
        .ok()?;
    Some(out)
}

/// zlib (Flate) at level 9.
pub(crate) fn encode_flate(raw: &[u8]) -> Option<Vec<u8>> {
    encode_flate_capped(raw, usize::MAX)
}

/// zlib at level 9, giving up (`None`) as soon as the output exceeds `cap` bytes.
pub(crate) fn encode_flate_capped(raw: &[u8], cap: usize) -> Option<Vec<u8>> {
    let mut enc = ZlibEncoder::new(Vec::new(), Compression::best());
    for chunk in raw.chunks(FLATE_CHUNK) {
        enc.write_all(chunk).ok()?;
        if enc.get_ref().len() > cap {
            return None;
        }
    }
    let out = enc.finish().ok()?;
    (out.len() <= cap).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{GrayImage, RgbImage};

    #[test]
    fn capped_flate_gives_up_and_otherwise_matches() {
        let raw: Vec<u8> = (0..200_000u32).map(|i| (i * 7919 % 251) as u8).collect();
        let full = encode_flate(&raw).unwrap();
        assert_eq!(encode_flate_capped(&raw, full.len()), Some(full.clone()));
        assert_eq!(encode_flate_capped(&raw, full.len() - 1), None);
    }

    #[test]
    fn jpeg_gray_and_rgb_only() {
        let g = DynamicImage::ImageLuma8(GrayImage::new(8, 8));
        let c = DynamicImage::ImageRgb8(RgbImage::new(8, 8));
        assert!(encode_jpeg(&g, 50).unwrap().starts_with(&[0xFF, 0xD8]));
        assert!(encode_jpeg(&c, 0).is_some());
        assert!(encode_jpeg(&DynamicImage::new_rgba8(8, 8), 50).is_none());
    }

    #[test]
    fn resample_keeps_colour_type() {
        let g = DynamicImage::ImageLuma8(GrayImage::new(40, 20));
        let r = resample(&g, 10, 5);
        assert!(matches!(r, DynamicImage::ImageLuma8(_)));
        assert_eq!((r.width(), r.height()), (10, 5));
    }
}
