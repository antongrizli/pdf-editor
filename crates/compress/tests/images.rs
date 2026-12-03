use compress::fixtures::{
    self, flate_image, gray_flate_stream, image_pdf, noisy_jpeg, rgb_jpeg, zlib_bytes, ImageSpec,
};
use compress::{
    classify_first_image, decode_image, plan, target_pixels, CompressError, CompressedDoc, Limits,
    Progress, Settings, SkipCount, SkipReason,
};
use lopdf::{dictionary, Document, Object, ObjectId, Stream};
use std::sync::atomic::{AtomicBool, Ordering};

fn name(n: &str) -> Object {
    Object::Name(n.as_bytes().to_vec())
}
fn with(mut s: ImageSpec, k: &'static str, v: Object) -> ImageSpec {
    s.extra.push((k, v));
    s
}
fn first(s: ImageSpec) -> Result<(u32, u32), SkipReason> {
    classify_first_image(&image_pdf(s))
}
fn cs(s: ImageSpec, v: Object) -> ImageSpec {
    ImageSpec {
        color_space: v,
        ..s
    }
}
fn icc(n: i64) -> Object {
    Object::Array(vec![
        name("ICCBased"),
        Object::Stream(Stream::new(dictionary! {"N" => n}, vec![0u8; 4])),
    ])
}

#[test]
fn eligible_rgb_dct() {
    assert_eq!(first(rgb_jpeg(64, 48)), Ok((64, 48)));
}

#[test]
fn eligible_gray_flate_and_icc3() {
    assert_eq!(first(flate_image(1, 10, 7)), Ok((10, 7)));
    assert_eq!(first(cs(flate_image(3, 9, 5), icc(3))), Ok((9, 5)));
    assert_eq!(
        first(cs(
            flate_image(3, 9, 5),
            Object::Array(vec![name("CalRGB"), Object::Dictionary(dictionary! {})])
        )),
        Ok((9, 5))
    );
}

#[test]
fn flate_with_png_predictor_is_decoded() {
    // 3x2 gray, rows tagged Sub (1) and Up (2).
    let raw = [1u8, 10, 1, 1, 2, 5, 5, 5];
    let mut s = flate_image(1, 3, 2);
    s.data = zlib_bytes(&raw);
    let s = with(
        s,
        "DecodeParms",
        Object::Dictionary(dictionary! {"Predictor" => 15, "Columns" => 3}),
    );
    assert_eq!(first(s), Ok((3, 2)));
    // Columns disagreeing with Width fails closed.
    let mut s = flate_image(1, 3, 2);
    s.data = zlib_bytes(&raw);
    let s = with(
        s,
        "DecodeParms",
        Object::Dictionary(dictionary! {"Predictor" => 15, "Columns" => 4}),
    );
    assert_eq!(first(s), Err(SkipReason::Damaged));
    // TIFF predictor is not understood.
    let s = with(
        flate_image(1, 3, 2),
        "DecodeParms",
        Object::Dictionary(dictionary! {"Predictor" => 2}),
    );
    assert_eq!(first(s), Err(SkipReason::OtherFilter));
}

#[test]
fn cmyk_is_skipped() {
    assert_eq!(
        first(cs(flate_image(3, 4, 4), name("DeviceCMYK"))),
        Err(SkipReason::Cmyk)
    );
    assert_eq!(
        first(cs(flate_image(3, 4, 4), icc(4))),
        Err(SkipReason::Cmyk)
    );
}

#[test]
fn indexed_decodes_packed_rows_into_palette_colours() {
    let mut s = flate_image(1, 3, 2);
    s.bpc = 2;
    s.color_space = Object::Array(vec![
        name("Indexed"),
        name("DeviceRGB"),
        3.into(),
        Object::string_literal([0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255]),
    ]);
    s.data = zlib_bytes(&[0b00_01_10_11, 0b11_10_01_00]);
    assert_eq!(
        compress::decode_first_image(&image_pdf(s)),
        Ok((
            3,
            2,
            vec![0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 255, 0, 255, 0, 255, 0, 0]
        ))
    );
}

#[test]
fn indexed_flate_palette_stream_and_png_rows_decode() {
    let mut s = flate_image(1, 3, 2);
    s.bpc = 4;
    s.color_space = Object::Array(vec![
        name("Indexed"),
        name("DeviceGray"),
        2.into(),
        Object::Stream(Stream::new(
            dictionary! {"Filter" => "FlateDecode"},
            zlib_bytes(&[0, 120, 255]),
        )),
    ]);
    s.data = zlib_bytes(&[0, 0x01, 0x20, 2, 0x20, 0xe0]);
    let s = with(
        s,
        "DecodeParms",
        Object::Dictionary(
            dictionary! {"Predictor" => 15, "Columns" => 3, "BitsPerComponent" => 4},
        ),
    );
    assert_eq!(
        compress::decode_first_image(&image_pdf(s)),
        Ok((3, 2, vec![0, 120, 255, 255, 120, 0]))
    );
}

#[test]
fn indexed_search_can_reach_a_tight_size_target() {
    let mut s = flate_image(1, 2000, 2000);
    s.color_space = Object::Array(vec![
        name("Indexed"),
        name("DeviceRGB"),
        255.into(),
        Object::string_literal(
            (0..=255u8)
                .flat_map(|v| [v, v / 2, 255 - v])
                .collect::<Vec<_>>(),
        ),
    ]);
    let mut seed = 42u32;
    let samples: Vec<_> = (0..2000 * 2000)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        })
        .collect();
    s.data = zlib_bytes(&samples);
    let mut doc = Document::load_mem(&image_pdf(s)).unwrap();
    let page = doc.get_pages()[&1];
    let content = doc.get_page_contents(page)[0];
    doc.get_object_mut(content)
        .unwrap()
        .as_stream_mut()
        .unwrap()
        .set_plain_content(b"q 432 0 0 432 72 72 cm /Im0 Do Q".to_vec());
    let mut pdf = Vec::new();
    doc.save_to(&mut pdf).unwrap();
    assert!(pdf.len() > 3_900_000);
    let result = compress::search(
        &pdf,
        None,
        compress::Target::MaxBytes(1024 * 1024),
        &Limits::default(),
        &AtomicBool::new(false),
        &|_| {},
    )
    .unwrap();
    assert!(result.target_met);
    assert!(result.doc.bytes.len() <= 1024 * 1024);
    assert_eq!(result.doc.report.images.recompressed, 1);
    let (width, height, samples) = compress::decode_first_image(&result.doc.bytes).unwrap();
    assert!(width < 2000 && height < 2000);
    assert_eq!(samples.len(), (width * height * 3) as usize);
}

