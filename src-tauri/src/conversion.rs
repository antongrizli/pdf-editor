use pdf_core::{ConversionFormat, CoreError, DocId};
use tauri::{AppHandle, State, WebviewWindow};
use tauri_plugin_dialog::DialogExt;

use crate::commands::{blocking, grant_picked, split_default_path};
use crate::state::AppState;

#[tauri::command]
pub async fn choose_conversion_path(
    app: AppHandle,
    format: ConversionFormat,
    default_path: Option<String>,
) -> Result<Option<String>, CoreError> {
    tauri::async_runtime::spawn_blocking(move || {
        let (label, extensions) = format.dialog_filter();
        let mut picker = app.dialog().file().add_filter(label, extensions);
        if let Some(default_path) = default_path {
            let (directory, name) = split_default_path(&default_path);
            if let Some(directory) = directory {
                picker = picker.set_directory(directory);
            }
            if let Some(name) = name {
                picker = picker.set_file_name(name);
            }
        }
        grant_picked(&app, picker.blocking_save_file())
    })
    .await
    .map_err(|_| CoreError::WorkerGone)?
}

#[tauri::command]
pub async fn prepare_markdown(
    window: WebviewWindow,
    state: State<'_, AppState>,
    doc: u64,
    revision: u64,
    pages: Vec<u32>,
) -> Result<String, CoreError> {
    crate::ocr::markdown_with_ocr(&state, window.label(), doc, revision, pages).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn export_conversion(
    window: WebviewWindow,
    state: State<'_, AppState>,
    doc: u64,
    revision: u64,
    pages: Vec<u32>,
    format: ConversionFormat,
    dest: String,
    markdown: Option<String>,
) -> Result<(), CoreError> {
    if !state.windows.is_owned_by(doc, window.label()) {
        return Err(CoreError::Cancelled);
    }
    let dest = state.grants.check(&dest)?;
    blocking(&state, move |worker| {
        worker.export_conversion(DocId(doc), revision, pages, format, dest, markdown)
    })
    .await
}
