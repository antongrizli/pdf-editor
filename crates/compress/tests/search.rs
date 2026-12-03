use compress::fixtures::{self, photo_pdf, text_pdf};
use compress::{
    plan, search, search_trace, CompressError, Limits, Progress, SearchOutcome, Settings, Target,
    TracedPass, LADDER, MB,
};
use lopdf::Document;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

/// Most passes a search may run: lossless, every rung, 4 refine probes (R2).
const MAX_PASSES: usize = 1 + LADDER.len() + 4;

/// Two 1600 px photos drawn full page: resampled at 150 dpi and below.
fn photo() -> &'static [u8] {
    static P: OnceLock<Vec<u8>> = OnceLock::new();
    P.get_or_init(|| photo_pdf(2, 1600))
}

fn run(input: &[u8], target: Target) -> Result<SearchOutcome, CompressError> {
    search(
        input,
        None,
        target,
        &Limits::default(),
        &AtomicBool::new(false),
        &|_| {},
    )
}

fn trace(input: &[u8], target: Target) -> (SearchOutcome, Vec<TracedPass>) {
    let (out, passes) = search_trace(input, None, target, &Limits::default());
    (out.unwrap(), passes)
}

/// Photo output sizes by (dpi, quality).
type SizeMemo = HashMap<(Option<u32>, u8), u64>;

/// Output size of one `plan` pass; the photo's sizes are computed once per settings.
fn size_of(input: &[u8], s: &Settings) -> u64 {
    static PHOTO_SIZES: OnceLock<Mutex<SizeMemo>> = OnceLock::new();
    if std::ptr::eq(input, photo()) {
        let key = (s.image_dpi, s.jpeg_quality);
        let sizes = PHOTO_SIZES.get_or_init(Mutex::default);
        if let Some(&n) = sizes.lock().unwrap().get(&key) {
            return n;
        }
        let n = plan_size(input, s);
        sizes.lock().unwrap().insert(key, n);
        return n;
    }
    plan_size(input, s)
}

fn plan_size(input: &[u8], s: &Settings) -> u64 {
    plan(
        input,
        None,
        s,
        &Limits::default(),
        &AtomicBool::new(false),
        &|_| {},
    )
    .unwrap()
    .report
    .bytes_after
}

/// The reported size is the output's length, `target_met` matches it, and the output
/// loads with the input's page count (met or missed).
fn consistent(input: &[u8], o: &SearchOutcome) {
    assert_eq!(o.doc.bytes.len() as u64, o.doc.report.bytes_after);
    let pages = |b: &[u8]| Document::load_mem(b).unwrap().get_pages().len();
    assert_eq!(pages(&o.doc.bytes), pages(input));
    assert_eq!(o.target_met, o.doc.report.bytes_after <= o.target);
}

#[test]
fn met_result_is_within_target() {
    let len = photo().len() as u64;
    for t in [Target::Percent(50), Target::MaxBytes(len / 3)] {
        let o = run(photo(), t).unwrap();
        consistent(photo(), &o);
        assert!(o.target_met, "{t:?}");
        assert!(o.doc.report.bytes_after <= o.target);
        assert_eq!(o.target, t.bytes(len));
    }
}

#[test]
fn percent_target_uses_the_input_length() {
    let len = photo().len() as u64;
    let o = run(photo(), Target::Percent(50)).unwrap();
    assert_eq!(o.target, len * 50 / 100);
    assert_eq!(o.doc.report.bytes_before, len);
}

#[test]
fn max_bytes_target_is_taken_as_is() {
    let o = run(&text_pdf(2), Target::MaxBytes(5 * MB)).unwrap();
    assert_eq!(o.target, 5_242_880);
    assert!(o.target_met);
}

#[test]
fn lossless_wins_when_enough() {
    let pdf = text_pdf(3);
    let (o, passes) = trace(&pdf, Target::Percent(5));
    consistent(&pdf, &o);
    assert!(o.target_met);
    assert_eq!(o.doc.report.settings, Settings::lossless());
    assert_eq!(o.doc.report.settings.image_dpi, None);
    // Quick path: the lossless pass only.
    assert_eq!(passes.len(), 1);
    assert_eq!(
        o.doc.report.bytes_after,
        size_of(&pdf, &Settings::lossless())
    );
}

#[test]
fn lossless_wins_on_a_photo_with_a_loose_target() {
    let lossless = size_of(photo(), &Settings::lossless());
    let (o, passes) = trace(photo(), Target::MaxBytes(lossless));
    assert!(o.target_met);
    assert_eq!(o.doc.report.bytes_after, lossless);
    assert_eq!(o.doc.report.settings.image_dpi, None);
    assert_eq!(passes.len(), 1);
}

