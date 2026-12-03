//! Robustness suite (Task 7, R17, R22): hostile images and documents, and seeded
//! mutations of a valid file.
//!
//! The contract every case checks (`run`): `plan`/`search` return `Ok` or a typed
//! `Err` within a time limit, never panic, and every `Ok` output reloads in lopdf with
//! the input's page count. Memory is measured with a counting global allocator: every
//! byte requested from the system allocator by any thread counts, so `peak` is the
//! high-water mark of live heap bytes during the call above what was live before it.
//! The tests in this file are serialised (`serial`), so no other test's allocations
//! are counted.

use compress::fixtures::{
    self, bogus_encrypt_pdf, cmyk_jpeg, cyclic_and_deep_forms_pdf, empty_page_pdf, flate_bomb,
    flate_image, gray_flate_stream, image_pdf, images_pdf, inline_images_pdf, noisy_jpeg, rgb_jpeg,
    shared_image_pages_pdf, wrong_type_entries_pdf, zlib_bytes, ImageSpec,
};
use compress::{
    plan, search, search_trace, CompressError, CompressedDoc, ImageReport, Limits, Settings,
    SkipCount, SkipReason, Target, MB,
};
use lopdf::{dictionary, Document, Object, ObjectId, Stream};
use std::alloc::{GlobalAlloc, Layout, System};
use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{mpsc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// Harness: counting allocator, serialisation, the contract.

struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

fn grew(n: usize) {
    let now = LIVE.fetch_add(n, Ordering::Relaxed) + n;
    PEAK.fetch_max(now, Ordering::Relaxed);
}

fn shrank(n: usize) {
    LIVE.fetch_sub(n, Ordering::Relaxed);
}

// SAFETY: every call is forwarded to `System` unchanged; only counters are updated.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            grew(layout.size());
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            grew(layout.size());
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) };
        shrank(layout.size());
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            if new_size >= layout.size() {
                grew(new_size - layout.size());
            } else {
                shrank(layout.size() - new_size);
            }
        }
        p
    }
}

#[global_allocator]
static ALLOC: Counting = Counting;

static SERIAL: Mutex<()> = Mutex::new(());

/// Serialises the tests of this file, so the allocator's peak belongs to one call.
fn serial() -> MutexGuard<'static, ()> {
    SERIAL.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug, Clone, Copy)]
enum Call {
    Plan(Settings),
    Search(Target),
}

struct Run {
    result: Result<CompressedDoc, CompressError>,
    elapsed: Duration,
    /// Peak live heap bytes during the call, above the bytes live before it.
    peak: usize,
}

const TIMEOUT: Duration = Duration::from_secs(30);

fn page_count(pdf: &[u8]) -> Option<usize> {
    Document::load_mem(pdf).ok().map(|d| d.get_pages().len())
}

fn describe(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<&str>()
        .map(|s| (*s).to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "non-string panic".into())
}

/// Runs one call on its own thread under `timeout` and checks the contract.
fn run_timed(input: &[u8], call: Call, limits: Limits, timeout: Duration, label: &str) -> Run {
    let (tx, rx) = mpsc::channel();
    let owned = input.to_vec();
    std::thread::spawn(move || {
        let cancel = AtomicBool::new(false);
        let base = LIVE.load(Ordering::Relaxed);
        PEAK.store(base, Ordering::Relaxed);
        let start = Instant::now();
        let r = catch_unwind(AssertUnwindSafe(|| match call {
            Call::Plan(s) => plan(&owned, None, &s, &limits, &cancel, &|_| {}),
            Call::Search(t) => search(&owned, None, t, &limits, &cancel, &|_| {}).map(|o| {
                assert_eq!(o.target_met, o.doc.bytes.len() as u64 <= o.target);
                o.doc
            }),
        }));
        let elapsed = start.elapsed();
        let peak = PEAK.load(Ordering::Relaxed).saturating_sub(base);
        let _ = tx.send((r.map_err(|p| describe(&*p)), elapsed, peak));
    });
    let (r, elapsed, peak) = match rx.recv_timeout(timeout) {
        Ok(v) => v,
        Err(_) => panic!("{label}: {call:?} did not finish within {timeout:?}"),
    };
    let result = match r {
        Ok(result) => result,
        Err(msg) => panic!("{label}: {call:?} panicked: {msg}"),
    };
    if let Ok(doc) = &result {
        assert_eq!(doc.report.bytes_after, doc.bytes.len() as u64, "{label}");
        assert_eq!(doc.report.bytes_before, input.len() as u64, "{label}");
        let before = page_count(input);
        assert!(
            before.is_some(),
            "{label}: Ok for an input lopdf cannot load"
        );
        assert_eq!(
            page_count(&doc.bytes),
            before,
            "{label}: page count changed"
        );
    }
    Run {
        result,
        elapsed,
        peak,
    }
}

