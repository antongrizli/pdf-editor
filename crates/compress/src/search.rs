//! One compression pass (`plan`), split into the work done once per run (`prepare`:
//! load, lossless steps, placements) and the work done per (dpi, quality) (`pass`),
//! and the target search (`search`) built on them.

use crate::images::{rewrite_images, ImageCache};
use crate::placement::{placements, Placements};
use crate::{
    load, lossless, CompressError, CompressedDoc, ImageReport, Limits, Progress, Report,
    SearchOutcome, Settings, Step, StepSaving, Target, LADDER,
};
use lopdf::Document;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Source of `Prepared::id`, unique per process.
static NEXT_PREPARED: AtomicU64 = AtomicU64::new(1);

fn check(cancel: &AtomicBool) -> Result<(), CompressError> {
    if cancel.load(Ordering::Relaxed) {
        Err(CompressError::Cancelled)
    } else {
        Ok(())
    }
}

/// The loaded document after the lossless steps, with its image placements.
pub(crate) struct Prepared {
    /// Unique per `prepare` call; binds an `ImageCache` to this document.
    pub id: u64,
    pub doc: Document,
    pub placements: Placements,
    pub lossless_steps: Vec<StepSaving>,
    pub bytes_before: u64,
}

/// Loads `input` and runs the lossless steps chosen by `settings`' flags once.
pub(crate) fn prepare(
    input: &[u8],
    password: Option<&str>,
    settings: &Settings,
    limits: &Limits,
    cancel: &AtomicBool,
) -> Result<Prepared, CompressError> {
    check(cancel)?;
    let mut doc = load::load(input, password, limits)?;
    check(cancel)?;
    let lossless_steps = lossless::lossless(&mut doc, settings, limits);
    check(cancel)?;
    let placements = placements(&doc, limits);
    Ok(Prepared {
        id: NEXT_PREPARED.fetch_add(1, Ordering::Relaxed),
        doc,
        placements,
        lossless_steps,
        bytes_before: input.len() as u64,
    })
}

/// One pass over a clone of the prepared document. With `image_dpi: Some`, images are
/// rewritten at (`image_dpi`, `jpeg_quality`) and unused objects pruned again when
/// `remove_unused`; the other flags were applied by `prepare`. `progress(done, total)`
/// counts images (see `rewrite_images`: always at least one call). The steps in the report sum exactly to `bytes_before - bytes_after`.
pub(crate) fn pass(
    prepared: &Prepared,
    settings: &Settings,
    cache: &mut ImageCache,
    limits: &Limits,
    cancel: &AtomicBool,
    progress: &(dyn Fn(u32, u32) + Sync),
) -> Result<CompressedDoc, CompressError> {
    check(cancel)?;
    let mut doc = prepared.doc.clone();
    let mut steps = prepared.lossless_steps.clone();
    let (images, images_saved) = match settings.image_dpi {
        Some(dpi) => {
            let rung = (dpi, settings.jpeg_quality);
            cache.bind(prepared.id, dpi);
            let r = rewrite_images(
                &mut doc,
                &prepared.placements,
                rung,
                cache,
                limits,
                cancel,
                progress,
            )?;
            if settings.remove_unused {
                let pruned = lossless::prune(&mut doc);
                if let Some(s) = steps.iter_mut().find(|s| s.step == Step::UnusedObjects) {
                    s.bytes_saved += pruned;
                }
            }
            r
        }
        None => (ImageReport::default(), 0),
    };
    steps.push(StepSaving {
        step: Step::Images,
        bytes_saved: images_saved,
    });
    check(cancel)?;
    let bytes = load::save(&mut doc)?;
    let before = prepared.bytes_before;
    let after = bytes.len() as u64;
    let others: i64 = steps.iter().map(|s| s.bytes_saved).sum();
    steps.push(StepSaving {
        step: Step::ObjectStreams,
        bytes_saved: (before as i64 - after as i64) - others,
    });
    Ok(CompressedDoc {
        report: Report {
            bytes_before: before,
            bytes_after: after,
            steps,
            images,
            settings: *settings,
        },
        bytes,
    })
}

