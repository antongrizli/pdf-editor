//! Turning a PNG or JPEG into Image XObject streams. A suitable JPEG is embedded unchanged; anything
//! else is decoded (EXIF orientation applied) and stored as Flate RGB with an optional soft mask.

use std::io::Cursor;

use image::{DynamicImage, ImageDecoder, ImageReader};
use lopdf::{dictionary, Stream};

use crate::error::{CoreError, CoreResult};
use crate::signature_lib::{MAX_INPUT_BYTES, MAX_MEGAPIXELS};

fn refused(message: &str) -> CoreError {
    CoreError::InvalidRequest(message.into())
}

pub(crate) struct PreparedImage {
    pub width: u32,
    pub height: u32,
    pub image: Stream,
    pub mask: Option<Stream>,
    pub passthrough: bool,
}

const PNG_MAGIC: &[u8] = b"\x89PNG\r\n\x1a\n";

/// What a JPEG's headers say.
struct JpegInfo {
    /// `0xC0` baseline, `0xC1` extended sequential, `0xC2` progressive, others unsupported here.
    marker: u8,
    precision: u8,
    width: u32,
    height: u32,
    components: u8,
    /// The Adobe APP14 transform byte, when present.
    adobe_transform: Option<u8>,
    /// The EXIF orientation, when present.
    orientation: Option<u16>,
    /// The data ends with an EOI marker (trailing zero padding ignored).
    complete: bool,
}

impl JpegInfo {
    fn can_pass_through(&self) -> bool {
        matches!(self.marker, 0xC0..=0xC2)
            && self.precision == 8
            && matches!(self.components, 1 | 3)
            && self.orientation.unwrap_or(1) == 1
            && !(self.components == 3 && self.adobe_transform == Some(0))
            && self.complete
    }
}

fn read_u16(bytes: &[u8], at: usize, big: bool) -> Option<u16> {
    let pair: [u8; 2] = bytes.get(at..at + 2)?.try_into().ok()?;
    Some(if big {
        u16::from_be_bytes(pair)
    } else {
        u16::from_le_bytes(pair)
    })
}

fn exif_orientation(segment: &[u8]) -> Option<u16> {
    let tiff = segment.strip_prefix(b"Exif\0\0")?;
    let big = match tiff.get(..2)? {
        b"MM" => true,
        b"II" => false,
        _ => return None,
    };
    let offset = {
        let four: [u8; 4] = tiff.get(4..8)?.try_into().ok()?;
        if big {
            u32::from_be_bytes(four)
        } else {
            u32::from_le_bytes(four)
        }
    } as usize;
    let count = read_u16(tiff, offset, big)? as usize;
    for entry in 0..count.min(64) {
        let at = offset + 2 + entry * 12;
        if read_u16(tiff, at, big)? == 0x0112 {
            return read_u16(tiff, at + 8, big);
        }
    }
    None
}

/// Reads the marker segments of a JPEG up to the start of the scan; `None` when there is no SOF.
fn analyze_jpeg(bytes: &[u8]) -> Option<JpegInfo> {
    if bytes.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let mut info = JpegInfo {
        marker: 0,
        precision: 0,
        width: 0,
        height: 0,
        components: 0,
        adobe_transform: None,
        orientation: None,
        complete: false,
    };
    let mut i = 2;
    let mut seen_sof = false;
    while i + 3 < bytes.len() {
        if bytes[i] != 0xFF {
            return None;
        }
        let marker = bytes[i + 1];
        if marker == 0xFF {
            i += 1;
            continue;
        }
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            i += 2;
            continue;
        }
        if marker == 0xDA {
            break; // start of scan
        }
        let length = usize::from(read_u16(bytes, i + 2, true)?);
        let data = bytes.get(i + 4..i + 2 + length)?;
        match marker {
            0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) => {
                if !seen_sof {
                    seen_sof = true;
                    info.marker = marker;
                    info.precision = *data.first()?;
                    info.height = u32::from(read_u16(data, 1, true)?);
                    info.width = u32::from(read_u16(data, 3, true)?);
                    info.components = *data.get(5)?;
                }
            }
            0xEE if data.starts_with(b"Adobe") => info.adobe_transform = data.get(11).copied(),
            0xE1 => info.orientation = exif_orientation(data).or(info.orientation),
            _ => {}
        }
        i += 2 + length;
    }
    if !seen_sof {
        return None;
    }
    let end = bytes.iter().rposition(|b| *b != 0).map_or(0, |p| p + 1);
    info.complete = bytes[..end].ends_with(&[0xFF, 0xD9]);
    Some(info)
}