fn run(input: &[u8], call: Call, limits: Limits) -> Run {
    run_timed(input, call, limits, TIMEOUT, "case")
}

fn ok(input: &[u8], call: Call) -> CompressedDoc {
    run(input, call, Limits::default())
        .result
        .unwrap_or_else(|e| panic!("{call:?}: {e}"))
}

/// A rung that resamples a 1 in image above 180 px.
fn rung() -> Call {
    Call::Plan(Settings::rung(150, 62))
}

fn skips(r: &ImageReport) -> Vec<(SkipReason, u32)> {
    r.skipped
        .iter()
        .map(|&SkipCount { reason, count }| (reason, count))
        .collect()
}

fn is_image(s: &Stream) -> bool {
    s.dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) == Some(b"Image")
}

/// Length and FNV-1a hash of a stream's bytes (compact in assertion messages).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Digest(usize, u64);

fn digest(b: &[u8]) -> Digest {
    let h = b.iter().fold(0xcbf2_9ce4_8422_2325_u64, |h, &x| {
        (h ^ u64::from(x)).wrapping_mul(0x0100_0000_01b3)
    });
    Digest(b.len(), h)
}

/// Every image XObject's raw stream bytes (as a digest), by id.
fn images(pdf: &[u8]) -> BTreeMap<ObjectId, Digest> {
    Document::load_mem(pdf)
        .unwrap()
        .objects
        .into_iter()
        .filter_map(|(id, o)| match o {
            Object::Stream(s) if is_image(&s) => Some((id, digest(&s.content))),
            _ => None,
        })
        .collect()
}

fn with(mut s: ImageSpec, k: &'static str, v: Object) -> ImageSpec {
    s.extra.push((k, v));
    s
}

fn name(n: &str) -> Object {
    Object::Name(n.as_bytes().to_vec())
}

/// Strict zlib decode, independent of the crate: the stream must reach its end
/// (Adler-32 checked) within the input; anything else is `None`.
fn zlib_strict(data: &[u8]) -> Option<Vec<u8>> {
    use flate2::{Decompress, FlushDecompress, Status};
    let mut d = Decompress::new(true);
    let mut out = Vec::new();
    loop {
        out.reserve(64 << 10);
        let (read, written) = (d.total_in(), d.total_out());
        let rest = &data[read as usize..];
        if d.decompress_vec(rest, &mut out, FlushDecompress::None)
            .ok()?
            == Status::StreamEnd
        {
            return Some(out);
        }
        if (d.total_in(), d.total_out()) == (read, written) {
            return None; // no progress with room to spare: the input ended early
        }
    }
}

// ---------------------------------------------------------------------------
// Hostile images.

#[test]
fn corrupt_jpeg_bytes() {
    let _g = serial();
    let mut s = noisy_jpeg(600, 90);
    let n = s.data.len();
    s.data[n / 4..n * 3 / 4].fill(0);
    let pdf = image_pdf(s);
    let out = ok(&pdf, rung());
    assert_eq!(skips(&out.report.images), [(SkipReason::Damaged, 1)]);
    assert_eq!(out.report.images.recompressed, 0);
    assert_eq!(
        images(&out.bytes),
        images(&pdf),
        "the damaged image keeps its bytes"
    );
}