#[test]
fn indexed_is_skipped() {
    let idx = Object::Array(vec![
        name("Indexed"),
        name("DeviceRGB"),
        255.into(),
        Object::string_literal(b"abc"),
    ]);
    assert_eq!(
        first(cs(flate_image(1, 4, 4), idx)),
        Err(SkipReason::Indexed)
    );
}

#[test]
fn separation_and_lab_are_other() {
    let sep = Object::Array(vec![
        name("Separation"),
        name("Spot"),
        name("DeviceGray"),
        Object::Null,
    ]);
    assert_eq!(
        first(cs(flate_image(1, 4, 4), sep)),
        Err(SkipReason::OtherColorSpace)
    );
    let lab = Object::Array(vec![name("Lab"), Object::Dictionary(dictionary! {})]);
    assert_eq!(
        first(cs(flate_image(3, 4, 4), lab)),
        Err(SkipReason::OtherColorSpace)
    );
    assert_eq!(
        first(cs(flate_image(3, 4, 4), icc(2))),
        Err(SkipReason::OtherColorSpace)
    );
}

#[test]
fn one_bit_is_bit_depth() {
    for bpc in [1, 16] {
        let mut s = flate_image(1, 4, 4);
        s.bpc = bpc;
        assert_eq!(first(s), Err(SkipReason::BitDepth));
    }
}

#[test]
fn masks_and_decode_arrays() {
    let m = |k, v| first(with(flate_image(3, 4, 4), k, v));
    assert_eq!(
        m("ImageMask", Object::Boolean(true)),
        Err(SkipReason::Masked)
    );
    assert_eq!(
        m("Mask", Object::Array(vec![0.into(), 1.into()])),
        Err(SkipReason::Masked)
    );
    assert_eq!(
        m(
            "Mask",
            Object::Stream(Stream::new(dictionary! {}, vec![0u8; 4]))
        ),
        Err(SkipReason::Masked)
    );
    let inv: Vec<Object> = [1, 0, 1, 0, 1, 0].iter().map(|&v| v.into()).collect();
    assert_eq!(m("Decode", Object::Array(inv)), Err(SkipReason::Masked));
    // The default Decode array is fine.
    let def: Vec<Object> = [0, 1, 0, 1, 0, 1].iter().map(|&v| v.into()).collect();
    assert_eq!(m("Decode", Object::Array(def)), Ok((4, 4)));
}

#[test]
fn foreign_codecs() {
    let f = |s: &'static str| {
        let mut i = flate_image(3, 4, 4);
        i.filter = s;
        first(i)
    };
    assert_eq!(f("JPXDecode"), Err(SkipReason::Jpeg2000));
    assert_eq!(f("JBIG2Decode"), Err(SkipReason::Jbig2));
    assert_eq!(f("CCITTFaxDecode"), Err(SkipReason::Ccitt));
    let chain = Object::Array(vec![name("ASCII85Decode"), name("DCTDecode")]);
    assert_eq!(
        first(with(rgb_jpeg(8, 8), "Filter", chain)),
        Err(SkipReason::OtherFilter)
    );
    let two_flates = Object::Array(vec![name("FlateDecode"), name("FlateDecode")]);
    assert_eq!(
        first(with(flate_image(1, 4, 4), "Filter", two_flates)),
        Err(SkipReason::OtherFilter)
    );
}

#[test]
fn huge_declared_size_is_too_large_without_decoding() {
    let mut s = flate_image(3, 4, 4);
    s.width = 100_000;
    s.height = 100_000;
    s.data = vec![0u8; 10];
    assert_eq!(first(s), Err(SkipReason::TooLarge));
}

#[test]
fn zero_size_is_damaged() {
    let mut s = flate_image(3, 4, 4);
    s.width = 0;
    assert_eq!(first(s), Err(SkipReason::Damaged));
    let mut s = flate_image(3, 4, 4);
    s.height = 0;
    assert_eq!(first(s), Err(SkipReason::Damaged));
    let s = with(flate_image(3, 4, 4), "Width", Object::Real(4.5));
    assert_eq!(first(s), Err(SkipReason::Damaged));
}

#[test]
fn jpeg_header_disagreeing_with_dict_is_damaged() {
    let mut s = rgb_jpeg(32, 32);
    s.width = 64;
    s.height = 64;
    assert_eq!(first(s), Err(SkipReason::Damaged));
}

#[test]
fn jpeg_components_disagreeing_with_dict_is_damaged() {
    let s = cs(rgb_jpeg(16, 16), name("DeviceGray"));
    assert_eq!(first(s), Err(SkipReason::Damaged));
}

#[test]
fn short_flate_data_is_damaged() {
    let mut s = flate_image(3, 16, 16);
    s.data = zlib_bytes(&[7u8; 100]);
    assert_eq!(first(s), Err(SkipReason::Damaged));
}

#[test]
fn corrupt_flate_data_is_damaged() {
    let mut s = flate_image(3, 16, 16);
    let n = s.data.len();
    s.data.truncate(n / 2);
    assert_eq!(first(s), Err(SkipReason::Damaged));
}