/// (rung 1-based #2 = (220,75), #3 = (150,62)): a target between their sizes makes
/// (150, 62) the first rung that meets; the refine must then raise the quality.
fn refine_target() -> u64 {
    static T: OnceLock<u64> = OnceLock::new();
    *T.get_or_init(|| {
        let r1 = size_of(photo(), &Settings::rung(LADDER[1].0, LADDER[1].1));
        let r2 = size_of(photo(), &Settings::rung(LADDER[2].0, LADDER[2].1));
        let t = size_of(photo(), &Settings::rung(150, 70));
        assert!(r2 < t && t < r1, "fixture sizes: r1={r1} r2={r2} t={t}");
        t
    })
}

#[test]
fn refine_does_not_over_compress() {
    let t = refine_target();
    let o = run(photo(), Target::MaxBytes(t)).unwrap();
    consistent(photo(), &o);
    assert!(o.target_met);
    assert_eq!(o.doc.report.settings.image_dpi, Some(150));
    assert!(
        o.doc.report.settings.jpeg_quality > 62,
        "{:?}",
        o.doc.report.settings
    );
    assert!(o.doc.report.settings.jpeg_quality < 75);
}

#[test]
fn refine_picks_the_highest_probed_quality_that_meets_and_reuses_decodes() {
    let t = refine_target();
    let (o, passes) = trace(photo(), Target::MaxBytes(t));
    assert!(passes.len() <= MAX_PASSES);
    // lossless, rungs 0..=2, then the probes at 150 dpi.
    let probes = &passes[4..];
    assert!(!probes.is_empty() && probes.len() <= 4, "{passes:?}");
    let rung = &passes[3];
    assert_eq!(rung.settings, Settings::rung(150, 62));
    assert!(rung.decodes > 0);
    for p in probes {
        assert_eq!(p.settings.image_dpi, Some(150));
        assert!(p.settings.jpeg_quality > 62 && p.settings.jpeg_quality < 75);
        assert_eq!(p.decodes, 0, "a probe decoded again: {p:?}");
    }
    let best = passes[3..]
        .iter()
        .filter(|p| p.bytes <= t)
        .map(|p| p.settings.jpeg_quality)
        .max()
        .unwrap();
    assert_eq!(o.doc.report.settings.jpeg_quality, best);
    // The traced sizes are the real sizes of those settings.
    for p in &passes[3..] {
        assert_eq!(p.bytes, size_of(photo(), &p.settings));
    }
}

#[test]
fn first_rung_meeting_has_no_refine() {
    let r0 = size_of(photo(), &Settings::rung(LADDER[0].0, LADDER[0].1));
    let (o, passes) = trace(photo(), Target::MaxBytes(r0));
    assert!(o.target_met);
    assert_eq!(o.doc.report.settings, Settings::rung(300, 85));
    assert_eq!(passes.len(), 2);
}

#[test]
fn unreachable_target_is_reported_not_errored() {
    let pdf = text_pdf(3);
    let o = run(&pdf, Target::MaxBytes(1)).unwrap();
    consistent(&pdf, &o);
    assert!(!o.target_met);
    let mut sizes = vec![size_of(&pdf, &Settings::lossless())];
    sizes.extend(
        LADDER
            .iter()
            .map(|&(d, q)| size_of(&pdf, &Settings::rung(d, q))),
    );
    assert_eq!(o.doc.report.bytes_after, *sizes.iter().min().unwrap());
}

#[test]
fn lossless_fallback_names_the_skip_reasons() {
    // Found by the robustness suite: when no image can be recompressed, the search
    // returns the lossless candidate, whose own pass never looks at images; the report
    // must still say why (Review Focus 1: CMYK brochures).
    let pdf = fixtures::skip_reasons_pdf();
    let (o, passes) = trace(&pdf, Target::MaxBytes(1));
    consistent(&pdf, &o);
    assert!(!o.target_met);
    assert_eq!(passes.len(), 2, "{passes:?}");
    assert_eq!(o.doc.report.settings, Settings::lossless());
    let rung = plan(
        &pdf,
        None,
        &Settings::rung(LADDER[0].0, LADDER[0].1),
        &Limits::default(),
        &AtomicBool::new(false),
        &|_| {},
    )
    .unwrap();
    let images = &o.doc.report.images;
    assert_eq!(images.skipped, rung.report.images.skipped);
    assert_eq!(images.unsupported(), 4);
    assert_eq!((images.total, images.recompressed, images.kept), (3, 0, 0));
}

#[test]
fn zero_images_stop_after_one_rung() {
    let (o, passes) = trace(&text_pdf(3), Target::MaxBytes(1));
    assert!(!o.target_met);
    assert_eq!(passes.len(), 2, "{passes:?}");
    assert_eq!(o.doc.report.settings, Settings::lossless());
}