#[test]
fn jpeg_header_lies() {
    let _g = serial();
    let pdf = image_pdf(with(rgb_jpeg(40, 30), "Width", 4000.into()));
    let out = ok(&pdf, rung());
    assert_eq!(skips(&out.report.images), [(SkipReason::Damaged, 1)]);
    assert_eq!(images(&out.bytes), images(&pdf));
}

#[test]
fn truncated_flate_image_is_damaged_and_kept() {
    let _g = serial();
    let mut s = flate_image(3, 300, 300);
    let n = s.data.len();
    s.data.truncate(n - n / 3);
    let pdf = image_pdf(s);
    let out = ok(&pdf, rung());
    assert_eq!(skips(&out.report.images), [(SkipReason::Damaged, 1)]);
    assert_eq!(images(&out.bytes), images(&pdf));
    // Only the Adler-32 checksum missing: still damaged (strict to the end).
    let mut s = flate_image(1, 300, 300);
    s.data.truncate(s.data.len() - 4);
    let pdf = image_pdf(s);
    let out = ok(&pdf, rung());
    assert_eq!(skips(&out.report.images), [(SkipReason::Damaged, 1)]);
    assert_eq!(images(&out.bytes), images(&pdf));
}

/// 1 KB of incompressible data.
fn kilobyte() -> Vec<u8> {
    let mut x = 0x1234_5678_u32;
    (0..1024)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            x as u8
        })
        .collect()
}

fn huge_dimensions_pdf() -> Vec<u8> {
    let mut s = flate_image(1, 4, 4);
    s.width = 200_000;
    s.height = 200_000;
    s.data = kilobyte();
    image_pdf(s)
}

/// Peak resident-set growth allowed for a 200000 x 200000 image with 1 KB of data.
const HUGE_RSS_BUDGET: u64 = 64 * MB;

#[test]
fn huge_dimensions_small_data() {
    let _g = serial();
    let pdf = huge_dimensions_pdf();
    let r = run(&pdf, rung(), Limits::default());
    let out = r.result.unwrap();
    assert_eq!(skips(&out.report.images), [(SkipReason::TooLarge, 1)]);
    assert_eq!(images(&out.bytes), images(&pdf));
    assert!((r.peak as u64) < HUGE_RSS_BUDGET, "heap peak {}", r.peak);
    rss::check_in_child("huge_dimensions_rss_probe");
}

/// Child half of `huge_dimensions_small_data` (peak RSS needs a fresh process: the
/// high-water mark never goes down). Does nothing unless the parent started it.
#[test]
#[ignore = "run by huge_dimensions_small_data in a child process"]
fn huge_dimensions_rss_probe() {
    rss::probe(|| {
        let pdf = huge_dimensions_pdf();
        let cancel = AtomicBool::new(false);
        let before = rss::max_rss();
        let out = plan(
            &pdf,
            None,
            &Settings::rung(150, 62),
            &Limits::default(),
            &cancel,
            &|_| {},
        )
        .unwrap();
        assert_eq!(skips(&out.report.images), [(SkipReason::TooLarge, 1)]);
        rss::max_rss().saturating_sub(before)
    });
}

#[test]
fn flate_bomb_image() {
    let _g = serial();
    let pdf = image_pdf(flate_bomb(10_000, 10_000, 100_000_000));
    assert!(pdf.len() < 1 << 20, "the bomb is small: {}", pdf.len());
    let limits = Limits {
        max_stream_bytes: 16 << 20,
        ..Limits::default()
    };
    for call in [rung(), Call::Search(Target::Percent(50))] {
        let r = run(&pdf, call, limits);
        let out = r.result.unwrap();
        let s = skips(&out.report.images);
        assert!(
            s == [(SkipReason::TooLarge, 1)] || s == [(SkipReason::Damaged, 1)],
            "{s:?}"
        );
        assert!(r.elapsed < Duration::from_secs(2), "{:?}", r.elapsed);
        assert!(r.peak < 2 * limits.max_stream_bytes, "heap peak {}", r.peak);
        assert_eq!(images(&out.bytes), images(&pdf));
    }
}