#[test]
fn flate_with_a_bad_checksum_or_tail_is_damaged() {
    // Found by the robustness suite: the samples come out whole before the decoder
    // reaches the end of the stream, whose checksum says they are wrong (or which
    // never ends). Noisy data, so the samples are produced well before the end.
    let noisy = || {
        let mut s = flate_image(1, 300, 300);
        s.data = gray_flate_stream(300).content;
        s
    };
    let n = noisy().data.len();
    let mut bad_sum = noisy();
    bad_sum.data[n - 2] ^= 0x40;
    assert_eq!(first(bad_sum), Err(SkipReason::Damaged));
    let mut no_sum = noisy();
    no_sum.data.truncate(n - 4);
    assert_eq!(first(no_sum), Err(SkipReason::Damaged));
    assert_eq!(first(noisy()), Ok((300, 300)));
}

#[test]
fn zeroed_jpeg_entropy_data_is_damaged() {
    // Found by the robustness suite: zero bytes are valid short Huffman codes, so the
    // decoder alone accepts this and paints garbage.
    let mut s = noisy_jpeg(300, 90);
    let n = s.data.len();
    s.data[n / 4..n * 3 / 4].fill(0);
    assert_eq!(first(s), Err(SkipReason::Damaged));
    assert_eq!(first(noisy_jpeg(300, 90)), Ok((300, 300)));
}

#[test]
fn extra_flate_data_is_tolerated() {
    let mut s = flate_image(1, 4, 4);
    s.data = zlib_bytes(&[9u8; 64]);
    assert_eq!(first(s), Ok((4, 4)));
}

#[test]
fn truncated_jpeg_is_damaged() {
    let mut s = rgb_jpeg(64, 64);
    let n = s.data.len();
    s.data.truncate(n * 2 / 3);
    assert_eq!(first(s), Err(SkipReason::Damaged));
    let mut s = rgb_jpeg(64, 64);
    s.data.truncate(20);
    assert_eq!(first(s), Err(SkipReason::Damaged));
}

#[test]
fn indirect_references_are_resolved() {
    // Predictor parms behind a reference are honoured, not ignored.
    let raw = [1u8, 10, 1, 1, 2, 5, 5, 5];
    let mut s = flate_image(1, 3, 2);
    s.data = zlib_bytes(&raw);
    let s = with(
        s,
        "@DecodeParms",
        Object::Dictionary(dictionary! {"Predictor" => 15, "Columns" => 4}),
    );
    assert_eq!(first(s), Err(SkipReason::Damaged));
    // Indirect colour space and filter.
    let s = with(flate_image(3, 4, 4), "@ColorSpace", name("DeviceCMYK"));
    assert_eq!(first(s), Err(SkipReason::Cmyk));
    let s = with(flate_image(3, 4, 4), "@Filter", name("JBIG2Decode"));
    assert_eq!(first(s), Err(SkipReason::Jbig2));
    // Indirect /Decode and /ImageMask and /Mask.
    let inv: Vec<Object> = [1, 0, 1, 0, 1, 0].iter().map(|&v| v.into()).collect();
    let s = with(flate_image(3, 4, 4), "@Decode", Object::Array(inv));
    assert_eq!(first(s), Err(SkipReason::Masked));
    let s = with(flate_image(3, 4, 4), "@ImageMask", Object::Boolean(true));
    assert_eq!(first(s), Err(SkipReason::Masked));
    // Indirect Width.
    let s = with(flate_image(3, 4, 4), "@Width", Object::Integer(0));
    assert_eq!(first(s), Err(SkipReason::Damaged));
}

#[test]
fn flate_bomb_at_the_pixel_cap_is_damaged() {
    // 100 MP declared (exactly the cap), 10 bytes of data: Damaged, and the decoder
    // must not allocate the declared size up front.
    let mut s = flate_image(1, 4, 4);
    s.width = 10_000;
    s.height = 10_000;
    s.data = zlib_bytes(&[1u8; 4]);
    assert_eq!(first(s), Err(SkipReason::Damaged));
}

// ---- pixel-exact decoding ----

use compress::decode_first_image;

fn paeth(a: u8, b: u8, c: u8) -> u8 {
    let (ia, ib, ic) = (i32::from(a), i32::from(b), i32::from(c));
    let p = ia + ib - ic;
    let (pa, pb, pc) = ((p - ia).abs(), (p - ib).abs(), (p - ic).abs());
    if pa <= pb && pa <= pc {
        a
    } else if pb <= pc {
        b
    } else {
        c
    }
}

/// Hand-encodes `px` (rows of `stride` bytes) with PNG filter `tag` on every row.
fn png_encode(px: &[u8], stride: usize, bpp: usize, tag: u8) -> Vec<u8> {
    let rows = px.len() / stride;
    let mut out = Vec::new();
    for r in 0..rows {
        out.push(tag);
        for i in 0..stride {
            let x = px[r * stride + i];
            let a = if i >= bpp {
                px[r * stride + i - bpp]
            } else {
                0
            };
            let b = if r > 0 { px[(r - 1) * stride + i] } else { 0 };
            let c = if r > 0 && i >= bpp {
                px[(r - 1) * stride + i - bpp]
            } else {
                0
            };
            let pred = match tag {
                0 => 0,
                1 => a,
                2 => b,
                3 => ((u16::from(a) + u16::from(b)) / 2) as u8,
                _ => paeth(a, b, c),
            };
            out.push(x.wrapping_sub(pred));
        }
    }
    out
}

fn pattern(n: usize) -> Vec<u8> {
    (0..n)
        .map(|i| ((i * 37 + i * i * 11) % 256) as u8)
        .collect()
}

fn predicted(comps: u32, w: u32, h: u32, tag: u8, px: &[u8]) -> ImageSpec {
    let mut s = flate_image(comps, w, h);
    s.data = zlib_bytes(&png_encode(px, (w * comps) as usize, comps as usize, tag));
    with(
        s,
        "DecodeParms",
        Object::Dictionary(dictionary! {
            "Predictor" => 15, "Columns" => i64::from(w), "Colors" => i64::from(comps),
        }),
    )
}

