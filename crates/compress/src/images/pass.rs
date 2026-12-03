//! The image rewrite pass: every placed, eligible image is resampled when it is far
//! above the target dpi and re-encoded; the new bytes replace the old only when
//! smaller (R3–R7, R12, R17).
//!
//! The pass has three phases. Planning (serial) classifies every image, resolves its
//! soft mask and decides each output size. Encoding runs on a scoped pool under a
//! pixel budget; each job reads the document only and returns an outcome. Applying
//! (serial, in object-id order) writes the outcomes back. The output therefore does
//! not depend on thread scheduling: each job's result is a pure function of the
//! document, and the cache only ever holds pixels identical to a fresh decode.

use super::classify::{classify, deref, get, Codec, Eligible};
use super::decode::decode;
use super::encode::{encode_flate_capped, encode_jpeg, resample, target_pixels};
use crate::placement::Placements;
use crate::{CompressError, ImageReport, Limits, SkipCount, SkipReason};
use image::DynamicImage;
use lopdf::{Document, Object, ObjectId, Stream};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

const MAX_CHAIN: usize = 32;

/// A Flate re-encoding of a Flate source is kept when it is at most this many tenths
/// of the JPEG size (R5).
const FLATE_TENTHS_OF_JPEG: usize = 11;

/// Pixels ready to encode (decoded, and resampled when needed), keyed by
/// `(image id, dpi)`, so refine probes at the same dpi skip decoding. Before each pass
/// the cache is bound to one prepared document and dpi (`bind`); a change of either
/// clears it, and an unbound cache never hits or stores, so pixels of another document
/// can never be served.
pub(crate) struct ImageCache {
    /// `(document id, dpi)` the entries belong to.
    owner: Option<(u64, u32)>,
    budget: usize,
    used: usize,
    map: HashMap<(ObjectId, u32), Arc<DynamicImage>>,
    /// Images decoded (cache misses) through this cache since it was created.
    decodes: u64,
}

impl ImageCache {
    pub(crate) fn new(cache_bytes: usize) -> ImageCache {
        ImageCache {
            owner: None,
            budget: cache_bytes,
            used: 0,
            map: HashMap::new(),
            decodes: 0,
        }
    }

    pub(crate) fn clear(&mut self) {
        self.map.clear();
        self.used = 0;
    }

    /// Binds the cache to prepared document `doc` at `dpi`, clearing it on a change.
    pub(crate) fn bind(&mut self, doc: u64, dpi: u32) {
        if self.owner != Some((doc, dpi)) {
            self.clear();
            self.owner = Some((doc, dpi));
        }
    }

    fn serves(&self, dpi: u32) -> bool {
        self.owner.is_some_and(|(_, d)| d == dpi)
    }

    fn get(&self, id: ObjectId, dpi: u32, size: (u32, u32)) -> Option<Arc<DynamicImage>> {
        if !self.serves(dpi) {
            return None;
        }
        self.map
            .get(&(id, dpi))
            .filter(|img| (img.width(), img.height()) == size)
            .cloned()
    }

    /// Stores `img` if it fits in what is left of the byte budget (no eviction).
    fn insert(&mut self, id: ObjectId, dpi: u32, img: &Arc<DynamicImage>) {
        let n = img.as_bytes().len();
        if !self.serves(dpi)
            || self.map.contains_key(&(id, dpi))
            || self.used.saturating_add(n) > self.budget
        {
            return;
        }
        self.used += n;
        self.map.insert((id, dpi), Arc::clone(img));
    }

    /// Images decoded through this cache so far (every miss, stored or not).
    pub(crate) fn decodes(&self) -> u64 {
        self.decodes
    }