#[test]
fn zero_and_negative_size() {
    let _g = serial();
    let pdf = images_pdf(vec![
        with(flate_image(1, 4, 4), "Width", 0.into()),
        with(flate_image(1, 4, 4), "Height", (-5).into()),
        with(flate_image(1, 4, 4), "Width", 1.5f32.into()),
    ]);
    let out = ok(&pdf, rung());
    assert_eq!(skips(&out.report.images), [(SkipReason::Damaged, 3)]);
    assert_eq!(out.report.images.total, 3);
    assert_eq!(images(&out.bytes), images(&pdf));
}

fn icc(n: i64) -> Object {
    Object::Array(vec![
        name("ICCBased"),
        Object::Stream(Stream::new(dictionary! {"N" => n}, vec![0u8; 128])),
    ])
}

#[test]
fn cmyk_jpeg_and_icc4() {
    let _g = serial();
    let mut icc4 = flate_image(1, 300, 300);
    icc4.color_space = icc(4);
    icc4.data = zlib_bytes(&vec![9u8; 300 * 300 * 4]);
    let pdf = images_pdf(vec![cmyk_jpeg(600, 600), icc4]);
    for call in [rung(), Call::Search(Target::Percent(90))] {
        let out = ok(&pdf, call);
        assert_eq!(skips(&out.report.images), [(SkipReason::Cmyk, 2)]);
        assert_eq!(images(&out.bytes), images(&pdf), "bytes identical");
    }
}

#[test]
fn indexed_image() {
    let _g = serial();
    let palette: Vec<u8> = (0..48u8).map(|i| i * 5).collect();
    let mut s = flate_image(1, 64, 64);
    s.color_space = Object::Array(vec![
        name("Indexed"),
        name("DeviceRGB"),
        15.into(),
        Object::string_literal(palette),
    ]);
    s.bpc = 4;
    s.data = zlib_bytes(&[0x1F; 32 * 64]);
    let pdf = image_pdf(s);
    let out = ok(&pdf, rung());
    assert!(out.report.images.skipped.is_empty());
    assert_eq!(
        images(&out.bytes),
        images(&pdf),
        "tiny palette image is already compact"
    );
}

#[test]
fn stencil_and_colour_key_masks() {
    let _g = serial();
    let mut stencil = flate_image(1, 64, 64);
    stencil.color_space = Object::Null;
    stencil.bpc = 1;
    stencil.data = zlib_bytes(&[0xAA; 8 * 64]);
    let stencil = with(stencil, "ImageMask", true.into());
    let zeros: Vec<Object> = (0..6).map(|_| 0.into()).collect();
    let keyed = with(flate_image(3, 400, 400), "Mask", Object::Array(zeros));
    let pdf = images_pdf(vec![stencil, keyed]);
    let out = ok(&pdf, rung());
    assert_eq!(skips(&out.report.images), [(SkipReason::Masked, 2)]);
    assert_eq!(out.report.images.total, 2);
}

#[test]
fn smask_corrupt() {
    let _g = serial();
    let mut mask = gray_flate_stream(600);
    let n = mask.content.len();
    mask.content[n / 4..n / 2].fill(0);
    assert!(
        zlib_strict(&mask.content).is_none(),
        "the mask must be corrupt"
    );
    let pdf = image_pdf(with(noisy_jpeg(600, 95), "SMask", Object::Stream(mask)));
    let before = images(&pdf);
    let out = ok(&pdf, rung());
    let r = &out.report.images;
    assert_eq!((r.total, r.recompressed, r.kept), (1, 1, 0));
    assert!(r.skipped.is_empty(), "{:?}", r.skipped);
    let after = images(&out.bytes);
    let (&parent, &mask_id) = {
        let mut ids = before.keys();
        (ids.next().unwrap(), ids.next().unwrap())
    };
    assert_ne!(
        after[&parent], before[&parent],
        "the parent is recompressed"
    );
    assert!(after[&parent].0 < before[&parent].0);
    assert_eq!(
        after[&mask_id], before[&mask_id],
        "the mask keeps its bytes"
    );
    let d = Document::load_mem(&out.bytes).unwrap();
    let p = d.get_object(parent).unwrap().as_stream().unwrap();
    assert_eq!(
        p.dict.get(b"SMask").unwrap().as_reference().unwrap(),
        mask_id
    );
}