#[test]
fn every_png_predictor_decodes_to_exact_pixels() {
    for comps in [1u32, 3] {
        for (w, h) in [(7u32, 5u32), (1, 6)] {
            let px = pattern((w * h * comps) as usize);
            for tag in 0..=4u8 {
                let got = decode_first_image(&image_pdf(predicted(comps, w, h, tag, &px)));
                assert_eq!(
                    got,
                    Ok((w, h, px.clone())),
                    "comps {comps} {w}x{h} filter {tag}"
                );
            }
        }
    }
}

#[test]
fn mixed_filters_per_row_decode_exactly() {
    // Row tags cycle 0..=4 (what real PNG encoders emit).
    let (w, h, comps) = (6u32, 10u32, 3u32);
    let px = pattern((w * h * comps) as usize);
    let stride = (w * comps) as usize;
    let mut raw = Vec::new();
    for r in 0..h as usize {
        let tag = (r % 5) as u8;
        // Encode the row against the true previous row.
        let rows = &px[..(r + 1) * stride];
        let enc = png_encode(rows, stride, comps as usize, tag);
        raw.extend_from_slice(&enc[r * (stride + 1)..]);
    }
    let mut s = flate_image(comps, w, h);
    s.data = zlib_bytes(&raw);
    let s = with(
        s,
        "DecodeParms",
        Object::Dictionary(dictionary! {"Predictor" => 15, "Columns" => 6, "Colors" => 3}),
    );
    assert_eq!(decode_first_image(&image_pdf(s)), Ok((w, h, px)));
}

#[test]
fn predictor_colors_mismatch_is_damaged() {
    let px = pattern(4 * 4 * 3);
    let s = with(
        predicted(3, 4, 4, 1, &px),
        "DecodeParms",
        Object::Dictionary(dictionary! {"Predictor" => 15, "Columns" => 4, "Colors" => 1}),
    );
    assert_eq!(first(s), Err(SkipReason::Damaged));
}

#[test]
fn plain_flate_decodes_to_its_exact_ramp() {
    let ramp: Vec<u8> = (0..9 * 4 * 3).map(|i| (i % 251) as u8).collect();
    assert_eq!(
        decode_first_image(&image_pdf(flate_image(3, 9, 4))),
        Ok((9, 4, ramp))
    );
}

fn gradient_jpeg(w: u32, h: u32) -> (Vec<u8>, Vec<u8>) {
    let mut rgb = Vec::new();
    for y in 0..h {
        for x in 0..w {
            rgb.extend_from_slice(&[(x * 255 / w) as u8, (y * 255 / h) as u8, 128]);
        }
    }
    let mut data = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut data, 95)
        .encode(&rgb, w, h, image::ExtendedColorType::Rgb8)
        .unwrap();
    (rgb, data)
}

#[test]
fn jpeg_decodes_approximately_to_its_source() {
    let (rgb, data) = gradient_jpeg(64, 48);
    let mut s = rgb_jpeg(64, 48);
    s.data = data;
    let (w, h, got) = decode_first_image(&image_pdf(s)).unwrap();
    assert_eq!((w, h, got.len()), (64, 48, rgb.len()));
    let sum: u64 = rgb
        .iter()
        .zip(&got)
        .map(|(a, b)| u64::from(a.abs_diff(*b)))
        .sum();
    assert!(
        sum / (rgb.len() as u64) <= 3,
        "mean error {}",
        sum / rgb.len() as u64
    );
}

#[test]
fn midstream_jpeg_corruption_is_tolerated() {
    // Documented limit: lenient decode with an intact EOI yields a picture, not an
    // error (see the doc comment in images/decode.rs).
    let (_, mut data) = gradient_jpeg(64, 48);
    let mid = data.len() / 2;
    for b in &mut data[mid..mid + 16] {
        *b ^= 0x5A;
    }
    // Keep the entropy data free of accidental markers.
    for b in &mut data[mid..mid + 16] {
        if *b == 0xFF {
            *b = 0x12;
        }
    }
    let mut s = rgb_jpeg(64, 48);
    s.data = data;
    assert_eq!(first(s), Ok((64, 48)));
}

// ---------------------------------------------------------------------------
// The image rewrite pass (Task 5), through `plan`.

fn run_with(pdf: &[u8], s: Settings, limits: &Limits) -> CompressedDoc {
    plan(pdf, None, &s, limits, &AtomicBool::new(false), &|_| {}).unwrap()
}

fn run(pdf: &[u8], s: Settings) -> CompressedDoc {
    run_with(pdf, s, &Limits::default())
}

fn is_image(s: &Stream) -> bool {
    s.dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) == Some(b"Image")
}

/// Every image XObject stream, by object id.
fn image_streams(pdf: &[u8]) -> Vec<(ObjectId, Stream)> {
    let d = Document::load_mem(pdf).unwrap();
    d.objects
        .iter()
        .filter_map(|(id, o)| match o {
            Object::Stream(s) if is_image(s) => Some((*id, s.clone())),
            _ => None,
        })
        .collect()
}

/// Decodes image `id` of `pdf` and checks the samples agree with its dictionary.
fn decoded(pdf: &[u8], id: ObjectId, s: &Stream) -> Vec<u8> {
    let (w, h, px) = decode_image(pdf, id).unwrap();
    assert_eq!(
        (i64::from(w), i64::from(h)),
        (int(s, b"Width"), int(s, b"Height"))
    );
    px
}

/// Mean sample value per channel.
fn means(px: &[u8], comps: usize) -> Vec<f64> {
    let n = (px.len() / comps) as f64;
    (0..comps)
        .map(|c| {
            px.iter()
                .skip(c)
                .step_by(comps)
                .map(|&v| f64::from(v))
                .sum::<f64>()
                / n
        })
        .collect()
}