fn check_size(width: u32, height: u32) -> CoreResult<()> {
    if width == 0 || height == 0 {
        return Err(refused("the image is empty"));
    }
    if u64::from(width) * u64::from(height) > MAX_MEGAPIXELS * 1_000_000 {
        return Err(refused("the image is larger than 40 megapixels"));
    }
    Ok(())
}

fn image_dict(width: u32, height: u32, color_space: &str) -> lopdf::Dictionary {
    dictionary! {
        "Type" => "XObject", "Subtype" => "Image",
        "Width" => i64::from(width), "Height" => i64::from(height),
        "ColorSpace" => color_space.to_owned(), "BitsPerComponent" => 8,
    }
}

/// Prepares `bytes` (PNG or JPEG) for embedding. Over 25 MB, over 40 megapixels (from the header,
/// before decoding), another format, or an unreadable file is refused with nothing quoted from the
/// decoder.
pub(crate) fn prepare_image(bytes: &[u8]) -> CoreResult<PreparedImage> {
    if bytes.is_empty() {
        return Err(refused("the image is empty"));
    }
    if bytes.len() > MAX_INPUT_BYTES {
        return Err(refused("the image is larger than 25 MB"));
    }
    let unreadable = || refused("the image could not be read");
    let jpeg = bytes.starts_with(&[0xFF, 0xD8, 0xFF]);
    if !jpeg && !bytes.starts_with(PNG_MAGIC) {
        return Err(refused("the image is not a PNG or JPEG file"));
    }
    if jpeg {
        let info = analyze_jpeg(bytes).ok_or_else(unreadable)?;
        check_size(info.width, info.height)?;
        if info.can_pass_through() {
            let color = if info.components == 1 {
                "DeviceGray"
            } else {
                "DeviceRGB"
            };
            let mut dict = image_dict(info.width, info.height, color);
            dict.set("Filter", "DCTDecode");
            return Ok(PreparedImage {
                width: info.width,
                height: info.height,
                image: Stream::new(dict, bytes.to_vec()),
                mask: None,
                passthrough: true,
            });
        }
    } else {
        // IHDR width and height follow the 8-byte signature, the chunk length and its type.
        let dims: [u8; 8] = bytes
            .get(16..24)
            .and_then(|d| d.try_into().ok())
            .ok_or_else(unreadable)?;
        check_size(
            u32::from_be_bytes([dims[0], dims[1], dims[2], dims[3]]),
            u32::from_be_bytes([dims[4], dims[5], dims[6], dims[7]]),
        )?;
    }
    decode(bytes)
}

fn decode(bytes: &[u8]) -> CoreResult<PreparedImage> {
    let unreadable = || refused("the image could not be read");
    let mut decoder = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| unreadable())?
        .into_decoder()
        .map_err(|_| unreadable())?;
    // Phone photos carry an EXIF orientation; the stored picture must be upright.
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut decoded = DynamicImage::from_decoder(decoder).map_err(|_| unreadable())?;
    decoded.apply_orientation(orientation);
    let (width, height) = (decoded.width(), decoded.height());
    check_size(width, height)?;
    let compress_error = |_| refused("the image could not be compressed");
    let (rgb, alpha) = if decoded.color().has_alpha() {
        let rgba = decoded.into_rgba8();
        let mut rgb = Vec::with_capacity(rgba.len() / 4 * 3);
        let mut alpha = Vec::with_capacity(rgba.len() / 4);
        for pixel in rgba.pixels() {
            rgb.extend_from_slice(&pixel.0[..3]);
            alpha.push(pixel.0[3]);
        }
        (rgb, Some(alpha).filter(|a| a.iter().any(|&v| v != u8::MAX)))
    } else {
        (decoded.into_rgb8().into_raw(), None)
    };
    let mut image = Stream::new(image_dict(width, height, "DeviceRGB"), rgb);
    image.compress().map_err(compress_error)?;
    let mask = match alpha {
        Some(alpha) => {
            let mut mask = Stream::new(image_dict(width, height, "DeviceGray"), alpha);
            mask.compress().map_err(compress_error)?;
            Some(mask)
        }
        None => None,
    };
    Ok(PreparedImage {
        width,
        height,
        image,
        mask,
        passthrough: false,
    })
}
