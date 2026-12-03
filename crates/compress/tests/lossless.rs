use compress::{fixtures, plan, CompressError, CompressedDoc, Limits, Settings};
use lopdf::{Document, Object};
use std::sync::atomic::AtomicBool;

fn run(pdf: &[u8], s: Settings) -> CompressedDoc {
    plan(
        pdf,
        None,
        &s,
        &Limits::default(),
        &AtomicBool::new(false),
        &|_| {},
    )
    .unwrap()
}

fn catalog(d: &Document) -> &lopdf::Dictionary {
    let root = d.trailer.get(b"Root").unwrap().as_reference().unwrap();
    d.get_dictionary(root).unwrap()
}

#[test]
fn text_only_shrinks_losslessly_and_keeps_text() {
    let pdf = fixtures::text_pdf(20);
    let out = run(&pdf, Settings::lossless());
    assert!(out.report.bytes_after < out.report.bytes_before);
    assert_eq!(out.report.bytes_after as usize, out.bytes.len());
    let d = Document::load_mem(&out.bytes).unwrap();
    assert_eq!(d.get_pages().len(), 20);
    assert!(d.extract_text(&[1]).unwrap().contains("Quarterly"));
    assert!(out.bytes.starts_with(b"%PDF-1.5") || out.bytes.starts_with(b"%PDF-1.7"));
}

#[test]
fn steps_sum_to_total() {
    let pdf = fixtures::with_orphan(fixtures::with_thumbs(fixtures::text_pdf(5)), 50_000);
    let out = run(&pdf, Settings::lossless());
    let sum: i64 = out.report.steps.iter().map(|s| s.bytes_saved).sum();
    assert_eq!(
        sum,
        out.report.bytes_before as i64 - out.report.bytes_after as i64
    );
}

#[test]
fn xmp_and_thumbs_are_stripped_but_info_kept() {
    let pdf = fixtures::with_thumbs(fixtures::with_xmp(fixtures::text_pdf(3), false));
    let out = run(&pdf, Settings::lossless());
    let d = Document::load_mem(&out.bytes).unwrap();
    assert!(catalog(&d).get(b"Metadata").is_err());
    for id in d.get_pages().values() {
        assert!(d.get_dictionary(*id).unwrap().get(b"Thumb").is_err());
    }
    let info = d.trailer.get(b"Info").unwrap().as_reference().unwrap();
    assert!(d.get_dictionary(info).unwrap().get(b"Title").is_ok());
    assert!(out.bytes.len() < pdf.len());
}

#[test]
fn pdfa_xmp_is_kept() {
    let pdf = fixtures::with_xmp(fixtures::text_pdf(2), true);
    let out = run(&pdf, Settings::lossless());
    let d = Document::load_mem(&out.bytes).unwrap();
    assert!(catalog(&d).get(b"Metadata").is_ok());
}

#[test]
fn orphans_are_pruned() {
    let pdf = fixtures::with_orphan(fixtures::text_pdf(2), 200_000);
    let out = run(&pdf, Settings::lossless());
    assert!(out.report.bytes_after + 150_000 < out.report.bytes_before);
}

#[test]
fn flags_off_change_nothing_but_container() {
    let pdf = fixtures::with_orphan(fixtures::text_pdf(2), 200_000);
    let s = Settings {
        strip_metadata: false,
        remove_unused: false,
        recompress_streams: false,
        ..Settings::lossless()
    };
    let out = run(&pdf, s);
    assert!(out.report.bytes_after + 150_000 > out.report.bytes_before);
    assert!(out.report.steps.iter().take(3).all(|s| s.bytes_saved == 0));
}

#[test]
fn owner_only_input_is_decrypted() {
    let pdf = fixtures::encrypted_owner_only(fixtures::text_pdf(2));
    assert!(Document::load_mem(&pdf).unwrap().was_encrypted());
    let out = run(&pdf, Settings::lossless());
    let d = Document::load_mem(&out.bytes).unwrap();
    assert!(!d.is_encrypted());
    assert!(d.trailer.get(b"Encrypt").is_err());
    assert!(d.extract_text(&[1]).unwrap().contains("Quarterly"));
}

#[test]
fn oversized_input_is_refused() {
    let pdf = fixtures::text_pdf(1);
    let limits = Limits {
        max_input_bytes: 10,
        ..Limits::default()
    };
    let r = plan(
        &pdf,
        None,
        &Settings::lossless(),
        &limits,
        &AtomicBool::new(false),
        &|_| {},
    );
    assert_eq!(r.unwrap_err(), CompressError::TooLarge);
}