/// Page 1's content, each stream decoded strictly (plain or Flate) and concatenated.
fn page_content(pdf: &[u8]) -> Vec<u8> {
    raw_content_streams(pdf)
        .into_iter()
        .flat_map(|(raw, filter)| match filter.as_deref() {
            None => raw,
            Some(b"FlateDecode") => zlib_strict(&raw).expect("strict Flate"),
            Some(other) => panic!("unexpected filter {other:?}"),
        })
        .collect()
}

fn raw_content_streams(pdf: &[u8]) -> Vec<(Vec<u8>, Option<Vec<u8>>)> {
    let d = Document::load_mem(pdf).unwrap();
    let id = d.get_pages()[&1];
    d.get_page_contents(id)
        .into_iter()
        .map(|c| {
            let s = d.get_object(c).unwrap().as_stream().unwrap();
            let filter = s
                .dict
                .get(b"Filter")
                .ok()
                .and_then(|f| f.as_name().ok())
                .map(<[u8]>::to_vec);
            (s.content.clone(), filter)
        })
        .collect()
}

#[test]
fn inline_images_many() {
    let _g = serial();
    let pdf = inline_images_pdf(500);
    let out = ok(&pdf, rung());
    assert_eq!(skips(&out.report.images), [(SkipReason::Inline, 500)]);
    assert_eq!(out.report.images.total, 0);
    // The content is never rewritten (only losslessly re-packed).
    assert_eq!(page_content(&out.bytes), page_content(&pdf));
    let unpacked = Settings {
        recompress_streams: false,
        ..Settings::rung(150, 62)
    };
    let out = ok(&pdf, Call::Plan(unpacked));
    assert_eq!(skips(&out.report.images), [(SkipReason::Inline, 500)]);
    assert_eq!(raw_content_streams(&out.bytes), raw_content_streams(&pdf));
}

#[test]
fn shared_image_across_100_pages() {
    let _g = serial();
    let pdf = shared_image_pages_pdf(100, noisy_jpeg(900, 95));
    let out = ok(&pdf, rung());
    let r = &out.report.images;
    assert_eq!((r.total, r.recompressed), (1, 1));
    let after = images(&out.bytes);
    assert_eq!(after.len(), 1);
    let id = *after.keys().next().unwrap();
    let d = Document::load_mem(&out.bytes).unwrap();
    assert_eq!(d.get_pages().len(), 100);
    for page in d.get_pages().values() {
        let (res, _) = d.get_page_resources(*page).unwrap();
        let xo = res.unwrap().get(b"XObject").unwrap().as_dict().unwrap();
        assert_eq!(xo.get(b"Im0").unwrap().as_reference().unwrap(), id);
    }
    // Decoded once per pass: every rung of an unreachable search decodes it once.
    let (o, passes) = search_trace(&pdf, None, Target::MaxBytes(1), &Limits::default());
    assert!(!o.unwrap().target_met);
    assert_eq!(passes.len(), 6);
    assert!(passes[1..].iter().all(|p| p.decodes == 1), "{passes:?}");
}

#[test]
fn cyclic_and_deep_forms() {
    let _g = serial();
    let pdf = cyclic_and_deep_forms_pdf(noisy_jpeg(600, 95), noisy_jpeg(600, 95), 40);
    let r = run_timed(&pdf, rung(), Limits::default(), TIMEOUT, "forms");
    assert!(r.elapsed < Duration::from_secs(10), "{:?}", r.elapsed);
    let out = r.result.unwrap();
    let rep = &out.report.images;
    assert_eq!(rep.total, 2);
    assert_eq!(
        rep.recompressed, 1,
        "the image in the cyclic form is placed"
    );
    assert_eq!(skips(rep), [(SkipReason::Unplaced, 1)]);
    let s = ok(&pdf, Call::Search(Target::Percent(50)));
    assert_eq!(skips(&s.report.images), [(SkipReason::Unplaced, 1)]);
}

#[test]
fn missing_and_wrong_type_entries() {
    let _g = serial();
    let pdf = wrong_type_entries_pdf();
    assert_eq!(page_count(&pdf), Some(3));
    for call in [
        Call::Plan(Settings::lossless()),
        rung(),
        Call::Search(Target::Percent(50)),
    ] {
        let out = ok(&pdf, call);
        assert_eq!(out.report.images.recompressed, 0);
    }
}