    #[cfg(test)]
    pub(crate) fn len(&self) -> usize {
        self.map.len()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Image,
    Mask,
}

struct Job {
    id: ObjectId,
    kind: Kind,
    e: Eligible,
    /// Output pixel size (the source size when not resampled).
    size: (u32, u32),
    orig_len: usize,
}

enum Outcome {
    Rewrite {
        content: Vec<u8>,
        filter: &'static str,
        size: (u32, u32),
    },
    Kept,
    Skip(SkipReason),
}

enum MaskRef {
    None,
    Stream(ObjectId),
    /// Present but not an image stream: fail closed.
    Bad,
}

/// What the parents of one soft mask need to know about it.
struct MaskInfo {
    /// Premultiplied (`/Matte`) or exact-match (`/Decode`, masks) semantics: the
    /// parent is skipped too and both keep their bytes.
    blocks_parent: bool,
    /// The mask's own eligibility as an 8-bit gray image (else it keeps its bytes).
    eligible: Option<Eligible>,
}

fn stream(doc: &Document, id: ObjectId) -> Option<&Stream> {
    match doc.objects.get(&id)? {
        Object::Stream(s) => Some(s),
        _ => None,
    }
}

fn is_image(doc: &Document, s: &Stream) -> bool {
    matches!(get(doc, &s.dict, b"Subtype"), Some(Object::Name(n)) if n == b"Image")
}

/// Follows a reference chain to the id of the object it ends at.
fn resolve_id(doc: &Document, o: &Object) -> Option<ObjectId> {
    let Object::Reference(mut id) = o else {
        return None;
    };
    for _ in 0..MAX_CHAIN {
        match doc.objects.get(&id)? {
            Object::Reference(next) => id = *next,
            _ => return Some(id),
        }
    }
    None
}

fn smask_of(doc: &Document, s: &Stream) -> MaskRef {
    let Ok(o) = s.dict.get(b"SMask") else {
        return MaskRef::None;
    };
    if matches!(deref(doc, o), Some(Object::Null)) {
        return MaskRef::None;
    }
    match resolve_id(doc, o) {
        Some(id) if stream(doc, id).is_some_and(|m| is_image(doc, m)) => MaskRef::Stream(id),
        _ => MaskRef::Bad,
    }
}

fn mask_info(doc: &Document, m: &Stream, limits: &Limits) -> MaskInfo {
    let matte = !matches!(get(doc, &m.dict, b"Matte"), None | Some(Object::Null));
    let c = classify(doc, m, limits);
    MaskInfo {
        blocks_parent: matte || c == Err(SkipReason::Masked),
        eligible: c
            .ok()
            .filter(|e| e.components == 1 && e.indexed_bits.is_none()),
    }
}

struct Planned {
    jobs: Vec<Job>,
    total: u32,
    skipped: BTreeMap<SkipReason, u32>,
    /// For each mask job: its parents that have an image job.
    mask_parents: HashMap<ObjectId, Vec<ObjectId>>,
}

/// Phase 1: classify every image and decide each job's output size.
fn plan_jobs(doc: &Document, placements: &Placements, dpi: u32, limits: &Limits) -> Planned {
    let images: Vec<ObjectId> = doc
        .objects
        .iter()
        .filter_map(|(id, o)| match o {
            Object::Stream(s) if is_image(doc, s) => Some(*id),
            _ => None,
        })
        .collect();

    // Soft masks belong to their parents, and explicit masks to their (skipped)
    // parents: neither is counted or processed as an image of its own.
    let mut smasks: BTreeMap<ObjectId, MaskRef> = BTreeMap::new();
    let mut not_counted: BTreeSet<ObjectId> = BTreeSet::new();
    let mut smask_ids: BTreeSet<ObjectId> = BTreeSet::new();
    for &id in &images {
        let Some(s) = stream(doc, id) else { continue };
        let m = smask_of(doc, s);
        if let MaskRef::Stream(t) = m {
            smask_ids.insert(t);
            not_counted.insert(t);
        }
        if let Some(t) = s.dict.get(b"Mask").ok().and_then(|o| resolve_id(doc, o)) {
            not_counted.insert(t);
        }
        smasks.insert(id, m);
    }
    let infos: HashMap<ObjectId, MaskInfo> = smask_ids
        .iter()
        .filter_map(|&m| Some((m, mask_info(doc, stream(doc, m)?, limits))))
        .collect();

    let mut jobs = Vec::new();
    let mut total = 0u32;
    let mut skipped: BTreeMap<SkipReason, u32> = BTreeMap::new();
    let mut targets: HashMap<ObjectId, Option<(u32, u32)>> = HashMap::new();
    for &id in images.iter().filter(|id| !not_counted.contains(id)) {
        let Some(s) = stream(doc, id) else { continue };
        total += 1;
        let mut skip = |r| *skipped.entry(r).or_insert(0) += 1;
        let e = match classify(doc, s, limits) {
            Ok(e) => e,
            Err(r) => {
                skip(r);
                continue;
            }
        };
        let Some(&inches) = placements.sizes.get(&id) else {
            skip(SkipReason::Unplaced);
            continue;
        };
        let blocked = match smasks.get(&id) {
            Some(MaskRef::Bad) => true,
            Some(MaskRef::Stream(m)) => infos.get(m).is_none_or(|i| i.blocks_parent),
            _ => false,
        };
        if blocked {
            skip(SkipReason::Masked);
            continue;
        }
        let t = target_pixels((e.width, e.height), inches, dpi);
        targets.insert(id, t);
        jobs.push(Job {
            id,
            kind: Kind::Image,
            e,
            size: t.unwrap_or((e.width, e.height)),
            orig_len: s.content.len(),
        });
    }

    // R6: a mask follows the largest size any of its parents needs. A parent that is
    // not resampled (or not rewritten at all) needs the mask's own resolution.
    let mut mask_parents = HashMap::new();
    for &m in &smask_ids {
        let (Some(info), Some(ms)) = (infos.get(&m), stream(doc, m)) else {
            continue;
        };
        let Some(me) = info.eligible else { continue };
        let parents: Vec<ObjectId> = smasks
            .iter()
            .filter(|(_, r)| matches!(r, MaskRef::Stream(t) if *t == m))
            .map(|(p, _)| *p)
            .collect();
        let with_jobs: Vec<ObjectId> = parents
            .iter()
            .copied()
            .filter(|p| targets.contains_key(p))
            .collect();
        if with_jobs.is_empty() {
            continue;
        }
        let own = (me.width, me.height);
        let mut want = (1u32, 1u32);
        for p in &parents {
            let need = match targets.get(p) {
                Some(Some(t)) => *t,
                _ => own,
            };
            want = (want.0.max(need.0), want.1.max(need.1));
        }
        if placements.sizes.contains_key(&m) {
            want = own; // also drawn on its own: keep its resolution
        }
        jobs.push(Job {
            id: m,
            kind: Kind::Mask,
            e: me,
            size: (own.0.min(want.0).max(1), own.1.min(want.1).max(1)),
            orig_len: ms.content.len(),
        });
        mask_parents.insert(m, with_jobs);
    }
    Planned {
        jobs,
        total,
        skipped,
        mask_parents,
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Phase 2 for one job: pixels (cached or decoded and resampled), then encode.
fn process(
    doc: &Document,
    job: &Job,
    (dpi, quality): (u32, u8),
    cache: &Mutex<&mut ImageCache>,
    limits: &Limits,
) -> Outcome {
    let Some(s) = stream(doc, job.id) else {
        return Outcome::Skip(SkipReason::Damaged);
    };
    let cached = lock(cache).get(job.id, dpi, job.size);
    let px = match cached {
        Some(px) => px,
        None => {
            lock(cache).decodes += 1;
            let img = match decode(doc, s, &job.e, limits) {
                Ok(img) => img,
                Err(r) => return Outcome::Skip(r),
            };
            let img = if (img.width(), img.height()) == job.size {
                img
            } else {
                resample(&img, job.size.0, job.size.1)
            };
            let px = Arc::new(img);
            lock(cache).insert(job.id, dpi, &px);
            px
        }
    };
    let encoded = match job.kind {
        // R6: masks are always Flate.
        Kind::Mask => encode_flate_capped(px.as_bytes(), job.orig_len.saturating_sub(1))
            .map(|c| (c, "FlateDecode")),
        Kind::Image => match (job.e.codec, encode_jpeg(&px, quality)) {
            (Codec::Dct, jpeg) => jpeg.map(|j| (j, "DCTDecode")),
            // R5: stay Flate when it costs at most 10 % more than JPEG.
            (Codec::Flate, Some(jpeg)) => {
                let cap = jpeg.len().saturating_mul(FLATE_TENTHS_OF_JPEG) / 10;
                match encode_flate_capped(px.as_bytes(), cap) {
                    Some(f) => Some((f, "FlateDecode")),
                    None => Some((jpeg, "DCTDecode")),
                }
            }
            // No JPEG possible (e.g. wider than JPEG allows): Flate only.
            (Codec::Flate, None) => {
                encode_flate_capped(px.as_bytes(), job.orig_len).map(|f| (f, "FlateDecode"))
            }
        },
    };
    match encoded {
        Some((content, filter)) if content.len() < job.orig_len => Outcome::Rewrite {
            content,
            filter,
            size: job.size,
        },
        _ => Outcome::Kept,
    }
}

/// Estimated peak bytes of one job: the decoded pixels, the resampler's `Rgba32F`
/// vertical-pass intermediate (`16 x source width x new height`, image 0.25) when
/// resampling, and an output-sized buffer.
fn job_weight(j: &Job) -> u64 {
    let c = u64::from(j.e.components);
    let decoded = u64::from(j.e.width) * u64::from(j.e.height) * c;
    let (tw, th) = (u64::from(j.size.0), u64::from(j.size.1));
    let intermediate = if j.size == (j.e.width, j.e.height) {
        0
    } else {
        16 * u64::from(j.e.width) * th
    };
    let packed = j.e.indexed_bits.map_or(0, |bits| {
        let stride = (u64::from(j.e.width) * u64::from(bits)).div_ceil(8);
        (2 * stride + 1) * u64::from(j.e.height)
    });
    decoded
        .saturating_add(packed)
        .saturating_add(intermediate)
        .saturating_add(tw * th * c)
}

/// Bytes in flight across the pool. An item heavier than the whole budget runs only
/// when nothing else is in flight. Permits release on drop, so a panicking worker
/// never leaves the budget held, and a poisoned lock is recovered.
struct Budget {
    cap: u64,
    inflight: Mutex<u64>,
    cv: Condvar,
}

struct Permit<'a> {
    budget: &'a Budget,
    n: u64,
}

impl Budget {
    fn new(cap: u64) -> Budget {
        Budget {
            cap,
            inflight: Mutex::new(0),
            cv: Condvar::new(),
        }
    }

    fn acquire(&self, n: u64) -> Permit<'_> {
        let mut g = lock(&self.inflight);
        while *g != 0 && g.saturating_add(n) > self.cap {
            g = self.cv.wait(g).unwrap_or_else(PoisonError::into_inner);
        }
        *g = g.saturating_add(n);
        Permit { budget: self, n }
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        {
            let mut g = lock(&self.budget.inflight);
            *g = g.saturating_sub(self.n);
        }
        self.budget.cv.notify_all();
    }
}

/// Runs `work` over `items` on `threads` scoped workers taking items from a shared
/// queue, under `budget`. Results come back in item order whatever the scheduling.
/// A panic inside `work` becomes `on_panic(item)`. `cancel` is checked before each item.
fn run_pool<T: Sync, R: Send>(
    items: &[T],
    threads: usize,
    budget: &Budget,
    cancel: &AtomicBool,
    weight: &(dyn Fn(&T) -> u64 + Sync),
    work: &(dyn Fn(&T) -> R + Sync),
    on_panic: &(dyn Fn(&T) -> R + Sync),
) -> Result<Vec<R>, CompressError> {
    let next = AtomicUsize::new(0);
    let threads = threads.clamp(1, items.len().max(1));
    let mut slots: Vec<Option<R>> = (0..items.len()).map(|_| None).collect();
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    while !cancel.load(Ordering::Relaxed) {
                        let i = next.fetch_add(1, Ordering::Relaxed);
                        let Some(item) = items.get(i) else { break };
                        let _permit = budget.acquire(weight(item));
                        if cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let r = catch_unwind(AssertUnwindSafe(|| work(item)))
                            .unwrap_or_else(|_| on_panic(item));
                        done.push((i, r));
                    }
                    done
                })
            })
            .collect();
        for h in handles {
            // A worker that died outside `work` loses its results; they become
            // `on_panic` below rather than failing the run.
            if let Ok(done) = h.join() {
                for (i, r) in done {
                    slots[i] = Some(r);
                }
            }
        }
    });
    if cancel.load(Ordering::Relaxed) {
        return Err(CompressError::Cancelled);
    }
    Ok(slots
        .into_iter()
        .zip(items)
        .map(|(r, item)| r.unwrap_or_else(|| on_panic(item)))
        .collect())
}

