use std::collections::{HashMap, HashSet};
use std::mem::size_of;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use ocr::{
    probe_vision_availability, OcrAvailability, OcrEngine, OcrLine, OcrOptions,
    OcrRecognitionLevel, OcrWord, ProcessEngine,
};
use pdf_core::{
    CoreError, DocId, DocInfo, DocWorker, LayoutPreview, OcrPageInfo, OcrPageResult,
    OcrSourceVersion, RectPt, ScanLineInfo, ScanLineTarget, TextEditOutcome,
};
use serde::Serialize;
use tauri::{
    ipc::{Channel, Response},
    State, WebviewWindow,
};

use crate::{commands::blocking, state::AppState};

const MAX_RESULTS_BYTES: usize = 8 * 1024 * 1024;
/// Pages recognized side by side. Each holds a raster of up to 30 MB and a worker process.
const PARALLEL_PAGES: usize = 2;

#[derive(Default)]
pub struct OcrJobs {
    state: Mutex<Jobs>,
    // Hold the lane before requesting a raster so other windows queue no bitmaps.
    lane: Arc<Mutex<()>>,
    recognized: Arc<Recognitions>,
    // One for the whole app, so its worker stays warm between requests. A worker that fails
    // is replaced by the engine itself, and idle workers exit when the app does.
    engine: Arc<ProcessEngine>,
}

/// Recognized lines kept per document page, so a page that was already read at a revision is not
/// recognized again (a recognition takes tens of seconds on some macOS builds). A change to the
/// document advances its revision, which makes the entry unusable.
#[derive(Default)]
struct Recognitions {
    pages: Mutex<HashMap<(u64, u32), Recognized>>,
}

/// What decides how accurate recognized lines are.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Quality {
    level: OcrRecognitionLevel,
    max_dpi: Option<u32>,
}

impl From<OcrRecognitionLevel> for Quality {
    fn from(level: OcrRecognitionLevel) -> Self {
        Self {
            level,
            max_dpi: None,
        }
    }
}

struct Recognized {
    revision: u64,
    quality: Quality,
    languages: Vec<String>,
    lines: Vec<OcrLine>,
}

impl Recognitions {
    fn remember(
        &self,
        doc: u64,
        page: u32,
        revision: u64,
        languages: &[String],
        quality: impl Into<Quality>,
        lines: &[OcrLine],
    ) {
        lock(&self.pages).insert(
            (doc, page),
            Recognized {
                revision,
                quality: quality.into(),
                languages: languages.to_vec(),
                lines: lines.to_vec(),
            },
        );
    }

    fn recall(
        &self,
        doc: u64,
        page: u32,
        revision: u64,
        languages: &[String],
        quality: impl Into<Quality>,
    ) -> Option<Vec<OcrLine>> {
        let quality = quality.into();
        lock(&self.pages)
            .get(&(doc, page))
            .filter(|entry| {
                entry.revision == revision
                    && entry.quality == quality
                    && entry.languages == languages
            })
            .map(|entry| entry.lines.clone())
    }

    fn forget(&self, doc: u64) {
        lock(&self.pages).retain(|(owner, _), _| *owner != doc);
    }
}

#[derive(Default)]
struct Jobs {
    next: u64,
    windows: HashMap<String, Job>,
}

#[derive(Clone)]
struct Work {
    id: u64,
    doc: u64,
    cancelled: Arc<AtomicBool>,
}

struct Job {
    work: Work,
    ready: Option<Ready>,
}

enum Ready {
    Searchable(Prepared),
    ScanEdit(Vec<ScanLineTarget>),
}