#[test]
fn encrypted_unknown_handler() {
    let _g = serial();
    let pdf = bogus_encrypt_pdf();
    for call in [rung(), Call::Search(Target::Percent(50))] {
        let r = run(&pdf, call, Limits::default());
        assert!(
            matches!(
                r.result,
                Err(CompressError::Protected | CompressError::InvalidPdf(_))
            ),
            "{:?}",
            r.result.map(|d| d.report)
        );
    }
}

#[test]
fn empty_and_tiny_inputs() {
    let _g = serial();
    for input in [&b""[..], b"%PDF-1.7", b"%PDF-1.7\n%%EOF\n"] {
        for call in [rung(), Call::Search(Target::Percent(50))] {
            let r = run(input, call, Limits::default());
            assert!(r.result.is_err(), "{input:?}: {call:?}");
        }
    }
    let pdf = empty_page_pdf();
    for call in [rung(), Call::Search(Target::Percent(50))] {
        let out = ok(&pdf, call);
        assert_eq!(out.report.images, ImageReport::default());
    }
}

// ---------------------------------------------------------------------------
// Memory caps.

#[test]
fn memory_caps_respected() {
    let _g = serial();
    let pdf = fixtures::photo_pdf(8, 2000);
    let small = Limits {
        cache_bytes: 1 << 20,
        inflight_bytes: 1,
        threads: 4,
        ..Limits::default()
    };
    let default = Limits {
        threads: 4,
        ..Limits::default()
    };
    for call in [
        Call::Plan(Settings::rung(150, 62)),
        Call::Search(Target::Percent(80)),
    ] {
        // The small budget runs one image at a time across several search passes.
        // It needs a longer bound in debug builds than the individual malformed inputs.
        let timeout = Duration::from_secs(120);
        let a = run_timed(&pdf, call, small, timeout, "small memory budget");
        let b = run_timed(&pdf, call, default, timeout, "default memory budget");
        let (a_doc, b_doc) = (a.result.unwrap(), b.result.unwrap());
        assert_eq!(a_doc.report.images.recompressed, 8);
        assert!(
            a_doc.bytes == b_doc.bytes,
            "{call:?}: the limits changed the output"
        );
        assert_eq!(a_doc.report, b_doc.report);
        // One image in flight at a time: well under four in parallel.
        assert!(a.peak < b.peak, "{call:?}: {} vs {}", a.peak, b.peak);
        eprintln!(
            "{call:?}: peak {} MiB (small) vs {} MiB (default)",
            a.peak >> 20,
            b.peak >> 20
        );
    }
}

// ---------------------------------------------------------------------------
// Seeded mutations (R22).

struct XorShift(u64);

impl XorShift {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

const SEED: u64 = 0x5EED_C0DE;

/// Where a mutation may land: anywhere, or (half of the flips) only in the bytes
/// outside the image data, which is 99 % of `mixed_pdf`; uniform positions alone
/// would almost never touch the PDF syntax, the page tree or the content stream.
struct Targets {
    len: usize,
    /// `[start, end)` of the image stream's data.
    image: (usize, usize),
}

impl Targets {
    fn of(base: &[u8]) -> Targets {
        let d = Document::load_mem(base).unwrap();
        let data = d
            .objects
            .values()
            .find_map(|o| match o {
                Object::Stream(s) if is_image(s) => Some(s.content.clone()),
                _ => None,
            })
            .unwrap();
        let start = base.windows(64).position(|w| w == &data[..64]).unwrap();
        Targets {
            len: base.len(),
            image: (start, start + data.len()),
        }
    }