fn inflate(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    std::io::Read::read_to_end(&mut flate2::read::ZlibDecoder::new(data), &mut out).unwrap();
    out
}

fn int(s: &Stream, key: &[u8]) -> i64 {
    s.dict.get(key).unwrap().as_i64().unwrap()
}

fn filter(s: &Stream) -> Vec<u8> {
    s.dict.get(b"Filter").unwrap().as_name().unwrap().to_vec()
}

/// The single image that is not referenced as another image's `/SMask`.
fn parent_and_mask(pdf: &[u8]) -> (Stream, Stream) {
    let imgs = image_streams(pdf);
    let parent = imgs
        .iter()
        .find(|(_, s)| s.dict.get(b"SMask").is_ok())
        .unwrap()
        .1
        .clone();
    let mid = parent.dict.get(b"SMask").unwrap().as_reference().unwrap();
    let mask = imgs.iter().find(|(id, _)| *id == mid).unwrap().1.clone();
    (parent, mask)
}

fn smask_spec(parent: ImageSpec, mask: Stream) -> ImageSpec {
    with(parent, "SMask", Object::Stream(mask))
}

#[test]
fn target_pixels_rules() {
    assert_eq!(target_pixels((3000, 3000), (10.0, 10.0), 300), None); // 300 dpi already
    assert_eq!(
        target_pixels((3000, 3000), (5.0, 5.0), 300),
        Some((1500, 1500))
    );
    assert_eq!(target_pixels((1000, 1000), (5.0, 5.0), 300), None); // never upscale
    assert_eq!(target_pixels((370, 370), (1.0, 1.0), 300), Some((300, 300)));
    assert_eq!(target_pixels((350, 350), (1.0, 1.0), 300), None); // within 1.2x
                                                                  // Per axis: only one axis over the threshold still clamps both to their targets.
    assert_eq!(
        target_pixels((1000, 310), (1.0, 1.0), 300),
        Some((300, 300))
    );
    // At least one pixel, and garbage sizes never resample.
    assert_eq!(target_pixels((100, 100), (0.001, 0.001), 72), Some((1, 1)));
    assert_eq!(target_pixels((100, 100), (f32::NAN, 1.0), 72), None);
    assert_eq!(target_pixels((100, 100), (0.0, 1.0), 72), None);
}

#[test]
fn photo_is_downsampled_and_smaller() {
    let pdf = fixtures::photo_pdf(2, 3000);
    let out = run(&pdf, Settings::rung(150, 62));
    assert!(out.report.bytes_after * 2 < out.report.bytes_before);
    assert_eq!(out.report.images.total, 2);
    assert_eq!(out.report.images.recompressed, 2);
    let imgs = image_streams(&out.bytes);
    assert_eq!(imgs.len(), 2);
    let src = image_streams(&pdf);
    for ((id, s), (sid, ss)) in imgs.iter().zip(&src) {
        assert_eq!((int(s, b"Width"), int(s, b"Height")), (1275, 1650)); // ceil(8.5|11 * 150)
        assert_eq!(filter(s), b"DCTDecode");
        // The new stream decodes to its declared size and keeps the picture's tone.
        let new = means(&decoded(&out.bytes, *id, s), 3);
        let old = means(&decoded(&pdf, *sid, ss), 3);
        for (a, b) in new.iter().zip(&old) {
            assert!((a - b).abs() < 6.0, "{new:?} vs {old:?}");
        }
    }
    let sum: i64 = out.report.steps.iter().map(|s| s.bytes_saved).sum();
    assert_eq!(
        sum,
        out.report.bytes_before as i64 - out.report.bytes_after as i64
    );
    let images_step = out
        .report
        .steps
        .iter()
        .find(|s| s.step == compress::Step::Images)
        .unwrap();
    assert!(images_step.bytes_saved > 0);
}

#[test]
fn image_under_threshold_is_reencoded_without_resampling() {
    let pdf = image_pdf(noisy_jpeg(300, 95));
    let before = image_streams(&pdf)[0].1.content.len();
    let out = run(&pdf, Settings::rung(300, 60));
    let (_, s) = image_streams(&out.bytes).remove(0);
    assert_eq!((int(&s, b"Width"), int(&s, b"Height")), (300, 300));
    assert!(s.content.len() < before);
    assert_eq!(out.report.images.recompressed, 1);
    assert_eq!(out.report.images.kept, 0);
}

#[test]
fn image_under_threshold_kept_when_not_smaller() {
    let pdf = image_pdf(noisy_jpeg(300, 20));
    let before = image_streams(&pdf)[0].1.content.clone();
    let out = run(&pdf, Settings::rung(300, 85));
    let (_, s) = image_streams(&out.bytes).remove(0);
    assert_eq!(s.content, before);
    assert_eq!(out.report.images.kept, 1);
    assert_eq!(out.report.images.recompressed, 0);
}

#[test]
fn low_dpi_high_quality_file_can_reach_target() {
    let pdf = fixtures::scan_jpeg_pdf(2, 96, 95);
    let out = run(&pdf, Settings::rung(300, 40));
    assert!((out.report.bytes_after as f64) < 0.6 * out.report.bytes_before as f64);
    for (_, s) in image_streams(&out.bytes) {
        assert_eq!(int(&s, b"Width"), 816);
        assert_eq!(int(&s, b"Height"), 1056);
    }
    assert_eq!(out.report.images.recompressed, 2);
}

#[test]
fn shared_image_rewritten_once_at_largest_size() {
    let pdf = fixtures::shared_photo_pdf(1200);
    let out = run(&pdf, Settings::rung(150, 62));
    let imgs = image_streams(&out.bytes);
    assert_eq!(imgs.len(), 1);
    assert_eq!(int(&imgs[0].1, b"Width"), 600); // 4 in x 150
    assert_eq!(int(&imgs[0].1, b"Height"), 600);
    assert_eq!(out.report.images.total, 1);
    assert_eq!(out.report.images.recompressed, 1);
}

