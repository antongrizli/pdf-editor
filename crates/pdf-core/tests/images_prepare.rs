//! Task 1 of the 4a plan: preparing PNG and JPEG images for embedding.

use std::io::Cursor;

use image::{DynamicImage, ImageBuffer, ImageFormat, Luma, Rgb, Rgba};
use pdf_core::{prepare_image_info, CoreError, PreparedInfo};

fn png(image: DynamicImage) -> Vec<u8> {
    let mut out = Vec::new();
    image
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
        .unwrap();
    out
}

fn jpeg_rgb(w: u32, h: u32) -> Vec<u8> {
    let image = ImageBuffer::from_fn(w, h, |x, y| {
        Rgb([(x * 7 % 256) as u8, (y * 5 % 256) as u8, 120])
    });
    let mut out = Vec::new();
    DynamicImage::ImageRgb8(image)
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Jpeg)
        .unwrap();
    out
}

fn jpeg_gray(w: u32, h: u32) -> Vec<u8> {
    let image = ImageBuffer::from_fn(w, h, |x, y| Luma([((x + y) * 3 % 256) as u8]));
    let mut out = Vec::new();
    DynamicImage::ImageLuma8(image)
        .write_to(&mut Cursor::new(&mut out), ImageFormat::Jpeg)
        .unwrap();
    out
}

fn info(bytes: &[u8]) -> PreparedInfo {
    prepare_image_info(bytes).unwrap_or_else(|e| panic!("{e}"))
}

fn refused(bytes: &[u8]) -> bool {
    matches!(prepare_image_info(bytes), Err(CoreError::InvalidRequest(_)))
}

/// Index of the SOF segment's marker byte (after the 0xFF) in a JPEG.
fn sof_at(jpeg: &[u8]) -> usize {
    let mut i = 2;
    while i + 4 < jpeg.len() {
        assert_eq!(jpeg[i], 0xFF);
        let marker = jpeg[i + 1];
        if (0xC0..=0xC2).contains(&marker) {
            return i + 1;
        }
        i += 2 + usize::from(u16::from_be_bytes([jpeg[i + 2], jpeg[i + 3]]));
    }
    panic!("no SOF");
}