    fn pick(&self, rng: &mut XorShift) -> usize {
        if rng.below(2) == 0 {
            return rng.below(self.len);
        }
        let (a, b) = self.image;
        let i = rng.below(self.len - (b - a));
        if i < a {
            i
        } else {
            i + (b - a)
        }
    }
}

/// One in eight mutants is truncated at a random length; the others get 1 to 8 bytes
/// XORed with a non-zero value (so each chosen byte really changes).
fn mutate(base: &[u8], targets: &Targets, rng: &mut XorShift) -> Vec<u8> {
    let mut m = base.to_vec();
    if rng.below(8) == 0 {
        m.truncate(rng.below(base.len()));
    } else {
        for _ in 0..1 + rng.below(8) {
            let at = targets.pick(rng);
            m[at] ^= 1 + rng.below(255) as u8;
        }
    }
    m
}

/// Tight caps for mutants, so "within the limits" is a strong statement.
fn mutant_limits() -> Limits {
    Limits {
        max_stream_bytes: 8 << 20,
        max_image_pixels: 1_000_000,
        cache_bytes: 4 << 20,
        inflight_bytes: 16 << 20,
        threads: 2,
        ..Limits::default()
    }
}

/// Heap allowed for one mutant of `mixed_pdf` under `mutant_limits`.
const MUTANT_HEAP: usize = 64 << 20;

fn seeded_mutations_run(count: usize) {
    let base = fixtures::mixed_pdf();
    let targets = Targets::of(&base);
    let limits = mutant_limits();
    let mut rng = XorShift(SEED);
    let start = Instant::now();
    let (mut oks, mut errs) = (0, 0);
    for i in 0..count {
        let m = mutate(&base, &targets, &mut rng);
        let mut calls = vec![
            Call::Plan(Settings::lossless()),
            Call::Plan(Settings::rung(72, 40)),
        ];
        if i % 8 == 0 {
            calls.push(Call::Search(Target::Percent(60)));
        }
        for call in calls {
            let label = format!("mutant {i} (seed {SEED:#x})");
            let r = run_timed(&m, call, limits, Duration::from_secs(10), &label);
            assert!(
                r.peak < MUTANT_HEAP,
                "{label}: {call:?} heap peak {}",
                r.peak
            );
            match r.result {
                Ok(_) => oks += 1,
                Err(_) => errs += 1,
            }
        }
    }
    eprintln!(
        "{count} mutants: {oks} Ok, {errs} Err, {:?}",
        start.elapsed()
    );
    assert!(oks > 0 && errs > 0, "the mutants exercise both outcomes");
}

#[test]
fn seeded_mutations() {
    let _g = serial();
    seeded_mutations_run(200);
}

#[test]
#[cfg_attr(debug_assertions, ignore = "2,000 mutants: run in release")]
fn seeded_mutations_2000() {
    let _g = serial();
    let start = Instant::now();
    seeded_mutations_run(2_000);
    assert!(
        start.elapsed() < Duration::from_secs(60),
        "{:?}",
        start.elapsed()
    );
}

/// `mixed_pdf` with its page content stream re-packed as Flate (`flate`) or plain.
fn content_base(flate: bool) -> (Document, ObjectId) {
    let mut d = Document::load_mem(&fixtures::mixed_pdf()).unwrap();
    let page = d.get_pages()[&1];
    let id = d.get_page_contents(page)[0];
    if flate {
        let s = d.get_object_mut(id).unwrap().as_stream_mut().unwrap();
        let packed = zlib_bytes(&s.content);
        s.dict.set("Filter", name("FlateDecode"));
        s.set_content(packed);
    }
    (d, id)
}

/// Lossless-pass level: only the page content stream's bytes are mutated (flips or a
/// truncation; the document structure stays valid). The pass must succeed, leave the
/// image alone, and either keep the content stream byte-identical or replace it with
/// one that decodes to exactly what the mutated stream strictly decodes to.
fn content_mutations_run(count: usize) {
    let mut rng = XorShift(SEED ^ 0xC0E7_E417);
    let mut rewritten = 0;
    for flate in [false, true] {
        let (base, id) = content_base(flate);
        let original = base
            .get_object(id)
            .unwrap()
            .as_stream()
            .unwrap()
            .content
            .clone();
        for i in 0..count {
            let whole = Targets {
                len: original.len(),
                image: (0, 0),
            };
            let mutated = mutate(&original, &whole, &mut rng);
            let mut d = base.clone();
            d.get_object_mut(id)
                .unwrap()
                .as_stream_mut()
                .unwrap()
                .set_content(mutated.clone());
            let mut pdf = Vec::new();
            d.save_to(&mut pdf).unwrap();
            let label = format!("content mutant {i} (flate {flate})");
            for call in [
                Call::Plan(Settings::lossless()),
                Call::Plan(Settings::rung(72, 40)),
            ] {
                let r = run_timed(&pdf, call, Limits::default(), TIMEOUT, &label);
                let out = r.result.unwrap_or_else(|e| panic!("{label}: {e}"));
                assert_eq!(page_count(&out.bytes), Some(1));
                let streams = raw_content_streams(&out.bytes);
                assert_eq!(streams.len(), 1, "{label}");
                let (raw, filter) = &streams[0];
                let plain = if flate {
                    zlib_strict(&mutated)
                } else {
                    Some(mutated.clone())
                };
                let kept =
                    *raw == mutated && filter.as_deref() == flate.then_some(&b"FlateDecode"[..]);
                if !kept {
                    rewritten += 1;
                    assert_eq!(filter.as_deref(), Some(&b"FlateDecode"[..]), "{label}");
                    let want = plain.as_ref().unwrap_or_else(|| {
                        panic!("{label}: an undecodable content stream was rewritten")
                    });
                    assert_eq!(zlib_strict(raw).as_ref(), Some(want), "{label}");
                }
                if matches!(call, Call::Plan(s) if s.image_dpi.is_none()) {
                    assert_eq!(images(&out.bytes), images(&pdf), "{label}: lossless");
                }
            }
        }
    }
    assert!(rewritten > 0, "some mutated streams are re-packed");
}

#[test]
fn content_stream_mutations() {
    let _g = serial();
    content_mutations_run(if cfg!(debug_assertions) { 100 } else { 1_000 });
}

// ---------------------------------------------------------------------------
// Peak RSS of a fresh process (macOS `getrusage`, bytes).

#[cfg(target_os = "macos")]
mod rss {
    use std::process::Command;