/// Compresses `input` once with `settings`: load, lossless steps, then (with
/// `image_dpi`) the image rewrite, a second prune and save. The steps in the report
/// sum exactly to `bytes_before - bytes_after`.
pub fn plan(
    input: &[u8],
    password: Option<&str>,
    settings: &Settings,
    limits: &Limits,
    cancel: &AtomicBool,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<CompressedDoc, CompressError> {
    check(cancel)?;
    progress(Progress::Lossless);
    let prepared = prepare(input, password, settings, limits, cancel)?;
    let mut cache = ImageCache::new(limits.cache_bytes);
    let quality = settings.jpeg_quality;
    let rung_progress = |done: u32, total: u32| {
        if let Some(dpi) = settings.image_dpi {
            let index = LADDER
                .iter()
                .position(|&r| r == (dpi, quality))
                .unwrap_or(0) as u8;
            progress(Progress::Rung {
                index,
                dpi,
                quality,
                images_done: done,
                images_total: total,
            });
        }
    };
    pass(
        &prepared,
        settings,
        &mut cache,
        limits,
        cancel,
        &rung_progress,
    )
}

/// The refine step runs at most this many probes (R2).
const MAX_PROBES: u32 = 4;
/// The refine step stops once its quality interval is this narrow (R2).
const QUALITY_TOLERANCE: u8 = 3;
/// The refine step stops once a result meets the target within 1/50 = 2 % (R2).
const CLOSE_DIVISOR: u64 = 50;

/// Called after every pass of a search with its settings, output size and the images
/// it decoded (cache misses).
pub(crate) type Observer<'a> = &'a mut dyn FnMut(&Settings, u64, u64);

/// Searches for the gentlest settings whose real output meets `target` (R2): the
/// lossless pass first, then the ladder from gentle to aggressive, then a binary search
/// on JPEG quality between the first rung that meets and the one before it, at the
/// dpi of the one that meets.
///
/// `target_met` is true only when the returned bytes are at most the target. When no
/// candidate meets it, the smallest candidate (the lossless one included) is returned
/// with `target_met: false`, so the result is never larger than the lossless pass.
/// At most `1 + LADDER.len() + 4` passes run. The output depends only on the input.
pub fn search(
    input: &[u8],
    password: Option<&str>,
    target: Target,
    limits: &Limits,
    cancel: &AtomicBool,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<SearchOutcome, CompressError> {
    search_observed(
        input,
        password,
        target,
        limits,
        cancel,
        progress,
        &mut |_, _, _| {},
    )
}

/// The passes of one search over one prepared document, sharing one image cache
/// (bound to the document and the dpi by `pass`, so a dpi change clears it).
struct Passes<'a, 'o> {
    prepared: &'a Prepared,
    cache: ImageCache,
    limits: &'a Limits,
    cancel: &'a AtomicBool,
    observe: Observer<'o>,
}

impl Passes<'_, '_> {
    fn run(
        &mut self,
        settings: &Settings,
        progress: &(dyn Fn(u32, u32) + Sync),
    ) -> Result<CompressedDoc, CompressError> {
        check(self.cancel)?;
        let before = self.cache.decodes();
        let out = pass(
            self.prepared,
            settings,
            &mut self.cache,
            self.limits,
            self.cancel,
            progress,
        )?;
        (self.observe)(
            settings,
            out.bytes.len() as u64,
            self.cache.decodes() - before,
        );
        // A cancel that arrived after the pass's own last check still wins.
        check(self.cancel)?;
        Ok(out)
    }
}

/// `search`, reporting every pass to `observe`.
pub(crate) fn search_observed(
    input: &[u8],
    password: Option<&str>,
    target: Target,
    limits: &Limits,
    cancel: &AtomicBool,
    progress: &(dyn Fn(Progress) + Sync),
    observe: Observer<'_>,
) -> Result<SearchOutcome, CompressError> {
    target.validate()?;
    check(cancel)?;
    progress(Progress::Lossless);
    let prepared = prepare(input, password, &Settings::lossless(), limits, cancel)?;
    let target = target.bytes(prepared.bytes_before);
    let meets = |c: &CompressedDoc| c.bytes.len() as u64 <= target;
    let outcome = |doc: CompressedDoc| SearchOutcome {
        target_met: doc.bytes.len() as u64 <= target,
        target,
        doc,
    };
    let mut passes = Passes {
        prepared: &prepared,
        cache: ImageCache::new(limits.cache_bytes),
        limits,
        cancel,
        observe,
    };

    let lossless = passes.run(&Settings::lossless(), &|_, _| {})?;
    if meets(&lossless) {
        return Ok(outcome(lossless));
    }
    let mut smallest = lossless;
    // The first rung's image report: what the lossless candidate leaves as it is.
    let mut rung_images: Option<ImageReport> = None;
    for (k, &(dpi, quality)) in LADDER.iter().enumerate() {
        let index = k as u8;
        let rung = |images_done: u32, images_total: u32| {
            progress(Progress::Rung {
                index,
                dpi,
                quality,
                images_done,
                images_total,
            })
        };
        check(cancel)?;
        // `rewrite_images` starts the rung with `(0, total)` before any decoding.
        let candidate = passes.run(&Settings::rung(dpi, quality), &rung)?;
        if meets(&candidate) {
            let best = match k.checked_sub(1) {
                Some(prev) => refine(
                    &mut passes,
                    candidate,
                    dpi,
                    (quality, LADDER[prev].1),
                    target,
                    progress,
                )?,
                None => candidate,
            };
            return Ok(outcome(best));
        }
        // Eligibility does not depend on the rung: with no image rewritten or kept
        // (every one skipped, or none), every later rung gives the same bytes.
        let images = &candidate.report.images;
        let nothing_to_rewrite = images.recompressed + images.kept == 0;
        rung_images.get_or_insert_with(|| images.clone());
        if candidate.bytes.len() < smallest.bytes.len() {
            smallest = candidate;
        }
        if nothing_to_rewrite {
            break;
        }
    }
    // A missed target that falls back to the lossless candidate still names why its
    // images could not be recompressed (its own pass never looks at images).
    if let (None, Some(r)) = (smallest.report.settings.image_dpi, rung_images) {
        smallest.report.images = ImageReport {
            total: r.total,
            recompressed: 0,
            kept: r.recompressed + r.kept,
            skipped: r.skipped,
        };
    }
    Ok(outcome(smallest))
}

/// Binary search on quality in `(lo, hi)` at `dpi`, where `lo` met the target (giving
/// `best`) and `hi` is the previous rung's quality. Keeps the highest quality that
/// still meets; stops when `hi - lo <= 3`, after 4 probes, or once the best result is
/// within 2 % under the target (R2). By design the 2 % rule also applies to rung k's own
/// result: when it already lands within 2 % under the target, no probe runs.
fn refine(
    passes: &mut Passes<'_, '_>,
    mut best: CompressedDoc,
    dpi: u32,
    (mut lo, mut hi): (u8, u8),
    target: u64,
    progress: &(dyn Fn(Progress) + Sync),
) -> Result<CompressedDoc, CompressError> {
    let close =
        |c: &CompressedDoc| target.saturating_sub(c.bytes.len() as u64) <= target / CLOSE_DIVISOR;
    let mut probes = 0;
    while hi.saturating_sub(lo) > QUALITY_TOLERANCE && probes < MAX_PROBES && !close(&best) {
        let quality = lo + (hi - lo) / 2;
        check(passes.cancel)?;
        progress(Progress::Refine { dpi, quality });
        let candidate = passes.run(&Settings::rung(dpi, quality), &|_, _| {})?;
        probes += 1;
        if candidate.bytes.len() as u64 <= target {
            lo = quality;
            best = candidate;
        } else {
            hi = quality;
        }
    }
    Ok(best)
}

#[cfg(all(test, feature = "test-fixtures"))]
mod tests {
    use super::*;

    fn photos() -> Vec<u8> {
        // Two 900 px RGB JPEGs drawn full page (Letter).
        crate::fixtures::photo_pdf(2, 900)
    }

    #[test]
    fn warm_cache_gives_the_same_bytes_as_a_cold_one() {
        let limits = Limits::default();
        let cancel = AtomicBool::new(false);
        let p = prepare(&photos(), None, &Settings::rung(72, 60), &limits, &cancel).unwrap();
        let mut warm = ImageCache::new(limits.cache_bytes);
        let first = pass(
            &p,
            &Settings::rung(72, 60),
            &mut warm,
            &limits,
            &cancel,
            &|_, _| {},
        );
        assert_eq!(warm.len(), 2);
        for q in [50, 40] {
            let s = Settings::rung(72, q);
            let hot = pass(&p, &s, &mut warm, &limits, &cancel, &|_, _| {}).unwrap();
            let mut fresh = ImageCache::new(limits.cache_bytes);
            let cold = pass(&p, &s, &mut fresh, &limits, &cancel, &|_, _| {}).unwrap();
            assert_eq!(hot, cold);
        }
        assert!(first.unwrap().report.images.recompressed == 2);
        // A different dpi starts over.
        pass(
            &p,
            &Settings::rung(60, 40),
            &mut warm,
            &limits,
            &cancel,
            &|_, _| {},
        )
        .unwrap();
        assert_eq!(warm.len(), 2);
    }

    #[test]
    fn cancel_after_the_last_pass_still_cancels() {
        let cancel = AtomicBool::new(false);
        let mut seen = 0;
        let r = search_observed(
            &crate::fixtures::text_pdf(2),
            None,
            Target::Percent(5),
            &Limits::default(),
            &cancel,
            &|_| {},
            &mut |_, _, _| {
                seen += 1;
                cancel.store(true, Ordering::Relaxed);
            },
        );
        assert_eq!(r.unwrap_err(), CompressError::Cancelled);
        assert_eq!(seen, 1);
    }

    #[test]
    fn lossless_pass_reports_an_images_step_of_zero() {
        let limits = Limits::default();
        let cancel = AtomicBool::new(false);
        let p = prepare(&photos(), None, &Settings::lossless(), &limits, &cancel).unwrap();
        let mut cache = ImageCache::new(limits.cache_bytes);
        let out = pass(
            &p,
            &Settings::lossless(),
            &mut cache,
            &limits,
            &cancel,
            &|_, _| {},
        )
        .unwrap();
        let images = out
            .report
            .steps
            .iter()
            .find(|s| s.step == Step::Images)
            .unwrap();
        assert_eq!(images.bytes_saved, 0);
        assert_eq!(cache.len(), 0);
    }

    #[test]
    fn a_cache_never_serves_another_documents_pixels() {
        use crate::fixtures::{image_pdf, noisy_jpeg, rgb_jpeg};
        let limits = Limits::default();
        let cancel = AtomicBool::new(false);
        let s = Settings::rung(150, 62);
        // Same object ids and pixel sizes, different pictures.
        let a = prepare(&image_pdf(noisy_jpeg(900, 95)), None, &s, &limits, &cancel).unwrap();
        let b = prepare(&image_pdf(rgb_jpeg(900, 900)), None, &s, &limits, &cancel).unwrap();
        let mut shared = ImageCache::new(limits.cache_bytes);
        pass(&a, &s, &mut shared, &limits, &cancel, &|_, _| {}).unwrap();
        assert_eq!(shared.len(), 1);
        let reused = pass(&b, &s, &mut shared, &limits, &cancel, &|_, _| {}).unwrap();
        let mut fresh = ImageCache::new(limits.cache_bytes);
        let clean = pass(&b, &s, &mut fresh, &limits, &cancel, &|_, _| {}).unwrap();
        assert_eq!(reused, clean);
    }
}
