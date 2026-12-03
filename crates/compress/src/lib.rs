//! Pure-Rust PDF size reduction (no PDFium). See the M6b plan.

#[cfg(feature = "test-fixtures")]
pub mod fixtures;
mod images;
mod load;
mod lossless;
mod placement;
mod search;
mod types;

pub use search::{plan, search};

pub use types::{
    CompressError, CompressedDoc, ImageReport, Limits, Progress, Report, SearchOutcome, Settings,
    SkipCount, SkipReason, Step, StepSaving, Target, LADDER, MB,
};

/// Test hook: the sorted displayed sizes (inches) of every placed image, and the
/// inline-image count.
#[cfg(feature = "test-fixtures")]
#[doc(hidden)]
pub fn placement_sizes(pdf: &[u8]) -> (Vec<(f32, f32)>, u32) {
    let doc = load::load(pdf, None, &Limits::default()).expect("fixture loads");
    let p = placement::placements(&doc, &Limits::default());
    let mut sizes: Vec<(f32, f32)> = p.sizes.values().copied().collect();
    sizes.sort_by(|a, b| a.partial_cmp(b).unwrap());
    (sizes, p.inline_images)
}

/// Test hook: the unparsed-stream count.
#[cfg(feature = "test-fixtures")]
#[doc(hidden)]
pub fn placement_unparsed(pdf: &[u8]) -> u32 {
    let doc = load::load(pdf, None, &Limits::default()).expect("fixture loads");
    placement::placements(&doc, &Limits::default()).unparsed_streams()
}

/// Test hook: the unparsed-stream count under a custom retained-ops budget.
#[cfg(feature = "test-fixtures")]
#[doc(hidden)]
pub fn placement_unparsed_with_budget(pdf: &[u8], max_retained_ops: usize) -> u32 {
    let limits = Limits {
        max_retained_ops,
        ..Limits::default()
    };
    let doc = load::load(pdf, None, &limits).expect("fixture loads");
    placement::placements(&doc, &limits).unparsed_streams()
}

/// Test hook: classify and decode the first image XObject (lowest object id) and
/// return its decoded size and raw 8-bit samples (gray or RGB, row-major).
#[cfg(feature = "test-fixtures")]
#[doc(hidden)]
pub fn decode_first_image(pdf: &[u8]) -> Result<(u32, u32, Vec<u8>), SkipReason> {
    let limits = Limits::default();
    let doc = load::load(pdf, None, &limits).expect("fixture loads");
    let stream = doc
        .objects
        .values()
        .find_map(|o| match o {
            lopdf::Object::Stream(s)
                if s.dict.get(b"Subtype").and_then(|o| o.as_name()).ok() == Some(b"Image") =>
            {
                Some(s)
            }
            _ => None,
        })
        .expect("fixture has an image");
    let e = images::classify::classify(&doc, stream, &limits)?;
    let img = images::decode::decode(&doc, stream, &e, &limits)?;
    Ok((img.width(), img.height(), img.into_bytes()))
}

/// Test hook: classify and decode the first image and return its decoded size.
#[cfg(feature = "test-fixtures")]
#[doc(hidden)]
pub fn classify_first_image(pdf: &[u8]) -> Result<(u32, u32), SkipReason> {
    decode_first_image(pdf).map(|(w, h, _)| (w, h))
}

/// Test hook: the resample target of R3 (`None` = keep the pixel size).
#[cfg(feature = "test-fixtures")]
#[doc(hidden)]
pub fn target_pixels(px: (u32, u32), inches: (f32, f32), dpi: u32) -> Option<(u32, u32)> {
    images::encode::target_pixels(px, inches, dpi)
}

/// Test hook: classify and decode the image XObject `id` (object number, generation)
/// and return its decoded size and raw 8-bit samples.
#[cfg(feature = "test-fixtures")]
#[doc(hidden)]
pub fn decode_image(pdf: &[u8], id: (u32, u16)) -> Result<(u32, u32, Vec<u8>), SkipReason> {
    let limits = Limits::default();
    let doc = load::load(pdf, None, &limits).expect("fixture loads");
    let Some(lopdf::Object::Stream(stream)) = doc.objects.get(&id) else {
        panic!("no stream {id:?}");
    };
    let e = images::classify::classify(&doc, stream, &limits)?;
    let img = images::decode::decode(&doc, stream, &e, &limits)?;
    Ok((img.width(), img.height(), img.into_bytes()))
}

/// Test hook: one pass of a search (settings, output size, images decoded).
#[cfg(feature = "test-fixtures")]
#[doc(hidden)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TracedPass {
    pub settings: Settings,
    pub bytes: u64,
    pub decodes: u64,
}

/// Test hook: `search` with progress, also returning every pass it ran.
#[cfg(feature = "test-fixtures")]
#[doc(hidden)]
pub fn search_trace_with_progress(
    input: &[u8],
    password: Option<&str>,
    target: Target,
    limits: &Limits,
    cancel: &std::sync::atomic::AtomicBool,
    progress: &(dyn Fn(Progress) + Sync),
) -> (Result<SearchOutcome, CompressError>, Vec<TracedPass>) {
    let mut passes = Vec::new();
    let out = search::search_observed(
        input,
        password,
        target,
        limits,
        cancel,
        progress,
        &mut |s, bytes, decodes| {
            passes.push(TracedPass {
                settings: *s,
                bytes,
                decodes,
            })
        },
    );
    (out, passes)
}

/// Test hook: `search` without progress, also returning every pass it ran.
#[cfg(feature = "test-fixtures")]
#[doc(hidden)]
pub fn search_trace(
    input: &[u8],
    password: Option<&str>,
    target: Target,
    limits: &Limits,
) -> (Result<SearchOutcome, CompressError>, Vec<TracedPass>) {
    let cancel = std::sync::atomic::AtomicBool::new(false);
    search_trace_with_progress(input, password, target, limits, &cancel, &|_| {})
}
