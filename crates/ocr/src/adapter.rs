use std::ops::Range;

use crate::{OcrError, OcrLine, OcrQuad, OcrWord};

pub(super) fn validate_image_size(width: u32, height: u32) -> Result<(), OcrError> {
    if width == 0
        || height == 0
        || width.max(height) > 8_192
        || u64::from(width) * u64::from(height) > 10_000_000
    {
        return Err(OcrError::InvalidImageSize { width, height });
    }
    Ok(())
}

pub(super) fn normalized_quad(corners: [[f64; 2]; 4]) -> Option<OcrQuad> {
    if !corners
        .iter()
        .flatten()
        .all(|coordinate| coordinate.is_finite())
    {
        return None;
    }
    let [top_left, top_right, bottom_left, bottom_right] =
        corners.map(|[x, y]| [x.clamp(0.0, 1.0) as f32, (1.0 - y).clamp(0.0, 1.0) as f32]);
    Some(OcrQuad {
        top_left,
        top_right,
        bottom_left,
        bottom_right,
    })
}

pub(super) fn build_line(
    text: String,
    confidence: f32,
    quad: OcrQuad,
    mut word_quad: impl FnMut(Range<usize>) -> Option<OcrQuad>,
) -> OcrLine {
    let mut byte_end = 0;
    let mut utf16_end = 0;
    let words = text
        .split_whitespace()
        .map(|word| {
            // Each token is a subslice of text and begins and ends at a scalar boundary.
            // Count the intervening whitespace in UTF-16 before asking Vision for its box.
            let byte_start = word.as_ptr() as usize - text.as_ptr() as usize;
            let utf16_start = utf16_end + text[byte_end..byte_start].encode_utf16().count();
            byte_end = byte_start + word.len();
            utf16_end = utf16_start + word.encode_utf16().count();
            Some(OcrWord {
                byte_range: byte_start..byte_end,
                quad: word_quad(utf16_start..utf16_end)?,
            })
        })
        .collect::<Option<Vec<_>>>()
        .unwrap_or_default();
    OcrLine {
        text,
        confidence,
        quad,
        words,
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