#[test]
fn smask_follows_parent_and_stays_flate() {
    let pdf = image_pdf(smask_spec(rgb_jpeg(2000, 2000), gray_flate_stream(2000)));
    let out = run(&pdf, Settings::rung(300, 85));
    let (parent, mask) = parent_and_mask(&out.bytes);
    assert_eq!(
        (int(&parent, b"Width"), int(&parent, b"Height")),
        (300, 300)
    );
    assert_eq!((int(&mask, b"Width"), int(&mask, b"Height")), (300, 300));
    assert_eq!(filter(&mask), b"FlateDecode");
    assert_eq!(int(&mask, b"BitsPerComponent"), 8);
    assert_eq!(inflate(&mask.content).len(), 300 * 300);
    let pid = image_streams(&out.bytes)
        .into_iter()
        .find(|(_, s)| s.dict.get(b"SMask").is_ok())
        .unwrap()
        .0;
    assert_eq!(decoded(&out.bytes, pid, &parent).len(), 300 * 300 * 3);
    // The mask is not an image of its own in the counts.
    assert_eq!(out.report.images.total, 1);
    assert_eq!(out.report.images.recompressed, 1);
}

#[test]
fn smask_with_matte_is_skipped_with_its_parent() {
    let mut mask = gray_flate_stream(400);
    mask.dict.set("Matte", vec![0.into(), 0.into(), 0.into()]);
    let pdf = image_pdf(smask_spec(rgb_jpeg(400, 400), mask));
    let (p0, m0) = parent_and_mask(&pdf);
    let out = run(&pdf, Settings::rung(150, 62));
    let (p1, m1) = parent_and_mask(&out.bytes);
    assert_eq!(p1.content, p0.content);
    assert_eq!(m1.content, m0.content);
    assert_eq!(
        out.report.images.skipped,
        vec![SkipCount {
            reason: SkipReason::Masked,
            count: 1
        }]
    );
}

#[test]
fn smask_with_decode_is_skipped_with_its_parent() {
    let mut mask = gray_flate_stream(400);
    mask.dict.set("Decode", vec![1.into(), 0.into()]);
    let pdf = image_pdf(smask_spec(rgb_jpeg(400, 400), mask));
    let (p0, m0) = parent_and_mask(&pdf);
    let out = run(&pdf, Settings::rung(150, 62));
    let (p1, m1) = parent_and_mask(&out.bytes);
    assert_eq!(p1.content, p0.content);
    assert_eq!(m1.content, m0.content);
    assert_eq!(out.report.images.recompressed, 0);
    assert_eq!(out.report.images.unsupported(), 1);
}

#[test]
fn smask_of_other_depth_keeps_its_bytes_while_parent_changes() {
    let mut mask = gray_flate_stream(64);
    mask.dict.set("BitsPerComponent", 16);
    let pdf = image_pdf(smask_spec(rgb_jpeg(400, 400), mask));
    let (_, m0) = parent_and_mask(&pdf);
    let out = run(&pdf, Settings::rung(150, 62));
    let (p1, m1) = parent_and_mask(&out.bytes);
    assert_eq!(m1.content, m0.content);
    assert_eq!(int(&m1, b"BitsPerComponent"), 16);
    assert_eq!(int(&p1, b"Width"), 150);
    assert_eq!(out.report.images.recompressed, 1);
}

fn two_colour_rgb(w: u32, h: u32, predictor_rows: bool) -> Vec<u8> {
    let mut raw = Vec::new();
    for y in 0..h {
        if predictor_rows {
            raw.push(0); // PNG "None" row tag
        }
        for x in 0..w {
            let on = ((x / 50) + (y / 50)) % 2 == 0;
            raw.extend_from_slice(if on { &[200, 20, 20] } else { &[255, 255, 255] });
        }
    }
    raw
}

#[test]
fn line_art_flate_stays_flate() {
    let mut spec = flate_image(3, 1000, 1000);
    spec.data = zlib_bytes(&two_colour_rgb(1000, 1000, true));
    let spec = with(
        spec,
        "DecodeParms",
        Object::Dictionary(dictionary! {"Predictor" => 15, "Colors" => 3, "Columns" => 1000}),
    );
    let pdf = image_pdf(spec);
    let out = run(&pdf, Settings::rung(150, 62));
    let (id, s) = image_streams(&out.bytes).remove(0);
    assert_eq!(filter(&s), b"FlateDecode");
    assert_eq!(int(&s, b"Width"), 150);
    // Decodes to 150 x 150 RGB with the two colours where the blocks were.
    let px = decoded(&out.bytes, id, &s);
    let at = |x: usize, y: usize| &px[(y * 150 + x) * 3..(y * 150 + x) * 3 + 3];
    let near = |p: &[u8], c: [u8; 3]| p.iter().zip(c).all(|(a, b)| a.abs_diff(b) <= 12);
    assert!(near(at(3, 3), [200, 20, 20]), "{:?}", at(3, 3));
    assert!(near(at(11, 3), [255, 255, 255]), "{:?}", at(11, 3));
    assert_eq!(out.report.images.recompressed, 1);
    // Rewritten images drop the predictor parameters.
    assert!(s.dict.get(b"DecodeParms").is_err());
}