#[test]
fn garbage_is_invalid_pdf() {
    let r = plan(
        b"not a pdf",
        None,
        &Settings::lossless(),
        &Limits::default(),
        &AtomicBool::new(false),
        &|_| {},
    );
    assert!(matches!(r, Err(CompressError::InvalidPdf(_))));
}

#[test]
fn cancelled_before_start() {
    let r = plan(
        &fixtures::text_pdf(1),
        None,
        &Settings::lossless(),
        &Limits::default(),
        &AtomicBool::new(true),
        &|_| {},
    );
    assert_eq!(r.unwrap_err(), CompressError::Cancelled);
}

fn image_streams(d: &Document) -> Vec<Vec<u8>> {
    let mut v: Vec<Vec<u8>> = d
        .objects
        .values()
        .filter_map(|o| match o {
            Object::Stream(s)
                if s.dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) == Some(b"Image") =>
            {
                Some(s.content.clone())
            }
            _ => None,
        })
        .collect();
    v.sort();
    v
}

#[test]
fn images_untouched_in_lossless() {
    let pdf = fixtures::photo_pdf(2, 200);
    let before = image_streams(&Document::load_mem(&pdf).unwrap());
    assert_eq!(before.len(), 2);
    let out = run(&pdf, Settings::lossless());
    let after = image_streams(&Document::load_mem(&out.bytes).unwrap());
    assert_eq!(before, after);
}

#[test]
fn fixtures_are_valid_and_deterministic() {
    for pdf in [
        fixtures::photo_pdf(1, 120),
        fixtures::scan_pdf(1, 50),
        fixtures::mixed_pdf(),
    ] {
        let d = Document::load_mem(&pdf).unwrap();
        assert_eq!(d.get_pages().len(), 1);
        let out = run(&pdf, Settings::lossless());
        assert!(Document::load_mem(&out.bytes).is_ok());
    }
    assert_eq!(fixtures::mixed_pdf(), fixtures::mixed_pdf());
    assert_eq!(fixtures::photo_pdf(2, 64), fixtures::photo_pdf(2, 64));
}

fn zlib_none(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::none());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

fn zlib_best(data: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::best());
    e.write_all(data).unwrap();
    e.finish().unwrap()
}

fn big_plain() -> Vec<u8> {
    b"abcdefgh".repeat(20_000)
}

/// Marks a stream with /Marker so it can be found again after the run.
fn marked(pdf: &[u8], add: impl FnOnce(&mut Document)) -> Vec<u8> {
    let mut d = Document::load_mem(pdf).unwrap();
    add(&mut d);
    let mut out = Vec::new();
    d.save_to(&mut out).unwrap();
    out
}

fn find_marked(bytes: &[u8], marker: &str) -> lopdf::Stream {
    let d = Document::load_mem(bytes).unwrap();
    d.objects
        .values()
        .find_map(|o| match o {
            Object::Stream(s)
                if s.dict
                    .get(b"Marker")
                    .is_ok_and(|m| m == &Object::Name(marker.as_bytes().to_vec())) =>
            {
                Some(s.clone())
            }
            _ => None,
        })
        .expect("marked stream survives")
}

fn flate_stream(marker: &str, content: Vec<u8>) -> lopdf::Stream {
    let dict = lopdf::dictionary! {"Marker" => marker, "Filter" => "FlateDecode"};
    lopdf::Stream::new(dict, content)
}

fn keep_alive(d: &mut Document, s: lopdf::Stream) -> lopdf::ObjectId {
    let id = d.add_object(s);
    let page = *d.get_pages().values().next().unwrap();
    let dict = d.get_dictionary_mut(page).unwrap();
    let mut extra = match dict.get(b"Extra") {
        Ok(Object::Array(a)) => a.clone(),
        _ => vec![],
    };
    extra.push(Object::Reference(id));
    dict.set("Extra", Object::Array(extra));
    id
}