struct Prepared {
    source: OcrSourceVersion,
    pages: Vec<OcrPageResult>,
    languages: Vec<String>,
    quality: Quality,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingSearchable {
    preparation_id: String,
    recognized_pages: usize,
    skipped_pages: usize,
}

#[derive(Serialize)]
pub struct OcrPagesResponse {
    pages: Vec<OcrPageInfo>,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
enum Stage {
    Waiting,
    Rasterizing,
    Recognizing,
    Prepared,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrProgress {
    stage: Stage,
    completed: usize,
    total: usize,
    page: Option<u32>,
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(|error| error.into_inner())
}

fn invalid(message: impl Into<String>) -> CoreError {
    CoreError::InvalidRequest(message.into())
}

impl Work {
    fn check(&self) -> Result<(), CoreError> {
        if self.cancelled.load(Ordering::SeqCst) {
            Err(CoreError::Cancelled)
        } else {
            Ok(())
        }
    }
}

impl OcrJobs {
    fn begin(&self, window: &str, doc: u64) -> Result<Work, CoreError> {
        let mut state = lock(&self.state);
        if state.windows.contains_key(window) {
            return Err(invalid("This window already has an OCR job."));
        }
        state.next = state.next.checked_add(1).ok_or(CoreError::WorkerGone)?;
        let work = Work {
            id: state.next,
            doc,
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        state.windows.insert(
            window.into(),
            Job {
                work: work.clone(),
                ready: None,
            },
        );
        Ok(work)
    }

    fn ready(&self, window: &str, work: &Work, prepared: Ready) -> Result<(), CoreError> {
        let mut state = lock(&self.state);
        let job = state
            .windows
            .get_mut(window)
            .filter(|job| job.work.id == work.id)
            .ok_or(CoreError::Cancelled)?;
        work.check()?;
        job.ready = Some(prepared);
        Ok(())
    }

    fn take(&self, window: &str, id: u64) -> Result<(Work, Prepared), CoreError> {
        let mut state = lock(&self.state);
        let job = state
            .windows
            .get_mut(window)
            .filter(|job| job.work.id == id)
            .ok_or(CoreError::Stale)?;
        if !matches!(job.ready, Some(Ready::Searchable(_))) {
            return Err(CoreError::Stale);
        }
        let Some(Ready::Searchable(prepared)) = job.ready.take() else {
            unreachable!("checked while holding OCR job lock");
        };
        Ok((job.work.clone(), prepared))
    }

    fn scan_line(
        &self,
        window: &str,
        id: u64,
        line: u32,
    ) -> Result<(Work, ScanLineTarget), CoreError> {
        let state = lock(&self.state);
        let job = state
            .windows
            .get(window)
            .filter(|job| job.work.id == id)
            .ok_or(CoreError::Stale)?;
        job.work.check()?;
        let Some(Ready::ScanEdit(lines)) = &job.ready else {
            return Err(CoreError::Stale);
        };
        let target = lines
            .get(line as usize)
            .filter(|item| item.info().id == line)
            .ok_or(CoreError::Stale)?;
        Ok((job.work.clone(), target.clone()))
    }

    fn discard(&self, window: &str, id: u64) {
        let mut state = lock(&self.state);
        if state
            .windows
            .get(window)
            .is_some_and(|job| job.work.id == id)
        {
            state.windows.remove(window);
        }
    }

    fn cancel(&self, window: &str, doc: u64) {
        let mut state = lock(&self.state);
        if state
            .windows
            .get(window)
            .is_some_and(|job| job.work.doc == doc)
        {
            let job = state.windows.remove(window).expect("checked while locked");
            job.work.cancelled.store(true, Ordering::SeqCst);
        }
    }

    pub(crate) fn close_document(&self, doc: u64) {
        self.recognized.forget(doc);
        lock(&self.state).windows.retain(|_, job| {
            if job.work.doc == doc {
                job.work.cancelled.store(true, Ordering::SeqCst);
                false
            } else {
                true
            }
        });
    }

    pub(crate) fn close_window(&self, window: &str) {
        if let Some(job) = lock(&self.state).windows.remove(window) {
            job.work.cancelled.store(true, Ordering::SeqCst);
        }
    }
}

fn supported(engine: &impl OcrEngine) -> Result<Vec<String>, CoreError> {
    let mut languages = engine
        .supported_languages()
        .map_err(|error| invalid(error.to_string()))?;
    // This release embeds and tests Latin and Cyrillic text.
    languages.retain(|language| {
        matches!(
            language.split('-').next(),
            Some(
                "en" | "fr"
                    | "it"
                    | "de"
                    | "es"
                    | "pt"
                    | "ru"
                    | "uk"
                    | "vi"
                    | "tr"
                    | "id"
                    | "cs"
                    | "da"
                    | "nl"
                    | "no"
                    | "nn"
                    | "nb"
                    | "ms"
                    | "pl"
                    | "ro"
                    | "sv"
                    | "fi"
            )
        )
    });
    Ok(languages)
}

fn result_bytes(lines: &Vec<OcrLine>) -> usize {
    lines.iter().fold(
        lines.capacity().saturating_mul(size_of::<OcrLine>()),
        |sum, line| {
            sum.saturating_add(line.text.capacity())
                .saturating_add(line.words.capacity().saturating_mul(size_of::<OcrWord>()))
        },
    )
}

struct Request {
    revision: u64,
    pages: Vec<u32>,
    languages: Vec<String>,
    level: OcrRecognitionLevel,
    max_dpi: Option<u32>,
}

/// The accuracy choice a caller may opt into; the default is `Accurate`.
#[derive(Clone, Copy, Default, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecognizeChoice {
    #[serde(default)]
    recognition_level: OcrRecognitionLevel,
    #[serde(default)]
    max_dpi: Option<u32>,
}

/// Refuses OCR work up front, before any page is rasterized, with the reason it cannot run.
fn require_vision(availability: OcrAvailability) -> Result<(), CoreError> {
    if availability.available {
        return Ok(());
    }
    Err(invalid(availability.detail.unwrap_or_else(|| {
        "Apple Vision text recognition is unavailable on this Mac.".into()
    })))
}

fn request_languages(
    engine: &impl OcrEngine,
    languages: Vec<String>,
) -> Result<Vec<String>, CoreError> {
    if languages.is_empty() {
        return Ok(languages);
    }
    let available = supported(engine)?;
    let mut seen = HashSet::new();
    let languages: Vec<_> = languages
        .into_iter()
        .filter(|lang| available.contains(lang) && seen.insert(lang.clone()))
        .collect();
    if languages.is_empty() {
        return Err(invalid("Choose at least one available OCR language."));
    }
    Ok(languages)
}

fn wait_for_ocr<'a>(
    lane: &'a Mutex<()>,
    work: &Work,
    queued: impl FnOnce(),
) -> Result<MutexGuard<'a, ()>, CoreError> {
    use std::sync::TryLockError;
    match lane.try_lock() {
        Ok(guard) => return Ok(guard),
        Err(TryLockError::Poisoned(error)) => return Ok(error.into_inner()),
        Err(TryLockError::WouldBlock) => queued(),
    }
    loop {
        work.check()?;
        match lane.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(TryLockError::Poisoned(error)) => return Ok(error.into_inner()),
            Err(TryLockError::WouldBlock) => {
                std::thread::sleep(std::time::Duration::from_millis(25))
            }
        }
    }
}