#[test]
fn unreachable_photo_target_returns_the_smallest_candidate() {
    let (o, passes) = trace(photo(), Target::MaxBytes(1));
    consistent(photo(), &o);
    assert!(!o.target_met);
    assert_eq!(passes.len(), 1 + LADDER.len());
    let min = passes.iter().map(|p| p.bytes).min().unwrap();
    assert_eq!(o.doc.report.bytes_after, min);
    assert!(o.doc.report.bytes_after <= passes[0].bytes);
    assert_eq!(o.doc.report.settings, Settings::rung(96, 40));
}

#[test]
fn never_larger_than_lossless() {
    let lossless = size_of(photo(), &Settings::lossless());
    for t in [
        Target::Percent(95),
        Target::Percent(90),
        Target::Percent(50),
        Target::MaxBytes(1),
    ] {
        let (o, passes) = trace(photo(), t);
        consistent(photo(), &o);
        assert!(o.doc.report.bytes_after <= lossless, "{t:?}");
        assert!(passes.len() <= MAX_PASSES, "{t:?}: {}", passes.len());
        if !o.target_met {
            let min = passes.iter().map(|p| p.bytes).min().unwrap();
            assert_eq!(o.doc.report.bytes_after, min, "{t:?}");
        }
    }
}

#[test]
fn percent_95_is_handled() {
    let len = photo().len() as u64;
    let o = run(photo(), Target::Percent(95)).unwrap();
    consistent(photo(), &o);
    assert_eq!(o.target, len * 5 / 100);
}

#[test]
fn progress_reports_lossless_then_rungs() {
    let t = refine_target();
    let events = Mutex::new(Vec::new());
    let (o, passes) = {
        let events = &events;
        let (o, passes) = compress::search_trace_with_progress(
            photo(),
            None,
            Target::MaxBytes(t),
            &Limits::default(),
            &AtomicBool::new(false),
            &move |p| events.lock().unwrap().push(p),
        );
        (o.unwrap(), passes)
    };
    assert!(o.target_met);
    let events = events.into_inner().unwrap();
    assert_eq!(events[0], Progress::Lossless);
    assert_eq!(
        events.iter().filter(|e| **e == Progress::Lossless).count(),
        1
    );
    // Rung indexes never go down, each rung starts with done == 0 and the counts
    // within a rung never go down.
    let mut last: Option<(u8, u32)> = None;
    let mut rungs_started = Vec::new();
    let mut refines = Vec::new();
    for e in &events[1..] {
        match *e {
            Progress::Rung {
                index,
                dpi,
                quality,
                images_done,
                ..
            } => {
                assert!(refines.is_empty(), "rung after refine");
                assert_eq!((dpi, quality), LADDER[index as usize]);
                match last {
                    Some((i, d)) if i == index => assert!(images_done >= d),
                    Some((i, _)) => {
                        assert!(index > i);
                        assert_eq!(images_done, 0);
                        rungs_started.push(index);
                    }
                    None => {
                        assert_eq!(images_done, 0);
                        rungs_started.push(index);
                    }
                }
                last = Some((index, images_done));
            }
            Progress::Refine { dpi, quality } => refines.push((dpi, quality)),
            Progress::Lossless => panic!("second Lossless"),
            Progress::Rasterize { .. } => panic!("ordinary compression cannot rasterize pages"),
        }
    }
    assert_eq!(rungs_started, vec![0, 1, 2]);
    // Each rung starts exactly once, with done == 0 and the real image count.
    for i in 0..3u8 {
        let starts: Vec<u32> = events
            .iter()
            .filter_map(|e| match *e {
                Progress::Rung {
                    index,
                    images_done: 0,
                    images_total,
                    ..
                } if index == i => Some(images_total),
                _ => None,
            })
            .collect();
        assert_eq!(starts, vec![2], "rung {i}");
    }
    // One Refine event per probe, before it.
    let probes: Vec<(u32, u8)> = passes[4..]
        .iter()
        .map(|p| (p.settings.image_dpi.unwrap(), p.settings.jpeg_quality))
        .collect();
    assert_eq!(refines, probes);
    // The last rung event carries the real image counts.
    assert!(events.iter().any(|e| matches!(
        e,
        Progress::Rung {
            images_done: 2,
            images_total: 2,
            ..
        }
    )));
}

#[test]
fn cancel_mid_search() {
    let cancel = AtomicBool::new(false);
    let r = search(
        photo(),
        None,
        Target::MaxBytes(1),
        &Limits::default(),
        &cancel,
        &|p| {
            if matches!(p, Progress::Rung { .. }) {
                cancel.store(true, Ordering::Relaxed);
            }
        },
    );
    assert_eq!(r.unwrap_err(), CompressError::Cancelled);
}

