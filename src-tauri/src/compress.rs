use std::collections::HashMap;
use std::mem::{discriminant, Discriminant};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use pdf_core::{CompressPreview, CoreError, DocId, Progress, SaveOutcome, Target};
use tauri::{ipc::Channel, State, WebviewWindow};

use crate::commands::{blocking, record_owner, Job};
use crate::paths::PathGrants;
use crate::state::AppState;
use crate::windows::canonical_or_raw;

#[derive(Default)]
pub struct CompressJobs {
    state: Mutex<JobState>,
}

#[derive(Default)]
struct JobState {
    generation: u64,
    jobs: HashMap<u64, CompressJob>,
}

struct CompressJob {
    generation: u64,
    cancel: Arc<AtomicBool>,
    preview: Option<u64>,
}

impl CompressJobs {
    fn begin(&self, doc: u64) -> (u64, Arc<AtomicBool>, Option<u64>) {
        let mut state = lock(&self.state);
        state.generation += 1;
        let generation = state.generation;
        let cancel = Arc::new(AtomicBool::new(false));
        let job = CompressJob {
            generation,
            cancel: cancel.clone(),
            preview: None,
        };
        let old_preview = state.jobs.insert(doc, job).and_then(|old| {
            old.cancel.store(true, Ordering::SeqCst);
            old.preview
        });
        (generation, cancel, old_preview)
    }

    fn finish(&self, doc: u64, generation: u64, preview: u64) -> bool {
        let mut state = lock(&self.state);
        let Some(job) = state.jobs.get_mut(&doc) else {
            return false;
        };
        if job.generation != generation || job.cancel.load(Ordering::SeqCst) {
            return false;
        }
        job.preview = Some(preview);
        true
    }

    pub(crate) fn end(&self, doc: u64) -> Option<u64> {
        lock(&self.state).jobs.remove(&doc).and_then(|job| {
            job.cancel.store(true, Ordering::SeqCst);
            job.preview
        })
    }

    fn cancel(&self, doc: u64) {
        if let Some(job) = lock(&self.state).jobs.get(&doc) {
            job.cancel.store(true, Ordering::SeqCst);
        }
    }

    fn discard(&self, doc: u64, generation: u64) {
        let mut state = lock(&self.state);
        if state
            .jobs
            .get(&doc)
            .is_some_and(|job| job.generation == generation)
        {
            state.jobs.remove(&doc);
        }
    }

    fn has_preview(&self, doc: u64, preview: u64) -> bool {
        lock(&self.state).jobs.get(&doc).and_then(|job| job.preview) == Some(preview)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

fn throttle(last: &Mutex<(Instant, Option<Discriminant<Progress>>)>, progress: &Progress) -> bool {
    let mut last = lock(last);
    let stage = Some(discriminant(progress));
    let now = Instant::now();
    if last.1 == stage && now.duration_since(last.0) < Duration::from_millis(100) {
        return false;
    }
    *last = (now, stage);
    true
}

async fn close_preview(state: &State<'_, AppState>, preview: u64) -> Result<(), CoreError> {
    let result = blocking(state, move |worker| worker.close(DocId(preview))).await;
    state.windows.record_close(preview);
    match result {
        Err(CoreError::UnknownDoc(_)) => Ok(()),
        other => other,
    }
}

#[tauri::command]
pub async fn compress_preview(
    window: WebviewWindow,
    state: State<'_, AppState>,
    doc: u64,
    target: Target,
    smaller_copy: Option<bool>,
    on_progress: Channel<Progress>,
) -> Result<CompressPreview, CoreError> {
    if !state.windows.is_owned_by(doc, window.label()) {
        return Err(CoreError::Cancelled);
    }
    let (generation, cancel, old_preview) = state.compress.begin(doc);
    if let Some(preview) = old_preview {
        let _ = close_preview(&state, preview).await;
    }
    // Close may have removed the source just before this job was created.
    if !state.windows.is_owned_by(doc, window.label()) {
        state.compress.discard(doc, generation);
        return Err(CoreError::Cancelled);
    }
    let last = Mutex::new((Instant::now(), None));
    let result = blocking(&state, move |worker| {
        let update = |progress| {
            if throttle(&last, &progress) {
                let _ = on_progress.send(progress);
            }
        };
        if smaller_copy.unwrap_or(false) {
            worker.compress_smaller_copy(DocId(doc), target, &cancel, &update)
        } else {
            worker.compress(DocId(doc), target, &cancel, &update)
        }
    })
    .await;
    let mut result = match result {
        Ok(result) => result,
        Err(err) => {
            state.compress.discard(doc, generation);
            return Err(err);
        }
    };
    let preview = result.preview.id.0;
    if !state.compress.finish(doc, generation, preview) {
        state.compress.discard(doc, generation);
        let _ = close_preview(&state, preview).await;
        return Err(CoreError::Cancelled);
    }
    result.preview = match record_owner(&state, &window, result.preview, None).await {
        Ok(info) => info,
        Err(err) => {
            state.compress.discard(doc, generation);
            return Err(err);
        }
    };
    // If the job ended before ownership was recorded, remove the late registration.
    if !state.compress.has_preview(doc, preview) {
        let _ = close_preview(&state, preview).await;
        return Err(CoreError::Cancelled);
    }
    Ok(result)
}

#[tauri::command]
pub fn cancel_compress(state: State<'_, AppState>, doc: u64) {
    state.compress.cancel(doc);
}

#[tauri::command]
pub async fn close_compress_preview(state: State<'_, AppState>, doc: u64) -> Result<(), CoreError> {
    if let Some(preview) = state.compress.end(doc) {
        close_preview(&state, preview).await?;
    }
    Ok(())
}

fn save_copy_job(
    grants: &PathGrants,
    open_paths: impl Fn(&Path) -> bool,
    preview: u64,
    dest: &str,
) -> Result<Job<SaveOutcome>, CoreError> {
    let dest = grants.check(dest)?;
    if open_paths(&canonical_or_raw(&dest)) {
        return Err(CoreError::InvalidRequest(
            "Choose another name: the compressed copy can't replace an open document.".into(),
        ));
    }
    // The worker repeats the path check, including the source's path, before the atomic write.
    Ok(Box::new(move |worker| {
        worker.save_preview(DocId(preview), dest)
    }))
}

#[tauri::command]
pub async fn save_compressed_copy(
    state: State<'_, AppState>,
    doc: u64,
    preview: u64,
    dest: String,
) -> Result<SaveOutcome, CoreError> {
    let job = save_copy_job(
        &state.grants,
        |path| state.windows.owner_of(path).is_some(),
        preview,
        &dest,
    )?;
    if !state.compress.has_preview(doc, preview) {
        return Err(CoreError::Stale);
    }
    blocking(&state, job).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::Ordering::SeqCst;

    fn test_dest(tag: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "pdf-editor-compress-{tag}-{}.pdf",
            std::process::id()
        ))
    }