fn prepare(
    worker: DocWorker,
    lane: &Mutex<()>,
    engine: &(impl OcrEngine + Sync),
    work: &Work,
    request: Request,
    progress: impl Fn(OcrProgress),
) -> Result<Prepared, CoreError> {
    let _lane = wait_for_ocr(lane, work, || {
        progress(OcrProgress {
            stage: Stage::Waiting,
            completed: 0,
            total: request.pages.len(),
            page: None,
        })
    })?;
    work.check()?;
    let languages = request_languages(engine, request.languages)?;
    let doc = DocId(work.doc);
    let listed = worker.ocr_pages(doc, request.revision)?;
    let eligible: HashSet<_> = listed
        .pages
        .into_iter()
        .filter(|info| info.eligible)
        .map(|info| info.page)
        .collect();
    let mut seen = HashSet::new();
    let pages: Vec<_> = request
        .pages
        .into_iter()
        .filter(|page| eligible.contains(page) && seen.insert(*page))
        .collect();
    let mut used = 0usize;
    let mut recognized = Vec::new();
    let options = OcrOptions {
        recognition_level: request.level,
        ..OcrOptions::default()
    };
    let mut completed = 0;
    let report = |stage, page, completed| {
        progress(OcrProgress {
            stage,
            page: Some(page),
            completed,
            total: pages.len(),
        })
    };
    let render = |batch: &[u32], completed| {
        batch
            .iter()
            .map(|&page| {
                work.check()?;
                report(Stage::Rasterizing, page, completed);
                worker.ocr_raster_capped(doc, listed.source, page, request.max_dpi)
            })
            .collect::<Result<Vec<_>, CoreError>>()
    };
    let mut batches = pages.chunks(PARALLEL_PAGES).peekable();
    let mut rasters = match batches.peek() {
        Some(batch) => render(batch, completed)?,
        None => Vec::new(),
    };
    while let Some(batch) = batches.next() {
        work.check()?;
        // The next batch is rendered while this one is recognized, so at most two are held.
        let (results, upcoming) = std::thread::scope(|scope| {
            let running: Vec<_> = std::mem::take(&mut rasters)
                .into_iter()
                .map(|raster| {
                    let (languages, options) = (&languages, &options);
                    scope.spawn(move || {
                        engine.recognize_cancellable(
                            &raster.pixels,
                            languages,
                            options,
                            &work.cancelled,
                        )
                    })
                })
                .collect();
            let upcoming = batches.peek().map(|next| render(next, completed));
            report(Stage::Recognizing, batch[0], completed);
            let results: Vec<_> = running.into_iter().map(|handle| handle.join()).collect();
            (results, upcoming)
        });
        work.check()?;
        for (&page, result) in batch.iter().zip(results) {
            let mut lines = result
                .map_err(|_| CoreError::WorkerGone)?
                .map_err(|error| invalid(error.to_string()))?;
            completed += 1;
            lines.retain(|line| !line.text.trim().is_empty());
            if !lines.is_empty() {
                used = used.saturating_add(result_bytes(&lines));
                recognized.push(OcrPageResult { page, lines });
                if used.saturating_add(
                    recognized
                        .capacity()
                        .saturating_mul(size_of::<OcrPageResult>()),
                ) > MAX_RESULTS_BYTES
                {
                    return Err(invalid(
                        "The OCR results are too large. Choose a smaller page range.",
                    ));
                }
            }
        }
        if let Some(upcoming) = upcoming {
            rasters = upcoming?;
        }
    }
    work.check()?;
    progress(OcrProgress {
        stage: Stage::Prepared,
        page: None,
        completed: pages.len(),
        total: pages.len(),
    });
    Ok(Prepared {
        source: listed.source,
        pages: recognized,
        languages,
        quality: Quality {
            level: request.level,
            max_dpi: request.max_dpi,
        },
    })
}

fn require_owner(state: &AppState, window: &str, doc: u64) -> Result<(), CoreError> {
    if state.windows.is_owned_by(doc, window) {
        Ok(())
    } else {
        Err(CoreError::Cancelled)
    }
}

/// Appended to a draft whose scanned pages could not be read, so their text is not lost silently.
fn unrecognized_note(pages: &[u32], reason: &str) -> String {
    let pages: Vec<_> = pages.iter().map(|page| (page + 1).to_string()).collect();
    format!(
        "> Text on scanned page(s) {} was not recognized: {reason}\n",
        pages.join(", ")
    )
}

/// A Markdown draft with scanned pages recognized, or noted as missing when Vision cannot run.
fn markdown_draft(
    worker: &DocWorker,
    lane: &Mutex<()>,
    engine: &(impl OcrEngine + Sync),
    work: &Work,
    availability: OcrAvailability,
    revision: u64,
    pages: Vec<u32>,
) -> Result<String, CoreError> {
    let doc = DocId(work.doc);
    if let Err(error) = require_vision(availability) {
        let scans: HashSet<_> = worker
            .ocr_pages(doc, revision)?
            .pages
            .into_iter()
            .filter(|info| info.eligible)
            .map(|info| info.page)
            .collect();
        let mut missing: Vec<_> = pages
            .iter()
            .copied()
            .filter(|page| scans.contains(page))
            .collect();
        missing.sort_unstable();
        missing.dedup();
        work.check()?;
        let mut markdown = worker.prepare_markdown(doc, revision, pages)?;
        if !missing.is_empty() {
            let reason = match error {
                CoreError::InvalidRequest(reason) => reason,
                other => other.to_string(),
            };
            if !markdown.trim().is_empty() {
                markdown.truncate(markdown.trim_end().len());
                markdown.push_str("\n\n");
            }
            markdown.push_str(&unrecognized_note(&missing, &reason));
        }
        return Ok(markdown);
    }
    let recognized = prepare(
        worker.clone(),
        lane,
        engine,
        work,
        Request {
            revision,
            pages: pages.clone(),
            languages: Vec::new(),
            level: OcrRecognitionLevel::Accurate,
            max_dpi: None,
        },
        |_| {},
    )?;
    work.check()?;
    worker.prepare_markdown_with_ocr(doc, revision, pages, recognized.pages)
}

pub(crate) async fn markdown_with_ocr(
    state: &State<'_, AppState>,
    label: &str,
    doc: u64,
    revision: u64,
    pages: Vec<u32>,
) -> Result<String, CoreError> {
    require_owner(state, label, doc)?;
    let work = state.ocr.begin(label, doc)?;
    let run = work.clone();
    let lane = state.ocr.lane.clone();
    let engine = state.ocr.engine.clone();
    let result = blocking(state, move |worker| {
        markdown_draft(
            &worker,
            &lane,
            engine.as_ref(),
            &run,
            probe_vision_availability(),
            revision,
            pages,
        )
    })
    .await;
    state.ocr.discard(label, work.id);
    result
}

#[tauri::command]
pub async fn ocr_pages(
    window: WebviewWindow,
    state: State<'_, AppState>,
    doc: u64,
    revision: u64,
) -> Result<OcrPagesResponse, CoreError> {
    require_owner(&state, window.label(), doc)?;
    blocking(&state, move |worker| {
        worker
            .ocr_pages(DocId(doc), revision)
            .map(|list| OcrPagesResponse { pages: list.pages })
    })
    .await
}