#[test]
fn kept_image_keeps_its_decode_parms() {
    // Each row is the row above plus a random 0 or 1 per pixel: tiny with the Up
    // predictor, noisy (large) for both JPEG and Flate without it.
    let mut seed = 3u64;
    let mut bit = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed as u8
    };
    let mut raw = vec![0u8];
    raw.extend((0..300).map(|_| bit()));
    for _ in 1..300 {
        raw.push(2); // Up
        raw.extend((0..300).map(|_| bit() & 1));
    }
    let mut spec = flate_image(1, 300, 300);
    spec.data = zlib_bytes(&raw);
    let spec = with(
        spec,
        "DecodeParms",
        Object::Dictionary(dictionary! {"Predictor" => 15, "Columns" => 300}),
    );
    let pdf = image_pdf(spec);
    let before = image_streams(&pdf)[0].1.clone();
    let out = run(&pdf, Settings::rung(300, 85));
    let (_, s) = image_streams(&out.bytes).remove(0);
    assert_eq!(out.report.images.kept, 1);
    assert_eq!(s.content, before.content);
    assert_eq!(
        s.dict.get(b"DecodeParms").ok(),
        before.dict.get(b"DecodeParms").ok()
    );
}

#[test]
fn never_grows_an_image() {
    let pdf = image_pdf(noisy_jpeg(40, 30));
    let before = image_streams(&pdf)[0].1.content.clone();
    let out = run(&pdf, Settings::rung(30, 95));
    let (_, s) = image_streams(&out.bytes).remove(0);
    // Resampled 40 -> 30 px at q95, the noisy q30 source would grow: it is kept.
    assert_eq!(out.report.images.kept, 1);
    assert_eq!(out.report.images.recompressed, 0);
    assert_eq!(s.content, before);
}

#[test]
fn skipped_reasons_are_counted() {
    let out = run(&fixtures::skip_reasons_pdf(), Settings::rung(150, 62));
    let r = &out.report.images;
    assert_eq!(r.total, 3);
    assert_eq!(r.recompressed, 0);
    let one = |reason| SkipCount { reason, count: 1 };
    assert_eq!(
        r.skipped,
        vec![
            one(SkipReason::Jbig2),
            one(SkipReason::Cmyk),
            one(SkipReason::Inline),
            one(SkipReason::Unplaced),
        ]
    );
}

#[test]
fn cancel_stops_the_pass() {
    let pdf = fixtures::photo_pdf(1, 200);
    let r = plan(
        &pdf,
        None,
        &Settings::rung(150, 62),
        &Limits::default(),
        &AtomicBool::new(true),
        &|_| {},
    );
    assert_eq!(r.unwrap_err(), CompressError::Cancelled);
}

#[test]
fn cancel_during_images_stops_the_pass() {
    let pdf = fixtures::photo_pdf(4, 400);
    let cancel = AtomicBool::new(false);
    let limits = Limits {
        threads: 1,
        ..Limits::default()
    };
    let r = plan(
        &pdf,
        None,
        &Settings::rung(72, 62),
        &limits,
        &cancel,
        &|p| {
            if let Progress::Rung { images_done, .. } = p {
                if images_done >= 1 {
                    cancel.store(true, Ordering::Relaxed);
                }
            }
        },
    );
    assert_eq!(r.unwrap_err(), CompressError::Cancelled);
}

#[test]
fn text_and_fonts_survive() {
    let pdf = fixtures::mixed_pdf();
    let fonts = |bytes: &[u8]| {
        Document::load_mem(bytes)
            .unwrap()
            .objects
            .values()
            .filter(|o| {
                o.as_dict()
                    .ok()
                    .and_then(|d| d.get(b"Type").ok())
                    .and_then(|t| t.as_name().ok())
                    == Some(b"Font")
            })
            .count()
    };
    let out = run(&pdf, Settings::rung(96, 40));
    assert_eq!(out.report.images.recompressed, 1);
    let d = Document::load_mem(&out.bytes).unwrap();
    assert!(d.extract_text(&[1]).unwrap().contains("Quarterly"));
    assert_eq!(fonts(&out.bytes), fonts(&pdf));
    assert!(fonts(&pdf) > 0);
}

#[test]
fn output_is_identical_across_thread_counts() {
    let pdf = image_pdf(smask_spec(rgb_jpeg(900, 700), gray_flate_stream(800)));
    let photos = fixtures::photo_pdf(6, 700);
    for (doc, s) in [
        (&pdf, Settings::rung(150, 62)),
        (&photos, Settings::rung(120, 50)),
    ] {
        let one = run_with(
            doc,
            s,
            &Limits {
                threads: 1,
                ..Limits::default()
            },
        );
        let four = run_with(
            doc,
            s,
            &Limits {
                threads: 4,
                ..Limits::default()
            },
        );
        // Every image alone in flight (the budget is smaller than any image).
        let serial_budget = run_with(
            doc,
            s,
            &Limits {
                threads: 4,
                inflight_bytes: 1,
                ..Limits::default()
            },
        );
        assert!(one.report.images.recompressed > 0);
        assert_eq!(one.bytes, four.bytes);
        assert_eq!(one.bytes, serial_budget.bytes);
        assert_eq!(one.report, four.report);
    }
}

#[test]
fn lossless_settings_leave_images_alone() {
    let pdf = fixtures::photo_pdf(1, 300);
    let out = run(&pdf, Settings::lossless());
    assert_eq!(
        image_streams(&out.bytes)[0].1.content,
        image_streams(&pdf)[0].1.content
    );
    assert_eq!(out.report.images.recompressed, 0);
}

#[test]
#[ignore = "release-mode performance check: cargo test -p compress --release -- --ignored perf_100_scan_pages"]
fn perf_100_scan_pages() {
    let pdf = fixtures::scan_pdf(100, 300);
    let t = std::time::Instant::now();
    let out = run(&pdf, Settings::rung(150, 62));
    let secs = t.elapsed().as_secs_f64();
    eprintln!(
        "perf_100_scan_pages: {secs:.2} s, {} -> {} bytes, {} images recompressed",
        out.report.bytes_before, out.report.bytes_after, out.report.images.recompressed
    );
    assert_eq!(out.report.images.recompressed, 100);
    assert!(secs < 20.0, "took {secs:.2} s");
}