    const ENV: &str = "COMPRESS_RSS_PROBE";

    #[repr(C)]
    struct Timeval {
        sec: i64,
        usec: i32,
    }

    #[repr(C)]
    struct Rusage {
        utime: Timeval,
        stime: Timeval,
        maxrss: i64,
        rest: [i64; 13],
    }

    extern "C" {
        fn getrusage(who: i32, usage: *mut Rusage) -> i32;
    }

    /// Peak resident set size of this process so far (bytes on macOS).
    pub fn max_rss() -> u64 {
        let mut u = std::mem::MaybeUninit::<Rusage>::zeroed();
        // SAFETY: `u` is a writable, correctly laid out `struct rusage`; 0 = RUSAGE_SELF.
        let rc = unsafe { getrusage(0, u.as_mut_ptr()) };
        assert_eq!(rc, 0, "getrusage failed");
        // SAFETY: getrusage succeeded and filled the struct.
        let u = unsafe { u.assume_init() };
        u.maxrss as u64
    }

    /// Runs `test` (the ignored probe test) in a fresh process of this test binary
    /// and checks the RSS growth it reports.
    pub fn check_in_child(test: &str) {
        let out = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                test,
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(ENV, "1")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned()
            + &String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "probe failed:\n{text}");
        let delta: u64 = text
            .split("rss-delta=")
            .nth(1)
            .and_then(|rest| rest.split_whitespace().next())
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("probe printed no delta:\n{text}"));
        assert!(
            delta < super::HUGE_RSS_BUDGET,
            "peak RSS grew by {delta} bytes"
        );
        eprintln!("peak RSS growth: {} KiB", delta >> 10);
    }

    pub fn probe(f: impl FnOnce() -> u64) {
        if std::env::var_os(ENV).is_none() {
            return;
        }
        println!("rss-delta={}", f());
    }
}

#[cfg(not(target_os = "macos"))]
mod rss {
    pub fn max_rss() -> u64 {
        0
    }
    pub fn check_in_child(_test: &str) {}
    pub fn probe(f: impl FnOnce() -> u64) {
        let _ = f;
    }
}