#[tauri::command]
pub async fn ocr_availability() -> Result<OcrAvailability, CoreError> {
    tauri::async_runtime::spawn_blocking(probe_vision_availability)
        .await
        .map_err(|_| CoreError::WorkerGone)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScanEligibility {
    ocr_pages: Vec<u32>,
    scan_edit_pages: Vec<u32>,
    availability: OcrAvailability,
}

fn eligible_pages(pages: Vec<OcrPageInfo>) -> Vec<u32> {
    pages
        .into_iter()
        .filter(|info| info.eligible)
        .map(|info| info.page)
        .collect()
}

/// Both scan checks and Vision availability in one call.
#[tauri::command]
pub async fn scan_eligibility(
    window: WebviewWindow,
    state: State<'_, AppState>,
    doc: u64,
    revision: u64,
) -> Result<ScanEligibility, CoreError> {
    require_owner(&state, window.label(), doc)?;
    blocking(&state, move |worker| {
        let ocr = worker.ocr_pages(DocId(doc), revision)?;
        let edit = worker.scan_edit_pages(DocId(doc), revision)?;
        Ok(ScanEligibility {
            ocr_pages: eligible_pages(ocr.pages),
            scan_edit_pages: eligible_pages(edit.pages),
            availability: probe_vision_availability(),
        })
    })
    .await
}

#[tauri::command]
pub async fn ocr_languages() -> Result<Vec<String>, CoreError> {
    tauri::async_runtime::spawn_blocking(|| supported(&ProcessEngine::new()))
        .await
        .map_err(|_| CoreError::WorkerGone)?
}

#[allow(clippy::too_many_arguments)] // Tauri binds each IPC argument by name.
#[tauri::command]
pub async fn prepare_searchable(
    window: WebviewWindow,
    state: State<'_, AppState>,
    doc: u64,
    revision: u64,
    pages: Vec<u32>,
    languages: Vec<String>,
    options: Option<RecognizeChoice>,
    on_progress: Channel<OcrProgress>,
) -> Result<PendingSearchable, CoreError> {
    let label = window.label();
    require_owner(&state, label, doc)?;
    require_vision(probe_vision_availability())?;
    let RecognizeChoice {
        recognition_level: level,
        max_dpi,
    } = options.unwrap_or_default();
    let work = state.ocr.begin(label, doc)?;
    if let Err(error) = require_owner(&state, label, doc) {
        state.ocr.discard(label, work.id);
        return Err(error);
    }
    let requested = pages.iter().copied().collect::<HashSet<_>>().len();
    let run = work.clone();
    let lane = state.ocr.lane.clone();
    let engine = state.ocr.engine.clone();
    let result = blocking(&state, move |worker| {
        prepare(
            worker,
            &lane,
            engine.as_ref(),
            &run,
            Request {
                revision,
                pages,
                languages,
                level,
                max_dpi,
            },
            |progress| {
                let _ = on_progress.send(progress);
            },
        )
    })
    .await;
    let finish = result.and_then(|prepared| {
        require_owner(&state, label, doc)?;
        let recognized_pages = prepared.pages.len();
        let preparation_id = if recognized_pages == 0 {
            state.ocr.discard(label, work.id);
            String::new()
        } else {
            state.ocr.ready(label, &work, Ready::Searchable(prepared))?;
            work.id.to_string()
        };
        Ok(PendingSearchable {
            preparation_id,
            recognized_pages,
            skipped_pages: requested.saturating_sub(recognized_pages),
        })
    });
    if finish.is_err() {
        state.ocr.discard(label, work.id);
    }
    finish
}

#[tauri::command]
pub async fn commit_searchable(
    window: WebviewWindow,
    state: State<'_, AppState>,
    preparation_id: String,
) -> Result<DocInfo, CoreError> {
    let id = preparation_id.parse().map_err(|_| CoreError::Stale)?;
    let label = window.label();
    let (work, prepared) = state.ocr.take(label, id)?;
    // The text layer does not change the page's pixels, so these lines also describe the
    // committed revision; scan editing reuses them instead of recognizing the page again.
    let languages = prepared.languages.clone();
    let quality = prepared.quality;
    let lines: Vec<_> = prepared
        .pages
        .iter()
        .map(|page| (page.page, page.lines.clone()))
        .collect();
    let result = match require_owner(&state, label, work.doc) {
        Ok(()) => {
            blocking(&state, move |worker| {
                worker.commit_searchable(
                    DocId(work.doc),
                    prepared.source,
                    prepared.pages,
                    work.cancelled,
                )
            })
            .await
        }
        Err(error) => Err(error),
    };
    state.ocr.discard(label, id);
    if let Ok(info) = &result {
        for (page, lines) in &lines {
            state.ocr.recognized.remember(
                work.doc,
                *page,
                info.revision,
                &languages,
                quality,
                lines,
            );
        }
    }
    result
}

#[tauri::command]
pub fn cancel_searchable(window: WebviewWindow, state: State<'_, AppState>, doc: u64) {
    state.ocr.cancel(window.label(), doc);
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingScanEdit {
    preparation_id: String,
    lines: Vec<ScanLineInfo>,
}

#[tauri::command]
pub async fn scan_edit_pages(
    window: WebviewWindow,
    state: State<'_, AppState>,
    doc: u64,
    revision: u64,
) -> Result<OcrPagesResponse, CoreError> {
    require_owner(&state, window.label(), doc)?;
    blocking(&state, move |worker| {
        worker
            .scan_edit_pages(DocId(doc), revision)
            .map(|list| OcrPagesResponse { pages: list.pages })
    })
    .await
}

#[derive(Serialize)]
pub struct ScanRetry {
    preview: Vec<u8>,
    readings: Vec<ScanReading>,
}

#[derive(Serialize)]
struct ScanReading {
    method: &'static str,
    text: String,
}

#[tauri::command]
pub async fn retry_scan_line(
    window: WebviewWindow,
    state: State<'_, AppState>,
    preparation_id: String,
    line_id: u32,
) -> Result<ScanRetry, CoreError> {
    let id = preparation_id.parse().map_err(|_| CoreError::Stale)?;
    let (work, target) = state.ocr.scan_line(window.label(), id, line_id)?;
    require_owner(&state, window.label(), work.doc)?;
    require_vision(probe_vision_availability())?;
    let lane = state.ocr.lane.clone();
    let engine = state.ocr.engine.clone();
    blocking(&state, move |worker| {
        let _lane = wait_for_ocr(&lane, &work, || {})?;
        work.check()?;
        let crop = worker.scan_line_crop(DocId(work.doc), target)?;
        let crop = if crop.width() > 4000 || crop.height() > 2000 {
            image::DynamicImage::ImageRgb8(crop)
                .thumbnail(4000, 2000)
                .into_rgb8()
        } else {
            crop
        };
        let preview = image::DynamicImage::ImageRgb8(crop.clone()).thumbnail(900, 160);
        let mut encoded = std::io::Cursor::new(Vec::new());
        preview
            .write_to(&mut encoded, image::ImageFormat::Png)
            .map_err(|_| invalid("Could not prepare the recognition preview."))?;
        let gray = image::imageops::grayscale(&crop);
        let contrast = image::RgbImage::from_fn(gray.width(), gray.height(), |x, y| {
            let value = u16::from(gray.get_pixel(x, y).0[0].saturating_sub(35));
            image::Rgb([(value * 255 / 190).min(255) as u8; 3])
        });
        work.check()?;
        let read = |pixels: image::RgbImage| {
            // Leave a border so tightly cropped ascenders and descenders are visible to Vision.
            let mut padded = image::RgbImage::from_pixel(
                pixels.width() + 24,
                pixels.height() + 24,
                image::Rgb([255; 3]),
            );
            image::imageops::overlay(&mut padded, &pixels, 12, 12);
            engine
                .recognize_cancellable(&padded, &[], &OcrOptions::default(), &work.cancelled)
                .map(|lines| {
                    lines
                        .into_iter()
                        .map(|line| line.text)
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .map_err(|_| invalid("Apple Vision could not re-read the scan line."))
        };
        // The two passes are independent, so they run side by side.
        let (original, adjusted) = std::thread::scope(|scope| {
            let original = scope.spawn(|| read(crop));
            let adjusted = read(contrast);
            (original.join(), adjusted)
        });
        // A cancelled pass fails; report the cancellation, not that failure.
        work.check()?;
        let original = original.map_err(|_| CoreError::WorkerGone)?;
        let mut readings: Vec<ScanReading> = Vec::new();
        for (method, text) in [
            ("Original crop", original?),
            ("Adjusted contrast", adjusted?),
        ] {
            if !text.trim().is_empty() && !readings.iter().any(|reading| reading.text == text) {
                readings.push(ScanReading { method, text });
            }
        }
        work.check()?;
        Ok(ScanRetry {
            preview: encoded.into_inner(),
            readings,
        })
    })
    .await
}

#[tauri::command]
pub async fn reconstruct_scan_edit(
    window: WebviewWindow,
    state: State<'_, AppState>,
    preparation_id: String,
    line_id: u32,
) -> Result<Response, CoreError> {
    let id = preparation_id.parse().map_err(|_| CoreError::Stale)?;
    let (work, target) = state.ocr.scan_line(window.label(), id, line_id)?;
    require_owner(&state, window.label(), work.doc)?;
    let png = blocking(&state, move |worker| {
        let _access = crate::inpainting::read_access();
        let (helper, model) = crate::inpainting::resources(&window)?;
        worker.reconstruct_scan_line(DocId(work.doc), target, helper, model, work.cancelled)
    })
    .await?;
    Ok(Response::new(png))
}

#[tauri::command]
pub async fn prepare_scan_edit(
    window: WebviewWindow,
    state: State<'_, AppState>,
    doc: u64,
    revision: u64,
    page: u32,
    languages: Vec<String>,
    on_progress: Channel<OcrProgress>,
) -> Result<PendingScanEdit, CoreError> {
    let label = window.label();
    require_owner(&state, label, doc)?;
    require_vision(probe_vision_availability())?;
    let work = state.ocr.begin(label, doc)?;
    if let Err(error) = require_owner(&state, label, doc) {
        state.ocr.discard(label, work.id);
        return Err(error);
    }
    let lane = state.ocr.lane.clone();
    let run = work.clone();
    let recognized = state.ocr.recognized.clone();
    let engine = state.ocr.engine.clone();
    let result = blocking(&state, move |worker| {
        let _lane = wait_for_ocr(&lane, &run, || {
            let _ = on_progress.send(OcrProgress {
                stage: Stage::Waiting,
                completed: 0,
                total: 1,
                page: Some(page),
            });
        })?;
        run.check()?;
        let languages = request_languages(engine.as_ref(), languages)?;
        let doc = DocId(doc);
        let progress = |stage, completed| {
            let _ = on_progress.send(OcrProgress {
                stage,
                completed,
                total: 1,
                page: Some(page),
            });
        };
        let level = OcrRecognitionLevel::Accurate;
        // A page already read at this revision needs no rendering.
        let (source, lines) = match recognized.recall(doc.0, page, revision, &languages, level) {
            Some(lines) => (worker.scan_edit_source(doc, revision, page)?, lines),
            None => {
                progress(Stage::Rasterizing, 0);
                let (source, raster) = worker.scan_edit_raster(doc, revision, page)?;
                run.check()?;
                progress(Stage::Recognizing, 0);
                let result = engine.recognize_cancellable(
                    &raster.pixels,
                    &languages,
                    &OcrOptions::default(),
                    &run.cancelled,
                );
                run.check()?;
                let lines = result.map_err(|error| invalid(error.to_string()))?;
                recognized.remember(doc.0, page, revision, &languages, level, &lines);
                (source, lines)
            }
        };
        run.check()?;
        // Bound per-line geometry checks as well as the byte size of the recognition result.
        if lines.len() > 512 || result_bytes(&lines) > MAX_RESULTS_BYTES {
            return Err(invalid(
                "This page contains too much recognized text for scan editing.",
            ));
        }
        let targets = worker.prepare_scan_lines(doc, source, page, lines, run.cancelled.clone())?;
        run.check()?;
        progress(Stage::Prepared, 1);
        Ok(targets)
    })
    .await;
    let finish = result.and_then(|targets| {
        require_owner(&state, label, doc)?;
        let unavailable = crate::inpainting::unavailable_reason(&window);
        let lines: Vec<_> = targets
            .iter()
            .map(|target| {
                let mut line = target.info().clone();
                if line.reconstruct_background {
                    line.reason = unavailable.map(str::to_owned);
                }
                line
            })
            .collect();
        let preparation_id = if lines.is_empty() {
            state.ocr.discard(label, work.id);
            String::new()
        } else {
            state.ocr.ready(label, &work, Ready::ScanEdit(targets))?;
            work.id.to_string()
        };
        Ok(PendingScanEdit {
            preparation_id,
            lines,
        })
    });
    if finish.is_err() {
        state.ocr.discard(label, work.id);
    }
    finish
}

#[tauri::command]
pub async fn preview_scan_edit(
    window: WebviewWindow,
    state: State<'_, AppState>,
    preparation_id: String,
    line_id: u32,
    content: serde_json::Value,
    frame: Option<RectPt>,
) -> Result<LayoutPreview, CoreError> {
    let id = preparation_id.parse().map_err(|_| CoreError::Stale)?;
    let (work, target) = state.ocr.scan_line(window.label(), id, line_id)?;
    require_owner(&state, window.label(), work.doc)?;
    blocking(&state, move |worker| {
        worker.preview_scan_line(DocId(work.doc), target, content, frame)
    })
    .await
}

#[tauri::command]
pub async fn commit_scan_edit(
    window: WebviewWindow,
    state: State<'_, AppState>,
    preparation_id: String,
    line_id: u32,
    content: serde_json::Value,
    frame: Option<RectPt>,
) -> Result<TextEditOutcome, CoreError> {
    let id = preparation_id.parse().map_err(|_| CoreError::Stale)?;
    let label = window.label();
    let (work, target) = state.ocr.scan_line(label, id, line_id)?;
    require_owner(&state, label, work.doc)?;
    let result = blocking(&state, move |worker| {
        worker.commit_scan_line(DocId(work.doc), target, content, frame, work.cancelled)
    })
    .await;
    if result.is_ok()
        || matches!(
            result,
            Err(CoreError::Stale | CoreError::Cancelled | CoreError::UnknownDoc(_))
        )
    {
        state.ocr.discard(label, id);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Counts how many recognitions overlap and answers with the page's width as text.
    #[derive(Default)]
    struct CountingEngine {
        running: std::sync::atomic::AtomicUsize,
        peak: std::sync::atomic::AtomicUsize,
    }

    impl OcrEngine for CountingEngine {
        fn supported_languages(&self) -> Result<Vec<String>, ocr::OcrError> {
            Ok(vec!["en-US".into()])
        }

        fn recognize(
            &self,
            image: &image::RgbImage,
            _languages: &[String],
        ) -> Result<Vec<OcrLine>, ocr::OcrError> {
            let now = self.running.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak.fetch_max(now, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(150));
            self.running.fetch_sub(1, Ordering::SeqCst);
            let quad = ocr::OcrQuad {
                top_left: [0.1, 0.1],
                top_right: [0.9, 0.1],
                bottom_right: [0.9, 0.2],
                bottom_left: [0.1, 0.2],
            };
            Ok(vec![OcrLine {
                text: image.width().to_string(),
                confidence: 1.0,
                quad,
                words: Vec::new(),
            }])
        }
    }

    #[test]
    fn pages_are_recognized_two_at_a_time_and_kept_in_order() {
        let worker = crate::test_worker();
        let mut doc = worker.new_document(100.0, 100.0, 3).unwrap();
        for page in 0..3 {
            doc = worker
                .place_image(
                    doc.id,
                    page,
                    doc.revision,
                    pdf_core::RectPt {
                        x: 0.0,
                        y: 0.0,
                        w: 100.0,
                        h: 100.0,
                    },
                    crate::signatures::tests::tiny_png(),
                )
                .unwrap()
                .info;
        }
        let jobs = OcrJobs::default();
        let job = jobs.begin("main", doc.id.0).unwrap();
        let engine = CountingEngine::default();
        let completed = Mutex::new(Vec::new());
        let prepared = prepare(
            worker.clone(),
            &Mutex::new(()),
            &engine,
            &job,
            Request {
                revision: doc.revision,
                pages: vec![2, 0, 1],
                languages: Vec::new(),
                level: OcrRecognitionLevel::Accurate,
                max_dpi: None,
            },
            |progress| lock(&completed).push(progress.completed),
        )
        .unwrap();
        assert_eq!(engine.peak.load(Ordering::SeqCst), 2);
        let order: Vec<_> = prepared.pages.iter().map(|page| page.page).collect();
        assert_eq!(order, [2, 0, 1]);
        let completed = lock(&completed);
        assert!(completed.is_sorted(), "{completed:?}");
        worker.close(doc.id).unwrap();
    }

    #[test]
    fn the_next_pages_are_rendered_while_the_current_ones_are_recognized() {
        use std::sync::mpsc::channel;
        use std::time::{Duration, Instant};

        /// Holds every recognition until the third page has been rendered.
        struct GatedEngine(Arc<AtomicBool>);
        impl OcrEngine for GatedEngine {
            fn supported_languages(&self) -> Result<Vec<String>, ocr::OcrError> {
                Ok(Vec::new())
            }

            fn recognize(
                &self,
                _: &image::RgbImage,
                _: &[String],
            ) -> Result<Vec<OcrLine>, ocr::OcrError> {
                let started = Instant::now();
                while !self.0.load(Ordering::SeqCst) {
                    if started.elapsed() > Duration::from_secs(5) {
                        return Err(ocr::OcrError::Vision("never rendered ahead".into()));
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                Ok(Vec::new())
            }
        }

        let worker = crate::test_worker();
        let mut doc = worker.new_document(100.0, 100.0, 4).unwrap();
        for page in 0..4 {
            doc = worker
                .place_image(
                    doc.id,
                    page,
                    doc.revision,
                    pdf_core::RectPt {
                        x: 0.0,
                        y: 0.0,
                        w: 100.0,
                        h: 100.0,
                    },
                    crate::signatures::tests::tiny_png(),
                )
                .unwrap()
                .info;
        }
        let rendered = Arc::new(AtomicBool::new(false));
        let jobs = OcrJobs::default();
        let work = jobs.begin("main", doc.id.0).unwrap();
        let (completed, completions) = channel();
        prepare(
            worker,
            &Mutex::new(()),
            &GatedEngine(rendered.clone()),
            &work,
            Request {
                revision: doc.revision,
                pages: vec![0, 1, 2, 3],
                languages: Vec::new(),
                level: OcrRecognitionLevel::Accurate,
                max_dpi: None,
            },
            |progress| {
                completed.send(progress.completed).unwrap();
                if matches!(progress.stage, Stage::Rasterizing) && progress.page == Some(2) {
                    rendered.store(true, Ordering::SeqCst);
                }
            },
        )
        .unwrap();
        let completed: Vec<usize> = completions.try_iter().collect();
        assert!(completed.windows(2).all(|pair| pair[0] <= pair[1]));
        assert_eq!(completed.last(), Some(&4));
    }

    #[test]
    fn cancelling_interrupts_a_recognition_that_is_already_running() {
        use std::sync::mpsc::channel;
        use std::time::{Duration, Instant};

        struct StuckEngine(Mutex<std::sync::mpsc::Sender<()>>);
        impl OcrEngine for StuckEngine {
            fn supported_languages(&self) -> Result<Vec<String>, ocr::OcrError> {
                Ok(Vec::new())
            }

            fn recognize_cancellable(
                &self,
                _: &image::RgbImage,
                _: &[String],
                _: &OcrOptions,
                cancelled: &AtomicBool,
            ) -> Result<Vec<OcrLine>, ocr::OcrError> {
                lock(&self.0).send(()).unwrap();
                let started = Instant::now();
                while !cancelled.load(Ordering::SeqCst) {
                    assert!(
                        started.elapsed() < Duration::from_secs(5),
                        "never cancelled"
                    );
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(ocr::OcrError::Vision("recognition was cancelled".into()))
            }

            fn recognize(
                &self,
                _: &image::RgbImage,
                _: &[String],
            ) -> Result<Vec<OcrLine>, ocr::OcrError> {
                panic!("the cancellable call is the one to use");
            }
        }

        let worker = crate::test_worker();
        let doc = worker.new_document(100.0, 100.0, 1).unwrap();
        let doc = worker
            .place_image(
                doc.id,
                0,
                doc.revision,
                pdf_core::RectPt {
                    x: 0.0,
                    y: 0.0,
                    w: 100.0,
                    h: 100.0,
                },
                crate::signatures::tests::tiny_png(),
            )
            .unwrap()
            .info;
        let jobs = OcrJobs::default();
        let work = jobs.begin("main", doc.id.0).unwrap();
        let (entered, wait_for_entered) = channel();
        let revision = doc.revision;
        let call = std::thread::spawn(move || {
            prepare(
                worker,
                &Mutex::new(()),
                &StuckEngine(Mutex::new(entered)),
                &work,
                Request {
                    revision,
                    pages: vec![0],
                    languages: Vec::new(),
                    level: OcrRecognitionLevel::Accurate,
                    max_dpi: None,
                },
                |_| {},
            )
        });
        wait_for_entered
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        jobs.close_window("main");
        assert!(matches!(call.join().unwrap(), Err(CoreError::Cancelled)));
    }

    #[test]
    fn fast_results_are_not_reused_for_an_accurate_request() {
        let cache = Recognitions::default();
        cache.remember(1, 0, 1, &[], OcrRecognitionLevel::Fast, &[]);
        assert!(cache
            .recall(1, 0, 1, &[], OcrRecognitionLevel::Accurate)
            .is_none());
        assert!(cache
            .recall(1, 0, 1, &[], OcrRecognitionLevel::Fast)
            .is_some());
    }

    #[test]
    fn lines_read_at_a_capped_resolution_are_not_reused_at_full_resolution() {
        let cache = Recognitions::default();
        let capped = Quality {
            level: OcrRecognitionLevel::Accurate,
            max_dpi: Some(150),
        };
        cache.remember(1, 0, 1, &[], capped, &[]);
        assert!(cache.recall(1, 0, 1, &[], capped).is_some());
        assert!(cache
            .recall(1, 0, 1, &[], OcrRecognitionLevel::Accurate)
            .is_none());
    }

    #[test]
    fn markdown_without_vision_names_the_pages_it_could_not_read() {
        let worker = crate::test_worker();
        let doc = worker.new_document(100.0, 100.0, 2).unwrap();
        let doc = worker
            .place_image(
                doc.id,
                1,
                doc.revision,
                pdf_core::RectPt {
                    x: 0.0,
                    y: 0.0,
                    w: 100.0,
                    h: 100.0,
                },
                crate::signatures::tests::tiny_png(),
            )
            .unwrap()
            .info;
        let mut availability = probe_vision_availability();
        availability.available = false;
        availability.detail = Some("Apple Vision requires macOS 14.".into());
        let engine = CountingEngine::default();
        let jobs = OcrJobs::default();
        let work = jobs.begin("main", doc.id.0).unwrap();
        let markdown = markdown_draft(
            &worker,
            &Mutex::new(()),
            &engine,
            &work,
            availability,
            doc.revision,
            vec![0, 1],
        )
        .unwrap();
        assert!(
            markdown.ends_with(
                "> Text on scanned page(s) 2 was not recognized: Apple Vision requires macOS 14.\n"
            ),
            "{markdown:?}"
        );
        assert_eq!(engine.peak.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn unavailable_vision_is_refused_with_its_reason() {
        let mut availability = probe_vision_availability();
        availability.available = false;
        availability.detail = Some("Apple Vision requires macOS 14.".into());
        let error = require_vision(availability).unwrap_err();
        assert!(error.to_string().contains("requires macOS 14"), "{error}");
    }

    #[test]
    fn queued_recognition_reports_the_wait_and_can_cancel() {
        let jobs = OcrJobs::default();
        let work = jobs.begin("main", 1).unwrap();
        let lane = Mutex::new(());
        let _active_recognition = lock(&lane);
        let mut reported = false;
        let result = wait_for_ocr(&lane, &work, || {
            reported = true;
            jobs.cancel("main", 1);
        });
        assert!(reported);
        assert!(matches!(result, Err(CoreError::Cancelled)));
    }

    #[test]
    fn cancelled_work_cannot_replace_a_new_job() {
        let jobs = OcrJobs::default();
        let old = jobs.begin("main", 4).unwrap();
        assert!(jobs.begin("main", 4).is_err());
        jobs.cancel("main", 4);
        assert!(old.cancelled.load(Ordering::SeqCst));
        let new = jobs.begin("main", 4).unwrap();
        jobs.discard("main", old.id);
        assert!(jobs.begin("main", 4).is_err());
        assert!(!new.cancelled.load(Ordering::SeqCst));
    }

    #[test]
    fn unrelated_windows_cannot_cancel_a_document_job() {
        let jobs = OcrJobs::default();
        let job = jobs.begin("main", 4).unwrap();
        let other = jobs.begin("window-2", 8).unwrap();
        jobs.cancel("window-2", 4);
        assert!(!job.cancelled.load(Ordering::SeqCst));
        jobs.close_document(4);
        assert!(job.cancelled.load(Ordering::SeqCst));
        assert!(!other.cancelled.load(Ordering::SeqCst));
        jobs.close_window("window-2");
        assert!(other.cancelled.load(Ordering::SeqCst));
    }

    #[test]
    fn recognized_lines_are_reused_only_for_the_same_page_revision_and_languages() {
        let cache = Recognitions::default();
        let quad = ocr::OcrQuad {
            top_left: [0.0, 0.0],
            top_right: [1.0, 0.0],
            bottom_left: [0.0, 1.0],
            bottom_right: [1.0, 1.0],
        };
        let line = OcrLine {
            text: "Рахунок".into(),
            confidence: 1.0,
            quad,
            words: Vec::new(),
        };
        let auto: Vec<String> = Vec::new();
        cache.remember(
            7,
            0,
            3,
            &auto,
            OcrRecognitionLevel::Accurate,
            std::slice::from_ref(&line),
        );
        assert_eq!(
            cache
                .recall(7, 0, 3, &auto, OcrRecognitionLevel::Accurate)
                .unwrap(),
            [line]
        );
        assert!(
            cache
                .recall(7, 0, 4, &auto, OcrRecognitionLevel::Accurate)
                .is_none(),
            "a changed revision"
        );
        assert!(
            cache
                .recall(7, 1, 3, &auto, OcrRecognitionLevel::Accurate)
                .is_none(),
            "another page"
        );
        assert!(
            cache
                .recall(8, 0, 3, &auto, OcrRecognitionLevel::Accurate)
                .is_none(),
            "another document"
        );
        assert!(
            cache
                .recall(
                    7,
                    0,
                    3,
                    &["uk-UA".to_string()],
                    OcrRecognitionLevel::Accurate
                )
                .is_none(),
            "other languages"
        );
        cache.forget(7);
        assert!(
            cache
                .recall(7, 0, 3, &auto, OcrRecognitionLevel::Accurate)
                .is_none(),
            "a closed document"
        );
    }

    #[test]
    fn ocr_waits_off_worker_and_keeps_a_cancelled_job_from_preparing() {
        use std::sync::mpsc::{channel, Receiver, Sender};
        use std::time::Duration;

        struct PausingEngine {
            entered: Sender<()>,
            release: Mutex<Receiver<()>>,
        }
        impl OcrEngine for PausingEngine {
            fn supported_languages(&self) -> Result<Vec<String>, ocr::OcrError> {
                Ok(vec!["en-US".into()])
            }

            fn recognize(
                &self,
                _: &image::RgbImage,
                _: &[String],
            ) -> Result<Vec<OcrLine>, ocr::OcrError> {
                self.entered.send(()).unwrap();
                lock(&self.release)
                    .recv_timeout(Duration::from_secs(10))
                    .unwrap();
                Ok(Vec::new())
            }
        }

        let worker = crate::test_worker();
        let doc = worker.new_document(100.0, 100.0, 1).unwrap();
        let placed = worker
            .place_image(
                doc.id,
                0,
                doc.revision,
                pdf_core::RectPt {
                    x: 0.0,
                    y: 0.0,
                    w: 100.0,
                    h: 100.0,
                },
                crate::signatures::tests::tiny_png(),
            )
            .unwrap()
            .info;
        let jobs = OcrJobs::default();
        let job = jobs.begin("main", doc.id.0).unwrap();
        let (entered, wait_for_entered) = channel();
        let (release, wait_for_release) = channel();
        let background = worker.clone();
        let call = std::thread::spawn(move || {
            prepare(
                background,
                &Mutex::new(()),
                &PausingEngine {
                    entered,
                    release: Mutex::new(wait_for_release),
                },
                &job,
                Request {
                    revision: placed.revision,
                    pages: vec![0],
                    languages: vec!["en-US".into()],
                    level: OcrRecognitionLevel::Accurate,
                    max_dpi: None,
                },
                |_| {},
            )
        });
        wait_for_entered
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        assert_eq!(worker.info(doc.id).unwrap().revision, placed.revision);
        jobs.close_window("main");
        release.send(()).unwrap();
        assert!(matches!(call.join().unwrap(), Err(CoreError::Cancelled)));
        assert_eq!(worker.info(doc.id).unwrap().revision, placed.revision);
        worker.close(doc.id).unwrap();
    }
}
