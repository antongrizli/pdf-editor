//! Document ownership, startup paths, and the order of window closes during quit.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard};

use pdf_core::DocId;
use tauri::{AppHandle, Manager, Runtime, WebviewUrl, WebviewWindowBuilder};

use crate::state::AppState;

/// The number of the next window label; `main` is the first window.
static NEXT_WINDOW: AtomicU32 = AtomicU32::new(2);

pub fn canonical_or_raw(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

#[derive(Debug, PartialEq)]
pub struct WindowGone;

#[derive(Default)]
pub struct WindowDocs {
    state: Mutex<WindowDocsState>,
}

#[derive(Default)]
struct WindowDocsState {
    docs: HashMap<u64, (String, Option<PathBuf>)>,
    gone: HashSet<String>,
}

impl WindowDocs {
    pub fn record_open(
        &self,
        label: &str,
        doc: u64,
        path: Option<PathBuf>,
    ) -> Result<(), WindowGone> {
        let mut state = lock(&self.state);
        if state.gone.contains(label) {
            return Err(WindowGone);
        }
        state.docs.insert(doc, (label.to_owned(), path));
        Ok(())
    }

    pub fn record_path(&self, doc: u64, path: PathBuf) {
        if let Some((_, current_path)) = lock(&self.state).docs.get_mut(&doc) {
            *current_path = Some(path);
        }
    }

    pub fn record_close(&self, doc: u64) {
        lock(&self.state).docs.remove(&doc);
    }

    /// Mark the label gone while removing its documents so a late open is rejected.
    pub fn forget_window(&self, label: &str) -> Vec<u64> {
        let mut state = lock(&self.state);
        state.gone.insert(label.to_owned());
        let mut forgotten = Vec::new();
        state.docs.retain(|doc, (owner, _)| {
            if owner == label {
                forgotten.push(*doc);
                false
            } else {
                true
            }
        });
        forgotten
    }

    pub fn is_owned_by(&self, doc: u64, label: &str) -> bool {
        lock(&self.state)
            .docs
            .get(&doc)
            .is_some_and(|(owner, _)| owner == label)
    }

    pub fn owner_of(&self, canonical: &Path) -> Option<String> {
        lock(&self.state)
            .docs
            .values()
            .find_map(|(label, path)| (path.as_deref() == Some(canonical)).then(|| label.clone()))
    }
}

#[derive(Default)]
pub struct StartupPaths {
    paths: Mutex<HashMap<String, String>>,
}

impl StartupPaths {
    pub fn put(&self, label: &str, path: String) {
        lock(&self.paths).insert(label.to_owned(), path);
    }

    pub fn take(&self, label: &str) -> Option<String> {
        lock(&self.paths).remove(label)
    }
}

#[derive(Default)]
pub struct QuitQueue {
    order: Mutex<Option<VecDeque<String>>>,
}

impl QuitQueue {
    pub fn start(&self, order: Vec<String>) -> Option<String> {
        let first = order.first().cloned();
        *lock(&self.order) = first.as_ref().map(|_| order.into());
        first
    }

    pub fn on_destroyed(&self, label: &str) -> Option<String> {
        let mut active = lock(&self.order);
        let order = active.as_mut()?;
        let was_current = order.front().map(String::as_str) == Some(label);
        order.retain(|pending| pending != label);
        if !was_current {
            return None;
        }

        let next = order.front().cloned();
        if next.is_none() {
            *active = None;
        }
        next
    }

    pub fn cancel(&self) {
        *lock(&self.order) = None;
    }

    /// Closes the quit's windows from `next` on: `try_close` returns None for a window that is
    /// already gone (skipped), or the result of asking it to close. The first window that starts
    /// closing ends the step (its destroy continues the quit). A close that fails cancels the
    /// quit, so a later destroy of that window cannot resume a quit the user no longer sees.
    pub fn drive<E>(
        &self,
        mut next: Option<String>,
        mut try_close: impl FnMut(&str) -> Option<Result<(), E>>,
    ) {
        while let Some(label) = next {
            match try_close(&label) {
                Some(Ok(())) => return,
                Some(Err(_)) => return self.cancel(),
                None => next = self.on_destroyed(&label),
            }
        }
    }

    #[cfg(test)]
    pub fn is_quitting(&self) -> bool {
        lock(&self.order).is_some()
    }
}

pub fn window_label(n: u32) -> String {
    format!("window-{n}")
}

/// Close order for a quit: the focused window first, then the others by label.
pub fn quit_order(mut windows: Vec<(String, bool)>) -> Vec<String> {
    windows.sort_by(|(a, a_focused), (b, b_focused)| b_focused.cmp(a_focused).then(a.cmp(b)));
    windows.into_iter().map(|(label, _)| label).collect()
}

/// Opens a new app window. A granted `startup` path is stored for the window to take at load.
pub fn open_window<R: Runtime>(
    app: &AppHandle<R>,
    startup: Option<String>,
) -> tauri::Result<String> {
    let label = window_label(NEXT_WINDOW.fetch_add(1, Ordering::Relaxed));
    let state = app.state::<AppState>();
    if let Some(path) = startup {
        state.startup.put(&label, path);
    }
    let built = WebviewWindowBuilder::new(app, &label, WebviewUrl::App("index.html".into()))
        .title("PDF Editor")
        .inner_size(1200.0, 800.0)
        .min_inner_size(900.0, 400.0)
        .build();
    if let Err(e) = built {
        state.startup.take(&label);
        return Err(e);
    }
    Ok(label)
}

/// Closes a destroyed window's documents and moves an active quit on to the next window.
pub fn on_destroyed<R: Runtime>(window: &tauri::Window<R>) {
    let label = window.label();
    let state = window.state::<AppState>();
    let docs = state.windows.forget_window(label);
    state.ocr.close_window(label);
    for doc in docs {
        // Closing a source on the worker also closes its preview.
        state.compress.end(doc);
        let worker = state.worker.clone();
        tauri::async_runtime::spawn_blocking(move || {
            let _ = worker.close(DocId(doc));
        });
    }
    state.startup.take(label);
    close_next(window.app_handle(), state.quit.on_destroyed(label));
}

/// Focuses and closes the next window of a quit, skipping windows that are already gone; a
/// failed close cancels the quit.
pub fn close_next<R: Runtime>(app: &AppHandle<R>, next: Option<String>) {
    app.state::<AppState>().quit.drive(next, |label| {
        let window = app.get_webview_window(label)?;
        let _ = window.set_focus();
        Some(window.close())
    });
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_of_finds_the_window_holding_a_path() {
        let docs = WindowDocs::default();
        docs.record_open("main", 1, Some("one.pdf".into())).unwrap();
        docs.record_open("window-2", 2, Some("two.pdf".into()))
            .unwrap();

        assert_eq!(
            docs.owner_of(Path::new("two.pdf")).as_deref(),
            Some("window-2")
        );
        assert_eq!(docs.owner_of(Path::new("unknown.pdf")), None);
    }

    #[test]
    fn untitled_docs_have_no_owner_by_path() {
        let docs = WindowDocs::default();
        docs.record_open("main", 1, None).unwrap();

        assert_eq!(docs.owner_of(Path::new("untitled.pdf")), None);
    }

    #[test]
    fn record_path_follows_save_as() {
        let docs = WindowDocs::default();
        docs.record_open("main", 1, Some("one.pdf".into())).unwrap();

        docs.record_path(1, "three.pdf".into());

        assert_eq!(docs.owner_of(Path::new("one.pdf")), None);
        assert_eq!(
            docs.owner_of(Path::new("three.pdf")).as_deref(),
            Some("main")
        );
    }

    #[test]
    fn record_close_forgets_the_doc() {
        let docs = WindowDocs::default();
        docs.record_open("main", 1, Some("one.pdf".into())).unwrap();

        docs.record_close(1);

        assert_eq!(docs.owner_of(Path::new("one.pdf")), None);
        assert!(docs.forget_window("main").is_empty());
    }

    #[test]
    fn forget_window_returns_only_its_docs() {
        let docs = WindowDocs::default();
        docs.record_open("main", 1, Some("one.pdf".into())).unwrap();
        docs.record_open("window-2", 2, Some("two.pdf".into()))
            .unwrap();
        docs.record_open("main", 3, None).unwrap();

        let mut forgotten = docs.forget_window("main");
        forgotten.sort_unstable();

        assert_eq!(forgotten, [1, 3]);
        assert_eq!(docs.owner_of(Path::new("one.pdf")), None);
        assert_eq!(
            docs.owner_of(Path::new("two.pdf")).as_deref(),
            Some("window-2")
        );
    }

    #[test]
    fn record_open_after_forget_is_refused() {
        let docs = WindowDocs::default();
        docs.forget_window("window-2");

        assert_eq!(
            docs.record_open("window-2", 5, Some("five.pdf".into())),
            Err(WindowGone)
        );
        assert_eq!(docs.owner_of(Path::new("five.pdf")), None);
    }

    #[cfg(unix)]
    #[test]
    fn canonical_or_raw_resolves_symlinked_dirs() {
        use std::os::unix::fs::symlink;

        struct TestDir(PathBuf);
        impl Drop for TestDir {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        let root =
            std::env::temp_dir().join(format!("pdf-editor-window-paths-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let dir = TestDir(root);
        let target = dir.0.join("target");
        let link = dir.0.join("link");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("one.pdf"), []).unwrap();
        symlink(&target, &link).unwrap();

        assert_eq!(
            canonical_or_raw(&link.join("one.pdf")),
            fs::canonicalize(target.join("one.pdf")).unwrap()
        );
        let missing = link.join("missing.pdf");
        assert_eq!(canonical_or_raw(&missing), missing);
    }

    #[test]
    fn startup_path_is_taken_once() {
        let startup = StartupPaths::default();
        startup.put("window-2", "two.pdf".into());

        assert_eq!(startup.take("main"), None);
        assert_eq!(startup.take("window-2").as_deref(), Some("two.pdf"));
        assert_eq!(startup.take("window-2"), None);
    }

    #[test]
    fn quit_queue_closes_in_order_and_stops_on_cancel() {
        let quit = QuitQueue::default();

        assert_eq!(
            quit.start(vec!["a".into(), "b".into(), "c".into()])
                .as_deref(),
            Some("a")
        );
        assert!(quit.is_quitting());
        assert_eq!(quit.on_destroyed("a").as_deref(), Some("b"));
        quit.cancel();
        assert_eq!(quit.on_destroyed("b"), None);
        assert!(!quit.is_quitting());
    }

    #[test]
    fn quit_queue_skips_windows_closed_out_of_order() {
        let quit = QuitQueue::default();
        quit.start(vec!["a".into(), "b".into(), "c".into()]);

        assert_eq!(quit.on_destroyed("c"), None);
        assert_eq!(quit.on_destroyed("a").as_deref(), Some("b"));
        assert_eq!(quit.on_destroyed("b"), None);
        assert!(!quit.is_quitting());
    }

    #[test]
    fn quit_queue_ignores_destroys_when_not_quitting() {
        assert_eq!(QuitQueue::default().on_destroyed("a"), None);
    }

    #[test]
    fn quit_queue_start_with_no_windows_is_none() {
        let quit = QuitQueue::default();
        assert_eq!(quit.start(vec![]), None);
        assert!(!quit.is_quitting());
    }

    #[test]
    fn quit_queue_start_replaces_an_active_order() {
        let quit = QuitQueue::default();
        quit.start(vec!["a".into(), "b".into()]);

        assert_eq!(quit.start(vec!["c".into()]).as_deref(), Some("c"));
        assert_eq!(quit.on_destroyed("a"), None);
        assert_eq!(quit.on_destroyed("c"), None);
        assert!(!quit.is_quitting());
    }

    #[test]
    fn drive_cancels_the_quit_when_a_close_fails() {
        let quit = QuitQueue::default();
        let first = quit.start(vec!["a".into(), "b".into()]);
        let mut tried = Vec::new();

        quit.drive(first, |label| {
            tried.push(label.to_owned());
            Some(Err(()))
        });

        assert_eq!(tried, ["a"]);
        assert!(!quit.is_quitting());
        // A later destroy of the window cannot resume the abandoned quit.
        assert_eq!(quit.on_destroyed("a"), None);
    }

    #[test]
    fn drive_stops_at_the_first_window_that_starts_closing() {
        let quit = QuitQueue::default();
        let first = quit.start(vec!["a".into(), "b".into()]);
        let mut tried = Vec::new();

        quit.drive(first, |label| {
            tried.push(label.to_owned());
            Some(Ok::<(), ()>(()))
        });

        assert_eq!(tried, ["a"]);
        assert!(quit.is_quitting());
        assert_eq!(quit.on_destroyed("a").as_deref(), Some("b"));
    }

    #[test]
    fn drive_skips_windows_that_are_already_gone() {
        let quit = QuitQueue::default();
        let first = quit.start(vec!["a".into(), "b".into(), "c".into()]);
        let mut tried = Vec::new();

        quit.drive(first, |label| {
            tried.push(label.to_owned());
            (label == "c").then_some(Ok::<(), ()>(()))
        });

        assert_eq!(tried, ["a", "b", "c"]);
        assert!(quit.is_quitting());
        assert_eq!(quit.on_destroyed("c"), None);
        assert!(!quit.is_quitting());
    }

    #[test]
    fn quit_order_puts_focused_first() {
        let windows = vec![
            ("window-3".into(), false),
            ("main".into(), false),
            ("window-2".into(), true),
        ];
        assert_eq!(quit_order(windows), ["window-2", "main", "window-3"]);
    }

    #[test]
    fn window_labels_match_the_capability_glob() {
        let capability: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/default.json")).unwrap();
        let labels = capability["windows"].as_array().unwrap();
        assert!(labels.contains(&serde_json::json!("window-*")));
        assert_eq!(window_label(2), "window-2");
        assert!(window_label(42).starts_with("window-"));
    }

    #[test]
    fn window_label_uses_the_window_number() {
        assert_eq!(window_label(42), "window-42");
    }
}