#[test]
fn too_wide_for_jpeg_falls_back_to_flate() {
    // 70,000 px wide: beyond JPEG's 65,535 limit, so only Flate can re-encode it.
    let (w, h) = (70_000u32, 2u32);
    let raw: Vec<u8> = (0..w * h).map(|i| (i % 251) as u8).collect();
    let mut stored = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::none());
    std::io::Write::write_all(&mut stored, &raw).unwrap();
    let mut spec = flate_image(1, w, h);
    spec.data = stored.finish().unwrap();
    let pdf = image_pdf(spec);
    let out = run(&pdf, Settings::rung(70_000, 85));
    let (_, s) = image_streams(&out.bytes).remove(0);
    assert_eq!(out.report.images.recompressed, 1);
    assert_eq!(filter(&s), b"FlateDecode");
    assert_eq!(int(&s, b"Width"), 70_000);
}

#[test]
fn progress_is_monotonic_and_starts_at_zero() {
    let pdf = fixtures::photo_pdf(8, 300);
    let seen = std::sync::Mutex::new(Vec::new());
    let limits = Limits {
        threads: 4,
        ..Limits::default()
    };
    plan(
        &pdf,
        None,
        &Settings::rung(72, 62),
        &limits,
        &AtomicBool::new(false),
        &|p| {
            if let Progress::Rung {
                images_done,
                images_total,
                ..
            } = p
            {
                seen.lock().unwrap().push((images_done, images_total));
            }
        },
    )
    .unwrap();
    let seen = seen.into_inner().unwrap();
    assert_eq!(seen, (0..=8).map(|d| (d, 8)).collect::<Vec<_>>());
}

#[test]
fn a_pass_without_images_still_reports_progress() {
    let seen = std::sync::Mutex::new(Vec::new());
    plan(
        &fixtures::text_pdf(1),
        None,
        &Settings::rung(150, 62),
        &Limits::default(),
        &AtomicBool::new(false),
        &|p| seen.lock().unwrap().push(p),
    )
    .unwrap();
    let seen = seen.into_inner().unwrap();
    assert!(seen.iter().any(|p| matches!(
        p,
        Progress::Rung {
            images_done: 0,
            images_total: 0,
            dpi: 150,
            ..
        }
    )));
}

#[test]
fn mask_keeps_its_bytes_when_no_parent_is_rewritten() {
    // A resampled q100 re-encode of a noisy q20 parent is larger, so the parent is kept;
    // its (resampled, smaller) mask must then stay as it was too.
    let parent = with(
        noisy_jpeg(600, 20),
        "SMask",
        Object::Stream(gray_flate_stream(600)),
    );
    let pdf = image_pdf(parent);
    let (p0, m0) = parent_and_mask(&pdf);
    let out = run(&pdf, Settings::rung(300, 100));
    assert_eq!(out.report.images.kept, 1);
    let (p1, m1) = parent_and_mask(&out.bytes);
    assert_eq!(p1.content, p0.content);
    assert_eq!(m1.content, m0.content);
    assert_eq!(int(&m1, b"Width"), 600);
}

fn mask_of(pdf: &[u8]) -> Stream {
    let imgs = image_streams(pdf);
    let mid = imgs
        .iter()
        .find_map(|(_, s)| s.dict.get(b"SMask").ok())
        .unwrap()
        .as_reference()
        .unwrap();
    imgs.into_iter().find(|(id, _)| *id == mid).unwrap().1
}

#[test]
fn shared_smask_follows_the_largest_parent() {
    // Parents drawn at 1 in and 2 in: targets 150 and 300 px, so the mask becomes 300.
    let pdf = fixtures::smask_pages_pdf(1200, &[1.0, 2.0], None);
    let out = run(&pdf, Settings::rung(150, 62));
    assert_eq!(out.report.images.total, 2);
    assert_eq!(out.report.images.recompressed, 2);
    let mut widths: Vec<i64> = image_streams(&out.bytes)
        .iter()
        .filter(|(_, s)| s.dict.get(b"SMask").is_ok())
        .map(|(_, s)| int(s, b"Width"))
        .collect();
    widths.sort();
    assert_eq!(widths, vec![150, 300]);
    let mask = mask_of(&out.bytes);
    assert_eq!((int(&mask, b"Width"), int(&mask, b"Height")), (300, 300));
    assert_eq!(inflate(&mask.content).len(), 300 * 300);
}

#[test]
fn smask_also_drawn_directly_keeps_its_size_and_is_not_counted() {
    let pdf = fixtures::smask_pages_pdf(1200, &[1.0], Some(1.0));
    let before = mask_of(&pdf);
    let out = run(&pdf, Settings::rung(150, 62));
    assert_eq!(out.report.images.total, 1);
    assert_eq!(out.report.images.recompressed, 1);
    let mask = mask_of(&out.bytes);
    assert_eq!(int(&mask, b"Width"), 1200);
    assert_eq!(filter(&mask), b"FlateDecode");
    assert!(mask.content.len() <= before.content.len());
}

#[test]
fn icc_based_colour_space_reference_is_kept() {
    let pdf = image_pdf(cs(flate_image(3, 600, 600), icc(3)));
    let cs_of = |bytes: &[u8]| {
        let d = Document::load_mem(bytes).unwrap();
        let (_, s) = image_streams(bytes).remove(0);
        let a = s
            .dict
            .get(b"ColorSpace")
            .unwrap()
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(a[0], name("ICCBased"));
        let r = a[1].as_reference().unwrap();
        let n = d
            .get_object(r)
            .unwrap()
            .as_stream()
            .unwrap()
            .dict
            .get(b"N")
            .unwrap()
            .clone();
        (r, n)
    };
    let (r0, n0) = cs_of(&pdf);
    let out = run(&pdf, Settings::rung(150, 62));
    assert_eq!(out.report.images.recompressed, 1);
    let (r1, n1) = cs_of(&out.bytes);
    assert_eq!(n0, Object::Integer(3));
    assert_eq!((r1, n1), (r0, n0));
}