#[test]
fn truncated_and_bad_checksum_flate_are_kept_byte_identical() {
    let good = zlib_none(&big_plain());
    let truncated = good[..good.len() - 10].to_vec();
    let mut bad_sum = good.clone();
    let n = bad_sum.len();
    bad_sum[n - 1] ^= 0xff;
    let pdf = marked(&fixtures::text_pdf(1), |d| {
        keep_alive(d, flate_stream("Trunc", truncated.clone()));
        keep_alive(d, flate_stream("BadSum", bad_sum.clone()));
        keep_alive(d, flate_stream("Good", good.clone()));
    });
    let out = run(&pdf, Settings::lossless());
    assert_eq!(find_marked(&out.bytes, "Trunc").content, truncated);
    assert_eq!(find_marked(&out.bytes, "BadSum").content, bad_sum);
    // A valid stream is still recompressed.
    assert!(find_marked(&out.bytes, "Good").content.len() < good.len());
}

#[test]
fn indirect_or_predictor_decode_parms_are_kept() {
    let content = zlib_none(&big_plain());
    let pdf = marked(&fixtures::text_pdf(1), |d| {
        let parms = d.add_object(lopdf::dictionary! {"Predictor" => 12, "Columns" => 4});
        let mut s = flate_stream("Indirect", content.clone());
        s.dict.set("DecodeParms", Object::Reference(parms));
        keep_alive(d, s);
        let mut s = flate_stream("Direct", content.clone());
        s.dict.set(
            "DecodeParms",
            lopdf::dictionary! {"Predictor" => 12, "Columns" => 4},
        );
        keep_alive(d, s);
    });
    let out = run(&pdf, Settings::lossless());
    for m in ["Indirect", "Direct"] {
        let s = find_marked(&out.bytes, m);
        assert_eq!(s.content, content, "{m}");
        assert!(s.dict.get(b"DecodeParms").is_ok(), "{m}");
    }
}

#[test]
fn pdfa_xmp_stream_stays_unfiltered() {
    let pdf = fixtures::with_xmp(fixtures::text_pdf(1), true);
    let before = Document::load_mem(&pdf).unwrap();
    let xmp = |d: &Document| {
        d.objects
            .values()
            .find_map(|o| match o {
                Object::Stream(s)
                    if s.dict.get(b"Type").ok().and_then(|t| t.as_name().ok())
                        == Some(b"Metadata") =>
                {
                    Some(s.clone())
                }
                _ => None,
            })
            .unwrap()
    };
    let orig = xmp(&before);
    let out = run(&pdf, Settings::lossless());
    let after = xmp(&Document::load_mem(&out.bytes).unwrap());
    assert!(after.dict.get(b"Filter").is_err());
    assert_eq!(after.content, orig.content);
}

#[test]
fn undecodable_xmp_is_kept_not_stripped() {
    let pdf = marked(&fixtures::text_pdf(1), |d| {
        let xmp = format!("pdfaid:part=\"1\" {}", "x".repeat(5000)).into_bytes();
        let mut s = lopdf::Stream::new(
            lopdf::dictionary! {"Type" => "Metadata", "Subtype" => "XML", "Filter" => "FlateDecode"},
            zlib_best(&xmp),
        );
        s.dict.set("Length", s.content.len() as i64);
        let id = d.add_object(s);
        let root = d.trailer.get(b"Root").unwrap().as_reference().unwrap();
        d.get_dictionary_mut(root).unwrap().set("Metadata", id);
    });
    let limits = Limits {
        max_stream_bytes: 100,
        ..Limits::default()
    };
    let out = plan(
        &pdf,
        None,
        &Settings::lossless(),
        &limits,
        &AtomicBool::new(false),
        &|_| {},
    )
    .unwrap();
    let d = Document::load_mem(&out.bytes).unwrap();
    assert!(catalog(&d).get(b"Metadata").is_ok());
}

#[test]
fn user_password_is_protected_without_it_and_opens_with_it() {
    let pdf = fixtures::encrypted_user_password(fixtures::text_pdf(1), "userpw");
    let go = |pw: Option<&str>| {
        plan(
            &pdf,
            pw,
            &Settings::lossless(),
            &Limits::default(),
            &AtomicBool::new(false),
            &|_| {},
        )
    };
    assert_eq!(go(None).unwrap_err(), CompressError::Protected);
    assert_eq!(go(Some("wrong")).unwrap_err(), CompressError::Protected);
    let out = go(Some("userpw")).unwrap();
    let d = Document::load_mem(&out.bytes).unwrap();
    assert!(!d.is_encrypted());
    assert!(d.extract_text(&[1]).unwrap().contains("Quarterly"));
}