    #[test]
    fn begin_supersedes_and_cancels_previous() {
        let jobs = CompressJobs::default();
        let (first, cancel, _) = jobs.begin(1);
        let (second, _, _) = jobs.begin(1);
        assert!(cancel.load(SeqCst));
        assert!(!jobs.finish(1, first, 10));
        assert!(jobs.finish(1, second, 11));
        assert_eq!(jobs.begin(1).2, Some(11));
    }

    #[test]
    fn end_returns_preview_and_cancels() {
        let jobs = CompressJobs::default();
        let (first, cancel, _) = jobs.begin(1);
        assert!(jobs.finish(1, first, 10));
        assert_eq!(jobs.end(1), Some(10));
        assert!(cancel.load(SeqCst));
        assert_eq!(jobs.end(1), None);
        let (next, _, _) = jobs.begin(1);
        assert!(!jobs.finish(1, first, 12));
        assert!(jobs.finish(1, next, 13));
    }

    #[test]
    fn cancel_keeps_the_job_and_prevents_a_late_preview() {
        let jobs = CompressJobs::default();
        let (generation, cancel, _) = jobs.begin(1);
        jobs.cancel(1);
        assert!(cancel.load(SeqCst));
        assert!(!jobs.finish(1, generation, 10));
        assert_eq!(jobs.end(1), None);
    }

    #[test]
    fn preview_belongs_to_its_current_source_job() {
        let jobs = CompressJobs::default();
        let (generation, _, _) = jobs.begin(1);
        assert!(jobs.finish(1, generation, 10));
        assert!(jobs.has_preview(1, 10));
        assert!(!jobs.has_preview(2, 10));
        jobs.begin(1);
        assert!(!jobs.has_preview(1, 10));
    }

    #[test]
    fn save_copy_requires_grant() {
        let dest = test_dest("ungranted");
        assert!(matches!(
            save_copy_job(&PathGrants::default(), |_| false, 10, dest.to_str().unwrap()),
            Err(CoreError::InvalidRequest(m)) if m.contains("file dialog")
        ));
        assert!(!dest.exists());
    }

    #[test]
    fn save_copy_refuses_open_document_path() {
        let grants = PathGrants::default();
        let dest = test_dest("open");
        grants.grant(dest.clone());
        assert!(matches!(
            save_copy_job(&grants, |path| path == dest, 10, dest.to_str().unwrap()),
            Err(CoreError::InvalidRequest(m)) if m.contains("can't replace an open document")
        ));
        assert!(!dest.exists());
    }

    #[test]
    fn save_copy_writes_preview_bytes() {
        let worker = crate::test_worker();
        let source = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../crates/pdf-core/tests/fixtures/three_pages.pdf");
        let doc = worker.open(source, None).unwrap();
        let preview = worker
            .compress(
                doc.id,
                Target::Percent(10),
                &AtomicBool::new(false),
                &|_| {},
            )
            .unwrap();
        let grants = PathGrants::default();
        let dest = test_dest("preview");
        grants.grant(dest.clone());
        let outcome = save_copy_job(
            &grants,
            |_| false,
            preview.preview.id.0,
            dest.to_str().unwrap(),
        )
        .unwrap()(worker.clone())
        .unwrap();
        assert_eq!(outcome.path, dest);
        assert_eq!(
            fs::metadata(&dest).unwrap().len(),
            preview.report.bytes_after
        );
        fs::remove_file(dest).unwrap();
        worker.close(doc.id).unwrap();
    }

    #[test]
    fn progress_throttle_keeps_stage_changes() {
        let last = Mutex::new((Instant::now(), None));
        let rung = Progress::Rung {
            index: 0,
            dpi: 300,
            quality: 85,
            images_done: 0,
            images_total: 50,
        };
        let refine = Progress::Refine {
            dpi: 300,
            quality: 90,
        };
        assert!(throttle(&last, &rung));
        let forwarded = (0..49).filter(|_| throttle(&last, &rung)).count();
        assert!(forwarded <= 1);
        assert!(throttle(&last, &refine));
        let overdue = Instant::now() - Duration::from_millis(100);
        *last.lock().unwrap() = (overdue, Some(std::mem::discriminant(&refine)));
        assert!(throttle(&last, &refine));
    }
}