/// Phase 3: writes one rewrite back. Returns the bytes saved.
fn apply(doc: &mut Document, job: &Job, content: Vec<u8>, filter: &str, size: (u32, u32)) -> i64 {
    let Some(Object::Stream(s)) = doc.objects.get_mut(&job.id) else {
        return 0;
    };
    let saved = s.content.len() as i64 - content.len() as i64;
    s.dict
        .set("Filter", Object::Name(filter.as_bytes().to_vec()));
    s.dict.set("Width", i64::from(size.0));
    s.dict.set("Height", i64::from(size.1));
    s.dict.set("BitsPerComponent", 8);
    if job.e.indexed_bits.is_some() {
        let space = if job.e.components == 1 {
            "DeviceGray"
        } else {
            "DeviceRGB"
        };
        s.dict
            .set("ColorSpace", Object::Name(space.as_bytes().to_vec()));
        s.dict.remove(b"Decode");
    }
    s.dict.remove(b"DecodeParms");
    s.dict.remove(b"DP");
    s.set_content(content);
    saved
}

/// Rewrites every placed, eligible image at `(dpi, quality)`. Returns the image report
/// and the image bytes saved. `cache` hits only when bound to this document and dpi
/// (`ImageCache::bind`). `progress(done, total)` counts image jobs (not masks): it is
/// called once with `done == 0` before any work, even when `total == 0`, then once per
/// finished image with `done` strictly increasing (calls are serialised).
pub(crate) fn rewrite_images(
    doc: &mut Document,
    placements: &Placements,
    (dpi, quality): (u32, u8),
    cache: &mut ImageCache,
    limits: &Limits,
    cancel: &AtomicBool,
    progress: &(dyn Fn(u32, u32) + Sync),
) -> Result<(ImageReport, i64), CompressError> {
    if cancel.load(Ordering::Relaxed) {
        return Err(CompressError::Cancelled);
    }
    let Planned {
        jobs,
        total,
        mut skipped,
        mask_parents,
    } = plan_jobs(doc, placements, dpi, limits);

    let images_total = jobs.iter().filter(|j| j.kind == Kind::Image).count() as u32;
    progress(0, images_total);
    let done = Mutex::new(0u32);
    let outcomes = {
        let doc: &Document = doc;
        let cache = Mutex::new(cache);
        let work = |job: &Job| {
            let out = process(doc, job, (dpi, quality), &cache, limits);
            if job.kind == Kind::Image {
                let mut n = lock(&done);
                *n += 1;
                progress(*n, images_total);
            }
            out
        };
        run_pool(
            &jobs,
            limits.threads,
            &Budget::new(limits.inflight_bytes),
            cancel,
            &job_weight,
            &work,
            &|_: &Job| Outcome::Skip(SkipReason::Damaged),
        )?
    };

    let mut report = ImageReport {
        total,
        ..ImageReport::default()
    };
    let mut saved = 0i64;
    let mut rewritten: BTreeSet<ObjectId> = BTreeSet::new();
    let mut masks = Vec::new();
    for (job, out) in jobs.iter().zip(outcomes) {
        if job.kind == Kind::Mask {
            masks.push((job, out));
            continue;
        }
        match out {
            Outcome::Rewrite {
                content,
                filter,
                size,
            } => {
                saved += apply(doc, job, content, filter, size);
                report.recompressed += 1;
                rewritten.insert(job.id);
            }
            Outcome::Kept => report.kept += 1,
            Outcome::Skip(r) => *skipped.entry(r).or_insert(0) += 1,
        }
    }
    // A mask changes only when at least one of its parents was rewritten; if every
    // parent kept its bytes (or failed), so does the mask.
    for (job, out) in masks {
        let parents = mask_parents.get(&job.id).map_or(&[][..], Vec::as_slice);
        if let Outcome::Rewrite {
            content,
            filter,
            size,
        } = out
        {
            if parents.iter().any(|p| rewritten.contains(p)) {
                saved += apply(doc, job, content, filter, size);
            }
        }
    }
    if placements.inline_images > 0 {
        *skipped.entry(SkipReason::Inline).or_insert(0) += placements.inline_images;
    }
    report.skipped = skipped
        .into_iter()
        .map(|(reason, count)| SkipCount { reason, count })
        .collect();
    Ok((report, saved))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    fn pool_in_thread(
        items: Vec<u32>,
        threads: usize,
        cap: u64,
        panic_on: u32,
    ) -> (Result<Vec<i64>, CompressError>, u64) {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let budget = Budget::new(cap);
            let r = run_pool(
                &items,
                threads,
                &budget,
                &AtomicBool::new(false),
                &|_| 10,
                &|&i| {
                    if i == panic_on {
                        panic!("injected worker panic");
                    }
                    std::thread::sleep(Duration::from_millis(2));
                    i64::from(i)
                },
                &|_| -1,
            );
            let left = *lock(&budget.inflight);
            tx.send((r, left)).unwrap();
        });
        rx.recv_timeout(Duration::from_secs(30))
            .expect("pool deadlocked")
    }

    #[test]
    fn worker_panic_is_contained_and_frees_the_budget() {
        // cap 10: every item (weight 10) runs alone, so the others wait on the condvar
        // while the panicking item is in flight.
        let (r, left) = pool_in_thread((0..12).collect(), 4, 10, 5);
        let r = r.unwrap();
        assert_eq!(r[5], -1);
        assert_eq!(r.iter().filter(|&&v| v == -1).count(), 1);
        assert_eq!(r[11], 11);
        assert_eq!(left, 0);
        // An item heavier than the whole budget still runs (alone).
        let (r, left) = pool_in_thread((0..6).collect(), 3, 1, 99);
        assert_eq!(r.unwrap(), (0..6).collect::<Vec<i64>>());
        assert_eq!(left, 0);
    }

    #[test]
    fn poisoned_budget_lock_is_recovered() {
        let budget = Budget::new(100);
        let _ = std::thread::scope(|s| {
            s.spawn(|| {
                let _g = budget.inflight.lock().unwrap();
                panic!("poison the lock");
            })
            .join()
        });
        assert!(budget.inflight.is_poisoned());
        let p = budget.acquire(40);
        assert_eq!(*lock(&budget.inflight), 40);
        drop(p);
        assert_eq!(*lock(&budget.inflight), 0);
    }

    #[test]
    fn cancel_before_any_item() {
        let budget = Budget::new(10);
        let r: Result<Vec<u8>, _> = run_pool(
            &[1u8, 2, 3],
            2,
            &budget,
            &AtomicBool::new(true),
            &|_| 1,
            &|&i| i,
            &|_| 0,
        );
        assert_eq!(r.unwrap_err(), CompressError::Cancelled);
    }

    #[test]
    fn cache_respects_budget_document_and_dpi() {
        let img = Arc::new(DynamicImage::new_luma8(10, 10)); // 100 bytes
        let mut c = ImageCache::new(150);
        c.insert((1, 0), 150, &img); // unbound: never stores
        assert_eq!(c.len(), 0);
        c.bind(7, 150);
        c.insert((1, 0), 150, &img);
        c.insert((2, 0), 150, &img); // over budget: not stored
        assert_eq!(c.len(), 1);
        assert!(c.get((1, 0), 150, (10, 10)).is_some());
        assert!(c.get((1, 0), 150, (5, 5)).is_none()); // size must match
        assert!(c.get((1, 0), 96, (10, 10)).is_none()); // other dpi
        c.bind(7, 150);
        assert_eq!(c.len(), 1);
        c.bind(8, 150); // another document
        assert_eq!(c.len(), 0);
        c.insert((2, 0), 150, &img);
        c.bind(8, 96);
        assert_eq!(c.len(), 0);
    }

    fn job(src: (u32, u32), comps: u8, size: (u32, u32)) -> Job {
        Job {
            id: (1, 0),
            kind: Kind::Image,
            e: Eligible {
                codec: Codec::Flate,
                components: comps,
                indexed_bits: None,
                width: src.0,
                height: src.1,
                png_predictor: false,
            },
            size,
            orig_len: 0,
        }
    }

    #[test]
    fn weight_estimates_peak_bytes() {
        // Not resampled: decoded bytes plus an output-sized encode buffer.
        assert_eq!(job_weight(&job((100, 50), 3, (100, 50))), 2 * 100 * 50 * 3);
        // Resampled: + the Rgba32F vertical-pass intermediate (16 B x src_w x new_h).
        assert_eq!(
            job_weight(&job((1000, 800), 1, (100, 80))),
            1000 * 800 + 16 * 1000 * 80 + 100 * 80
        );
    }

    #[test]
    fn tall_narrow_image_is_weighted_by_its_intermediate() {
        // 3000 x 9900 gray placed at 1 in x 33 in, 300 dpi: only the width shrinks, so
        // the float intermediate (3000 x 9900 x 16) dwarfs the decoded pixels.
        let size = target_pixels((3000, 9900), (1.0, 33.0), 300).unwrap();
        assert_eq!(size, (300, 9900));
        let w = job_weight(&job((3000, 9900), 1, size));
        let pixels = 3000u64 * 9900;
        assert!(w >= 16 * pixels, "{w}");
        assert!(w > 16 * pixels + pixels);
    }
}