/// The JPEG with an EXIF APP1 segment holding `orientation` inserted after SOI.
fn with_orientation(jpeg: &[u8], orientation: u16) -> Vec<u8> {
    let mut tiff = b"MM\0*\0\0\0\x08".to_vec();
    tiff.extend_from_slice(&1u16.to_be_bytes());
    tiff.extend_from_slice(&0x0112u16.to_be_bytes());
    tiff.extend_from_slice(&3u16.to_be_bytes());
    tiff.extend_from_slice(&1u32.to_be_bytes());
    tiff.extend_from_slice(&orientation.to_be_bytes());
    tiff.extend_from_slice(&[0, 0]);
    tiff.extend_from_slice(&[0, 0, 0, 0]);
    let mut segment = b"Exif\0\0".to_vec();
    segment.extend_from_slice(&tiff);
    let mut out = vec![0xFF, 0xD8, 0xFF, 0xE1];
    out.extend_from_slice(&((segment.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(&segment);
    out.extend_from_slice(&jpeg[2..]);
    out
}

#[test]
fn an_opaque_png_has_no_mask_and_an_alpha_png_gets_a_soft_mask() {
    let opaque = png(DynamicImage::ImageRgba8(ImageBuffer::from_pixel(
        8,
        4,
        Rgba([10, 20, 30, 255]),
    )));
    let i = info(&opaque);
    assert_eq!(
        (i.width, i.height, i.has_mask, i.passthrough),
        (8, 4, false, false)
    );
    assert_eq!(
        (i.filter.as_deref(), i.color_space.as_str()),
        (Some("FlateDecode"), "DeviceRGB")
    );
    let alpha = png(DynamicImage::ImageRgba8(ImageBuffer::from_fn(
        8,
        4,
        |x, _| Rgba([10, 20, 30, if x < 4 { 255 } else { 0 }]),
    )));
    assert!(info(&alpha).has_mask);
}

#[test]
fn a_baseline_jpeg_is_embedded_unchanged() {
    let jpeg = jpeg_rgb(40, 30);
    let i = info(&jpeg);
    assert!(i.passthrough && i.content_equals_input, "{i:?}");
    assert_eq!((i.width, i.height, i.has_mask), (40, 30, false));
    assert_eq!(
        (i.filter.as_deref(), i.color_space.as_str()),
        (Some("DCTDecode"), "DeviceRGB")
    );
}

#[test]
fn a_gray_jpeg_is_embedded_unchanged_as_devicegray_and_a_progressive_one_too() {
    let gray = jpeg_gray(40, 30);
    let i = info(&gray);
    assert!(i.passthrough && i.content_equals_input);
    assert_eq!(i.color_space, "DeviceGray");
    // The same bytes marked progressive (SOF2): the analysis accepts it for pass-through.
    let mut progressive = gray.clone();
    let at = sof_at(&progressive);
    progressive[at] = 0xC2;
    let p = prepare_image_info(&progressive);
    assert!(matches!(p, Ok(ref i) if i.passthrough), "{p:?}");
}

#[test]
fn unusual_jpegs_are_never_embedded_as_they_are() {
    let base = jpeg_rgb(40, 30);
    let at = sof_at(&base);
    let mut twelve = base.clone();
    twelve[at + 3] = 12; // precision
    let mut cmyk = base.clone();
    cmyk[at + 8] = 4; // number of components
    let truncated = base[..base.len() - 60].to_vec();
    for (what, bytes) in [
        ("12-bit", twelve),
        ("4 components", cmyk),
        ("truncated", truncated),
    ] {
        match prepare_image_info(&bytes) {
            Ok(i) => assert!(!i.passthrough, "{what} must not pass through"),
            Err(e) => assert!(matches!(e, CoreError::InvalidRequest(_)), "{what}: {e}"),
        }
    }
}

#[test]
fn an_exif_orientation_other_than_1_is_applied_and_swaps_dimensions_for_5_to_8() {
    let base = jpeg_rgb(20, 10);
    let upright = info(&with_orientation(&base, 1));
    assert!(upright.passthrough && (upright.width, upright.height) == (20, 10));
    for orientation in 2..=8u16 {
        let i = info(&with_orientation(&base, orientation));
        assert!(!i.passthrough, "orientation {orientation}");
        let swapped = orientation >= 5;
        assert_eq!(
            (i.width, i.height),
            if swapped { (10, 20) } else { (20, 10) },
            "orientation {orientation}"
        );
    }
}

#[test]
fn palette_and_16_bit_pngs_are_accepted() {
    let sixteen = png(DynamicImage::ImageRgba16(ImageBuffer::from_pixel(
        6,
        6,
        image::Rgba([65535u16, 0, 0, 40000]),
    )));
    assert!(info(&sixteen).has_mask);
    let mut palette = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut palette, 2, 2);
        encoder.set_color(png::ColorType::Indexed);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_palette(vec![255, 0, 0, 0, 0, 255]);
        encoder.set_trns(vec![255, 0]);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[0, 1, 1, 0]).unwrap();
    }
    let i = info(&palette);
    assert_eq!((i.width, i.height, i.has_mask), (2, 2, true));
}

fn png_claiming(width: u32, height: u32) -> Vec<u8> {
    let mut bytes = png(DynamicImage::ImageRgba8(ImageBuffer::from_pixel(
        1,
        1,
        Rgba([0, 0, 0, 255]),
    )));
    bytes[16..20].copy_from_slice(&width.to_be_bytes());
    bytes[20..24].copy_from_slice(&height.to_be_bytes());
    let mut crc = 0xffff_ffffu32;
    for &byte in &bytes[12..29] {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    bytes[29..33].copy_from_slice(&(!crc).to_be_bytes());
    bytes
}

#[test]
fn empty_corrupt_wrong_format_and_oversized_inputs_are_refused_before_decoding() {
    assert!(refused(b""));
    assert!(refused(b"not an image at all"));
    assert!(refused(b"GIF89a\x01\x00\x01\x00\x00\x00\x00;"));
    assert!(refused(&png_claiming(7000, 6000)), "42 megapixels");
    let mut huge = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    huge.resize(26 * 1024 * 1024 + 1, 0);
    assert!(refused(&huge), "26 MB");
    assert!(refused(&png_claiming(0, 0)));
}

#[test]
fn forty_megapixels_are_accepted() {
    let big = png(DynamicImage::ImageRgb8(ImageBuffer::from_pixel(
        6400,
        6250,
        Rgb([200, 100, 50]),
    )));
    let i = info(&big);
    assert_eq!((i.width, i.height), (6400, 6250));
}
