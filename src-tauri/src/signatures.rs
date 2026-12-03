//! The personal signature library commands. Files live in `<app data>/signatures/`; this
//! module only resolves that directory and serialises access. Signatures stay on this machine.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use pdf_core::signature_lib as lib;
use pdf_core::{CoreError, Loaded, Signature, SignatureKind};
use tauri::{AppHandle, Manager};

/// One library operation at a time: save and delete read-modify-write the index.
static LIBRARY_LOCK: Mutex<()> = Mutex::new(());

fn signatures_dir(app: &AppHandle) -> Result<PathBuf, CoreError> {
    app.path()
        .app_data_dir()
        .map(|d| d.join("signatures"))
        .map_err(|e| CoreError::Io(format!("no app data directory: {e}")))
}

async fn run<T, F>(app: AppHandle, f: F) -> Result<T, CoreError>
where
    T: Send + 'static,
    F: FnOnce(&Path) -> Result<T, CoreError> + Send + 'static,
{
    let dir = signatures_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _guard = LIBRARY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        f(&dir)
    })
    .await
    .map_err(|_| CoreError::WorkerGone)?
}

pub(crate) fn list_job(dir: &Path) -> Result<Loaded, CoreError> {
    let loaded = lib::load(dir);
    for w in &loaded.warnings {
        eprintln!("signature library: {w}");
    }
    Ok(loaded)
}

pub(crate) fn save_job(
    dir: &Path,
    name: &str,
    kind: SignatureKind,
    bytes: &[u8],
) -> Result<Signature, CoreError> {
    lib::save(dir, name, kind, bytes)
}

pub(crate) fn delete_job(dir: &Path, id: &str) -> Result<(), CoreError> {
    lib::delete(dir, id)
}

/// `{ signatures, warnings }`; a damaged entry is a warning, never a failure.
#[tauri::command]
pub async fn list_signatures(app: AppHandle) -> Result<Loaded, CoreError> {
    run(app, list_job).await
}

/// Normalises the image (PNG or JPEG bytes) and stores it under `name`.
#[tauri::command]
pub async fn save_signature(
    app: AppHandle,
    name: String,
    kind: SignatureKind,
    bytes: Vec<u8>,
) -> Result<Signature, CoreError> {
    run(app, move |dir| save_job(dir, &name, kind, &bytes)).await
}

#[tauri::command]
pub async fn delete_signature(app: AppHandle, id: String) -> Result<(), CoreError> {
    run(app, move |dir| delete_job(dir, &id)).await
}

/// Normalises an image for one-time placement without storing it in the library.
#[tauri::command]
pub async fn normalize_signature_image(bytes: Vec<u8>) -> Result<Vec<u8>, CoreError> {
    tauri::async_runtime::spawn_blocking(move || lib::normalize_image(&bytes))
        .await
        .map_err(|_| CoreError::WorkerGone)?
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An 8x4 opaque black RGBA PNG.
    pub(crate) fn tiny_png() -> Vec<u8> {
        vec![
            137, 80, 78, 71, 13, 10, 26, 10, 0, 0, 0, 13, 73, 72, 68, 82, 0, 0, 0, 8, 0, 0, 0, 4,
            8, 6, 0, 0, 0, 179, 205, 126, 240, 0, 0, 0, 17, 73, 68, 65, 84, 120, 156, 99, 96, 96,
            96, 248, 79, 0, 211, 90, 1, 0, 8, 236, 31, 225, 240, 22, 90, 133, 0, 0, 0, 0, 73, 69,
            78, 68, 174, 66, 96, 130,
        ]
    }

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pdfed-sig-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn list_save_delete_round_trip() {
        let dir = scratch("jobs");
        assert!(list_job(&dir).unwrap().signatures.is_empty());
        let s = save_job(&dir, "Me", SignatureKind::Drawn, &tiny_png()).unwrap();
        let listed = list_job(&dir).unwrap();
        assert_eq!(listed.signatures, vec![s.clone()]);
        delete_job(&dir, &s.id).unwrap();
        assert!(list_job(&dir).unwrap().signatures.is_empty());
        assert!(matches!(
            delete_job(&dir, "../x"),
            Err(CoreError::InvalidRequest(_))
        ));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saved_signature_serialises_camel_case_for_the_ui() {
        let dir = scratch("json");
        let s = save_job(&dir, "Me", SignatureKind::Typed, &tiny_png()).unwrap();
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["kind"], "typed");
        assert_eq!(v["widthPx"], 8);
        assert_eq!(v["heightPx"], 4);
        assert!(v["png"].is_array());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