#[test]
fn cancel_during_refine() {
    let t = refine_target();
    let cancel = AtomicBool::new(false);
    let r = search(
        photo(),
        None,
        Target::MaxBytes(t),
        &Limits::default(),
        &cancel,
        &|p| {
            if matches!(p, Progress::Refine { .. }) {
                cancel.store(true, Ordering::Relaxed);
            }
        },
    );
    assert_eq!(r.unwrap_err(), CompressError::Cancelled);
}

#[test]
fn cancel_before_start() {
    let cancel = AtomicBool::new(true);
    let r = search(
        photo(),
        None,
        Target::Percent(50),
        &Limits::default(),
        &cancel,
        &|_| {},
    );
    assert_eq!(r.unwrap_err(), CompressError::Cancelled);
}

#[test]
fn cancel_from_the_lossless_event() {
    // The quick path's only event cancels the run before its pass.
    let cancel = AtomicBool::new(false);
    let r = search(
        &text_pdf(2),
        None,
        Target::Percent(5),
        &Limits::default(),
        &cancel,
        &|_| cancel.store(true, Ordering::Relaxed),
    );
    assert_eq!(r.unwrap_err(), CompressError::Cancelled);
}

#[test]
fn invalid_target_is_refused_before_work() {
    for t in [Target::Percent(0), Target::Percent(96), Target::MaxBytes(0)] {
        let called = AtomicBool::new(false);
        let r = search(
            b"not even a pdf",
            None,
            t,
            &Limits::default(),
            &AtomicBool::new(false),
            &|_| called.store(true, Ordering::Relaxed),
        );
        assert!(matches!(r, Err(CompressError::InvalidTarget(_))), "{t:?}");
        assert!(!called.load(Ordering::Relaxed));
    }
}

#[test]
fn result_is_deterministic() {
    let t = refine_target();
    for target in [
        Target::MaxBytes(t),
        Target::Percent(50),
        Target::MaxBytes(1),
    ] {
        let a = run(photo(), target).unwrap();
        let b = run(photo(), target).unwrap();
        assert_eq!(a, b, "{target:?}");
    }
}

#[test]
fn single_thread_gives_the_same_result() {
    let t = refine_target();
    let one = Limits {
        threads: 1,
        ..Limits::default()
    };
    let a = search(
        photo(),
        None,
        Target::MaxBytes(t),
        &one,
        &AtomicBool::new(false),
        &|_| {},
    )
    .unwrap();
    assert_eq!(a, run(photo(), Target::MaxBytes(t)).unwrap());
}

#[test]
fn encrypted_input_is_searched_and_decrypted() {
    let pdf = fixtures::encrypted_owner_only(photo_pdf(1, 1600));
    let o = run(&pdf, Target::Percent(50)).unwrap();
    consistent(&pdf, &o);
    assert!(o.target_met);
    let d = Document::load_mem(&o.doc.bytes).unwrap();
    assert!(!d.is_encrypted() && !d.was_encrypted());

    let pdf = fixtures::encrypted_user_password(text_pdf(1), "userpw");
    let go = |pw: Option<&str>| {
        search(
            &pdf,
            pw,
            Target::Percent(5),
            &Limits::default(),
            &AtomicBool::new(false),
            &|_| {},
        )
    };
    assert_eq!(go(Some("wrong")).unwrap_err(), CompressError::Protected);
    assert!(go(Some("userpw")).is_ok());
}

fn rung2() -> u64 {
    size_of(photo(), &Settings::rung(LADDER[2].0, LADDER[2].1))
}

#[test]
fn refine_is_skipped_when_the_rung_lands_within_2_percent() {
    // Rung (150, 62) meets about 1 % under the target: no probe runs.
    let t = rung2() * 101 / 100;
    assert!(t < size_of(photo(), &Settings::rung(LADDER[1].0, LADDER[1].1)));
    let (o, passes) = trace(photo(), Target::MaxBytes(t));
    consistent(photo(), &o);
    assert!(o.target_met);
    assert_eq!(o.doc.report.settings, Settings::rung(150, 62));
    assert_eq!(passes.len(), 4, "{passes:?}");
}

#[test]
fn refine_stops_after_missing_probes() {
    // Probes 68 and 65 both miss; (62, 65) is then within the tolerance of 3, so the
    // rung's own result is kept.
    let t = size_of(photo(), &Settings::rung(150, 68))
        .min(size_of(photo(), &Settings::rung(150, 65)))
        - 1;
    let r2 = rung2();
    assert!(r2 <= t && t - r2 > t / 50, "fixture sizes: r2={r2} t={t}");
    let (o, passes) = trace(photo(), Target::MaxBytes(t));
    consistent(photo(), &o);
    assert!(o.target_met);
    let probes: Vec<(u8, bool)> = passes[4..]
        .iter()
        .map(|p| (p.settings.jpeg_quality, p.bytes <= t))
        .collect();
    assert_eq!(probes, vec![(68, false), (65, false)]);
    assert_eq!(o.doc.report.settings, Settings::rung(150, 62));
}
