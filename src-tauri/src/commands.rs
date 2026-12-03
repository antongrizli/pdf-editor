use std::path::{Path, PathBuf};

use fonts::system_source;
use pdf_core::{
    CertificateAppearance, CoreError, DocId, DocInfo, DocWorker, LayoutPreview, OutlineItem,
    RectPt, SaveOutcome, SearchHit, SignatureState, TextBlock, TextEditOutcome, TextTable,
};
use tauri::{AppHandle, Manager, State, WebviewWindow};
use tauri_plugin_dialog::{DialogExt, FilePath};

use crate::paths::PathGrants;
use crate::state::AppState;
use crate::windows::{self, canonical_or_raw, WindowGone};

/// Runs a blocking worker call off the async runtime's threads.
pub(crate) async fn blocking<T, F>(state: &State<'_, AppState>, f: F) -> Result<T, CoreError>
where
    T: Send + 'static,
    F: FnOnce(DocWorker) -> Result<T, CoreError> + Send + 'static,
{
    let worker = state.worker.clone();
    tauri::async_runtime::spawn_blocking(move || f(worker))
        .await
        .map_err(|_| CoreError::WorkerGone)?
}

// ---- Native file dialogs (the only source of path grants) ----

fn picked_to_path(picked: FilePath) -> Result<PathBuf, CoreError> {
    picked
        .into_path()
        .map_err(|_| CoreError::InvalidRequest("the dialog returned a non-file URL".into()))
}

/// Splits a Save As default such as `/dir/name.pdf` into the dialog's directory and file name.
pub(crate) fn split_default_path(default_path: &str) -> (Option<PathBuf>, Option<String>) {
    let p = Path::new(default_path);
    let dir = p
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .map(Path::to_path_buf);
    let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
    (dir, name)
}

/// Grants the picked path and returns it as the exact string later commands must pass back.
pub(crate) fn grant_picked(
    app: &AppHandle,
    picked: Option<FilePath>,
) -> Result<Option<String>, CoreError> {
    let Some(picked) = picked else {
        return Ok(None);
    };
    let path = picked_to_path(picked)?;
    let s = path
        .to_str()
        .ok_or_else(|| CoreError::InvalidRequest("the chosen path is not valid UTF-8".into()))?
        .to_owned();
    app.state::<AppState>().grants.grant(path);
    Ok(Some(s))
}

#[tauri::command]
pub async fn choose_open_path(app: AppHandle) -> Result<Option<String>, CoreError> {
    tauri::async_runtime::spawn_blocking(move || {
        let picked = app
            .dialog()
            .file()
            .add_filter("PDF", &["pdf"])
            .blocking_pick_file();
        grant_picked(&app, picked)
    })
    .await
    .map_err(|_| CoreError::WorkerGone)?
}

#[tauri::command]
pub async fn choose_certificate_path(app: AppHandle) -> Result<Option<String>, CoreError> {
    tauri::async_runtime::spawn_blocking(move || {
        let picked = app
            .dialog()
            .file()
            .add_filter("PKCS #12 certificate", &["p12", "pfx"])
            .blocking_pick_file();
        grant_picked(&app, picked)
    })
    .await
    .map_err(|_| CoreError::WorkerGone)?
}

#[tauri::command]
pub async fn sign_with_certificate(
    state: State<'_, AppState>,
    doc: u64,
    revision: u64,
    certificate: String,
    password: String,
    appearance: Option<CertificateAppearance>,
    dest: String,
) -> Result<PathBuf, CoreError> {
    let password = zeroize::Zeroizing::new(password);
    let certificate = state.grants.check(&certificate)?;
    let dest = state.grants.check(&dest)?;
    blocking(&state, move |worker| {
        worker.sign_with_certificate(
            DocId(doc),
            revision,
            certificate,
            password,
            appearance,
            dest,
        )
    })
    .await
}

#[tauri::command]
pub async fn choose_save_path(
    app: AppHandle,
    default_path: Option<String>,
) -> Result<Option<String>, CoreError> {
    tauri::async_runtime::spawn_blocking(move || {
        let mut builder = app.dialog().file().add_filter("PDF", &["pdf"]);
        if let Some(default_path) = default_path {
            let (dir, name) = split_default_path(&default_path);
            if let Some(dir) = dir {
                builder = builder.set_directory(dir);
            }
            if let Some(name) = name {
                builder = builder.set_file_name(name);
            }
        }
        let picked = builder.blocking_save_file();
        grant_picked(&app, picked)
    })
    .await
    .map_err(|_| CoreError::WorkerGone)?
}

// ---- Grant-checked jobs: the check runs before any worker call ----

pub(crate) type Job<T> = Box<dyn FnOnce(DocWorker) -> Result<T, CoreError> + Send>;

fn open_job(
    g: &PathGrants,
    path: &str,
    password: Option<String>,
) -> Result<Job<DocInfo>, CoreError> {
    let path = g.check(path)?;
    Ok(Box::new(move |w| w.open(path, password)))
}

fn save_as_job(g: &PathGrants, doc: u64, dest: &str) -> Result<Job<SaveOutcome>, CoreError> {
    let dest = g.check(dest)?;
    Ok(Box::new(move |w| w.save_as(DocId(doc), dest)))
}

fn insert_from_file_job(
    g: &PathGrants,
    doc: u64,
    at: u32,
    source: &str,
    password: Option<String>,
) -> Result<Job<DocInfo>, CoreError> {
    let source = g.check(source)?;
    Ok(Box::new(move |w| {
        w.insert_pages_from_file(DocId(doc), at, source, password)
    }))
}

fn extract_job(
    g: &PathGrants,
    doc: u64,
    pages: Vec<u32>,
    dest: &str,
) -> Result<Job<String>, CoreError> {
    let dest = g.check(dest)?;
    Ok(Box::new(move |w| {
        w.extract_pages(DocId(doc), pages, dest)
            .map(|p| p.to_string_lossy().into_owned())
    }))
}

/// Checks an optional path against the grants; `None` needs no grant.
fn granted_opt(g: &PathGrants, path: Option<String>) -> Result<Option<String>, CoreError> {
    match path {
        Some(path) => g.check(&path).map(|_| Some(path)),
        None => Ok(None),
    }
}

/// Records which window owns a newly opened document. If that window is already gone,
/// the document is closed so it does not leak.
pub(crate) async fn record_owner(
    state: &State<'_, AppState>,
    window: &WebviewWindow,
    info: DocInfo,
    path: Option<PathBuf>,
) -> Result<DocInfo, CoreError> {
    let doc = info.id;
    match state.windows.record_open(window.label(), doc.0, path) {
        Ok(()) => Ok(info),
        Err(WindowGone) => {
            let _ = blocking(state, move |w| w.close(doc)).await;
            Err(CoreError::InvalidRequest("the window was closed".into()))
        }
    }
}

// ---- Windows ----

#[tauri::command]
pub async fn open_window(
    app: AppHandle,
    state: State<'_, AppState>,
    path: Option<String>,
) -> Result<(), CoreError> {
    let path = granted_opt(&state.grants, path)?;
    windows::open_window(&app, path)
        .map(|_| ())
        .map_err(|e| CoreError::InvalidRequest(format!("could not open a window: {e}")))
}

#[tauri::command]
pub fn take_startup_path(window: WebviewWindow, state: State<'_, AppState>) -> Option<String> {
    state.startup.take(window.label())
}

#[tauri::command]
pub fn focus_window_with(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
) -> Result<Option<String>, CoreError> {
    let path = state.grants.check(&path)?;
    let owner = state.windows.owner_of(&canonical_or_raw(&path));
    if let Some(window) = owner.as_deref().and_then(|l| app.get_webview_window(l)) {
        let _ = window.set_focus();
    }
    Ok(owner)
}

#[tauri::command]
pub fn quit_cancelled(state: State<'_, AppState>) {
    state.quit.cancel();
}

// ---- Commands ----

#[tauri::command]
pub async fn new_document(
    window: WebviewWindow,
    state: State<'_, AppState>,
    width_pt: f32,
    height_pt: f32,
    pages: u32,
) -> Result<DocInfo, CoreError> {
    let info = blocking(&state, move |w| w.new_document(width_pt, height_pt, pages)).await?;
    record_owner(&state, &window, info, None).await
}

#[tauri::command]
pub async fn insert_text_block(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    revision: u64,
    rect: RectPt,
    content: serde_json::Value,
) -> Result<TextEditOutcome, CoreError> {
    blocking(&state, move |w| {
        w.insert_text_block(DocId(doc), page, revision, rect, content)
    })
    .await
}

#[tauri::command]
pub async fn get_signature_stamps(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    revision: u64,
) -> Result<Vec<pdf_core::StampPosition>, CoreError> {
    blocking(&state, move |w| {
        w.signature_stamps(DocId(doc), page, revision)
    })
    .await
}

#[tauri::command]
pub async fn revise_signature(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    revision: u64,
    stamp: u64,
    rect: Option<RectPt>,
) -> Result<DocInfo, CoreError> {
    blocking(&state, move |w| {
        w.revise_signature(DocId(doc), page, revision, stamp, rect)
    })
    .await
}

fn place_signature_job(
    doc: u64,
    page: u32,
    revision: u64,
    rect: RectPt,
    png: Vec<u8>,
) -> Job<TextEditOutcome> {
    Box::new(move |w| w.place_signature(DocId(doc), page, revision, rect, png))
}

/// Draws a signature image (PNG bytes, sent as a plain byte array) on `page`, filling `rect`
/// (displayed points), as one undoable edit.
#[tauri::command]
pub async fn place_signature(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    revision: u64,
    rect: RectPt,
    png: Vec<u8>,
) -> Result<TextEditOutcome, CoreError> {
    blocking(&state, place_signature_job(doc, page, revision, rect, png)).await
}

fn select_text_job(
    doc: u64,
    page: u32,
    from: (f32, f32),
    to: (f32, f32),
) -> Job<pdf_core::TextSelection> {
    Box::new(move |w| w.select_text(DocId(doc), page, from, to))
}

/// The text between two displayed points on `page` and one rectangle per line.
#[tauri::command]
pub async fn select_text(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    from: (f32, f32),
    to: (f32, f32),
) -> Result<pdf_core::TextSelection, CoreError> {
    blocking(&state, select_text_job(doc, page, from, to)).await
}

fn add_markup_job(
    doc: u64,
    page: u32,
    revision: u64,
    spec: pdf_core::MarkupSpec,
) -> Job<TextEditOutcome> {
    Box::new(move |w| w.add_markup(DocId(doc), page, revision, spec))
}

/// Adds a highlight, underline or strikethrough over `spec.rects` as one undoable edit.
#[tauri::command]
pub async fn add_markup(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    revision: u64,
    spec: pdf_core::MarkupSpec,
) -> Result<TextEditOutcome, CoreError> {
    blocking(&state, add_markup_job(doc, page, revision, spec)).await
}

fn add_note_job(
    doc: u64,
    page: u32,
    revision: u64,
    spec: pdf_core::NoteSpec,
) -> Job<TextEditOutcome> {
    Box::new(move |w| w.add_note(DocId(doc), page, revision, spec))
}

/// Adds a sticky note with a linked popup as one undoable edit.
#[tauri::command]
pub async fn add_note(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    revision: u64,
    spec: pdf_core::NoteSpec,
) -> Result<TextEditOutcome, CoreError> {
    blocking(&state, add_note_job(doc, page, revision, spec)).await
}

fn add_free_text_job(
    doc: u64,
    page: u32,
    revision: u64,
    spec: pdf_core::FreeTextSpec,
) -> Job<TextEditOutcome> {
    Box::new(move |w| w.add_free_text(DocId(doc), page, revision, spec))
}

/// Adds a free-text box as one undoable edit.
#[tauri::command]
pub async fn add_free_text(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    revision: u64,
    spec: pdf_core::FreeTextSpec,
) -> Result<TextEditOutcome, CoreError> {
    blocking(&state, add_free_text_job(doc, page, revision, spec)).await
}

fn add_ink_job(
    doc: u64,
    page: u32,
    revision: u64,
    spec: pdf_core::InkSpec,
) -> Job<TextEditOutcome> {
    Box::new(move |w| w.add_ink(DocId(doc), page, revision, spec))
}

/// Adds a freehand drawing (all its strokes) as one undoable edit.
#[tauri::command]
pub async fn add_ink(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    revision: u64,
    spec: pdf_core::InkSpec,
) -> Result<TextEditOutcome, CoreError> {
    blocking(&state, add_ink_job(doc, page, revision, spec)).await
}

fn add_shape_job(
    doc: u64,
    page: u32,
    revision: u64,
    spec: pdf_core::ShapeSpec,
) -> Job<TextEditOutcome> {
    Box::new(move |w| w.add_shape(DocId(doc), page, revision, spec))
}

/// Adds a shape as one undoable edit.
#[tauri::command]
pub async fn add_shape(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    revision: u64,
    spec: pdf_core::ShapeSpec,
) -> Result<TextEditOutcome, CoreError> {
    blocking(&state, add_shape_job(doc, page, revision, spec)).await
}

fn update_annotation_job(
    doc: u64,
    page: u32,
    revision: u64,
    id: u32,
    patch: pdf_core::AnnotationPatch,
) -> Job<DocInfo> {
    Box::new(move |w| {
        w.update_annotation(DocId(doc), page, revision, id, patch)
            .map(|outcome| outcome.info)
    })
}

/// Moves, resizes, recolours or edits an annotation this editor made, as one undoable edit.
#[tauri::command]
pub async fn update_annotation(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    revision: u64,
    id: u32,
    patch: pdf_core::AnnotationPatch,
) -> Result<DocInfo, CoreError> {
    blocking(
        &state,
        update_annotation_job(doc, page, revision, id, patch),
    )
    .await
}

fn form_info_job(doc: u64) -> Job<pdf_core::FormInfo> {
    Box::new(move |w| w.form_info(DocId(doc)))
}

/// Field, widget and signature-field counts of the whole form.
#[tauri::command]
pub async fn form_info(
    state: State<'_, AppState>,
    doc: u64,
) -> Result<pdf_core::FormInfo, CoreError> {
    blocking(&state, form_info_job(doc)).await
}

fn list_form_fields_job(doc: u64, page: u32, revision: u64) -> Job<Vec<pdf_core::FormFieldInfo>> {
    Box::new(move |w| w.list_form_fields(DocId(doc), page, revision))
}

/// The form widgets on a page, in field-tree order with their tab rank.
#[tauri::command]
pub async fn list_form_fields(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    revision: u64,
) -> Result<Vec<pdf_core::FormFieldInfo>, CoreError> {
    blocking(&state, list_form_fields_job(doc, page, revision)).await
}

fn set_field_value_job(
    doc: u64,
    page: u32,
    revision: u64,
    patch: pdf_core::FieldPatch,
) -> Job<DocInfo> {
    Box::new(move |w| {
        w.set_field_value(DocId(doc), page, revision, patch)
            .map(|outcome| outcome.info)
    })
}

/// Fills a form field as one undoable edit.
#[tauri::command]
pub async fn set_field_value(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    revision: u64,
    patch: pdf_core::FieldPatch,
) -> Result<DocInfo, CoreError> {
    blocking(&state, set_field_value_job(doc, page, revision, patch)).await
}

fn place_image_job(
    doc: u64,
    page: u32,
    revision: u64,
    rect: RectPt,
    bytes: Vec<u8>,
) -> Job<TextEditOutcome> {
    Box::new(move |w| w.place_image(DocId(doc), page, revision, rect, bytes))
}

/// Draws a PNG or JPEG (sent as a plain byte array) on `page` filling `rect`, as one undoable edit.
#[tauri::command]
pub async fn place_image(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    revision: u64,
    rect: RectPt,
    bytes: Vec<u8>,
) -> Result<TextEditOutcome, CoreError> {
    blocking(&state, place_image_job(doc, page, revision, rect, bytes)).await
}

fn list_page_images_job(doc: u64, page: u32, revision: u64) -> Job<Vec<pdf_core::PageImage>> {
    Box::new(move |w| w.list_images(DocId(doc), page, revision))
}

/// The images this editor placed on a page.
#[tauri::command]
pub async fn list_page_images(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    revision: u64,
) -> Result<Vec<pdf_core::PageImage>, CoreError> {
    blocking(&state, list_page_images_job(doc, page, revision)).await
}

fn list_page_objects_job(doc: u64, page: u32, revision: u64) -> Job<Vec<pdf_core::PageObjectInfo>> {
    Box::new(move |w| w.list_page_objects(DocId(doc), page, revision))
}

/// The page image and path objects in paint order.
#[tauri::command]
pub async fn list_page_objects(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    revision: u64,
) -> Result<Vec<pdf_core::PageObjectInfo>, CoreError> {
    blocking(&state, list_page_objects_job(doc, page, revision)).await
}

fn revise_image_job(
    doc: u64,
    page: u32,
    revision: u64,
    id: String,
    rect: Option<RectPt>,
) -> Job<DocInfo> {
    Box::new(move |w| {
        w.revise_image(DocId(doc), page, revision, id, rect)
            .map(|outcome| outcome.info)
    })
}

/// Moves or resizes an added image, or deletes it when `rect` is null.
#[tauri::command]
pub async fn revise_image(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    revision: u64,
    id: String,
    rect: Option<RectPt>,
) -> Result<DocInfo, CoreError> {
    blocking(&state, revise_image_job(doc, page, revision, id, rect)).await
}

fn revise_foreign_object_job(
    doc: u64,
    page: u32,
    revision: u64,
    id: String,
    change: pdf_core::ForeignObjectChange,
) -> Job<DocInfo> {
    Box::new(move |w| {
        w.revise_foreign_object(DocId(doc), page, revision, id, change)
            .map(|outcome| outcome.info)
    })
}

/// Moves, resizes or deletes a safely isolated existing object.
#[tauri::command]
pub async fn revise_foreign_object(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    revision: u64,
    id: String,
    change: pdf_core::ForeignObjectChange,
) -> Result<DocInfo, CoreError> {
    blocking(
        &state,
        revise_foreign_object_job(doc, page, revision, id, change),
    )
    .await
}

fn replace_image_job(
    doc: u64,
    page: u32,
    revision: u64,
    id: String,
    bytes: Vec<u8>,
) -> Job<DocInfo> {
    Box::new(move |w| {
        w.replace_image(DocId(doc), page, revision, id, bytes)
            .map(|outcome| outcome.info)
    })
}

/// Swaps an added image's picture, keeping its centre and width.
#[tauri::command]
pub async fn replace_image(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    revision: u64,
    id: String,
    bytes: Vec<u8>,
) -> Result<DocInfo, CoreError> {
    blocking(&state, replace_image_job(doc, page, revision, id, bytes)).await
}

fn replace_foreign_image_job(
    doc: u64,
    page: u32,
    revision: u64,
    id: String,
    bytes: Vec<u8>,
) -> Job<DocInfo> {
    Box::new(move |w| {
        w.replace_foreign_image(DocId(doc), page, revision, id, bytes)
            .map(|outcome| outcome.info)
    })
}

/// Swaps the image drawn by a safely isolated instruction.
#[tauri::command]
pub async fn replace_foreign_image(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    revision: u64,
    id: String,
    bytes: Vec<u8>,
) -> Result<DocInfo, CoreError> {
    blocking(
        &state,
        replace_foreign_image_job(doc, page, revision, id, bytes),
    )
    .await
}

fn list_annotations_job(doc: u64, page: u32, revision: u64) -> Job<Vec<pdf_core::AnnotationInfo>> {
    Box::new(move |w| w.list_annotations(DocId(doc), page, revision))
}

/// The page's annotations that can be shown and deleted.
#[tauri::command]
pub async fn list_annotations(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    revision: u64,
) -> Result<Vec<pdf_core::AnnotationInfo>, CoreError> {
    blocking(&state, list_annotations_job(doc, page, revision)).await
}

fn delete_annotation_job(doc: u64, page: u32, revision: u64, id: u32) -> Job<DocInfo> {
    Box::new(move |w| {
        w.delete_annotation(DocId(doc), page, revision, id)
            .map(|outcome| outcome.info)
    })
}

/// Deletes annotation `id` with its popup and replies as one undoable edit.
#[tauri::command]
pub async fn delete_annotation(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    revision: u64,
    id: u32,
) -> Result<DocInfo, CoreError> {
    blocking(&state, delete_annotation_job(doc, page, revision, id)).await
}

#[tauri::command]
pub async fn preview_text_box(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    revision: u64,
    rect: RectPt,
    content: serde_json::Value,
) -> Result<LayoutPreview, CoreError> {
    blocking(&state, move |w| {
        w.preview_text_box(DocId(doc), page, revision, rect, content)
    })
    .await
}

#[tauri::command]
pub async fn open_document(
    window: WebviewWindow,
    state: State<'_, AppState>,
    path: String,
    password: Option<String>,
) -> Result<DocInfo, CoreError> {
    let job = open_job(&state.grants, &path, password)?;
    let info = blocking(&state, job).await?;
    let canonical = canonical_or_raw(Path::new(&path));
    record_owner(&state, &window, info, Some(canonical)).await
}

#[tauri::command]
pub async fn close_document(state: State<'_, AppState>, doc: u64) -> Result<(), CoreError> {
    state.windows.record_close(doc);
    state.ocr.close_document(doc);
    let _ = crate::compress::close_compress_preview(state.clone(), doc).await;
    blocking(&state, move |w| w.close(DocId(doc))).await
}

#[tauri::command]
pub async fn document_info(state: State<'_, AppState>, doc: u64) -> Result<DocInfo, CoreError> {
    blocking(&state, move |w| w.info(DocId(doc))).await
}

#[tauri::command]
pub async fn search_document(
    state: State<'_, AppState>,
    doc: u64,
    query: String,
) -> Result<Vec<SearchHit>, CoreError> {
    blocking(&state, move |w| w.search(DocId(doc), query)).await
}

#[tauri::command]
pub async fn save_document(state: State<'_, AppState>, doc: u64) -> Result<SaveOutcome, CoreError> {
    blocking(&state, move |w| w.save(DocId(doc))).await
}

#[tauri::command]
pub async fn save_document_as(
    state: State<'_, AppState>,
    doc: u64,
    dest: String,
    allow_signed_overwrite: Option<bool>,
) -> Result<SaveOutcome, CoreError> {
    let job = if allow_signed_overwrite == Some(true) {
        let path = state.grants.check(&dest)?;
        Box::new(move |w: DocWorker| w.save_as_confirmed(DocId(doc), path, true))
    } else {
        save_as_job(&state.grants, doc, &dest)?
    };
    let outcome = blocking(&state, job).await?;
    state
        .windows
        .record_path(doc, canonical_or_raw(Path::new(&dest)));
    Ok(outcome)
}

#[tauri::command]
pub async fn delete_pages(
    state: State<'_, AppState>,
    doc: u64,
    pages: Vec<u32>,
) -> Result<DocInfo, CoreError> {
    blocking(&state, move |w| w.delete_pages(DocId(doc), pages)).await
}

#[tauri::command]
pub async fn move_pages(
    state: State<'_, AppState>,
    doc: u64,
    pages: Vec<u32>,
    to: u32,
) -> Result<DocInfo, CoreError> {
    blocking(&state, move |w| w.move_pages(DocId(doc), pages, to)).await
}

#[tauri::command]
pub async fn rotate_pages(
    state: State<'_, AppState>,
    doc: u64,
    pages: Vec<u32>,
    quarter_turns: i32,
) -> Result<DocInfo, CoreError> {
    blocking(&state, move |w| {
        w.rotate_pages(DocId(doc), pages, quarter_turns)
    })
    .await
}

#[tauri::command]
pub async fn insert_blank_page(
    state: State<'_, AppState>,
    doc: u64,
    at: u32,
    width_pt: f32,
    height_pt: f32,
) -> Result<DocInfo, CoreError> {
    blocking(&state, move |w| {
        w.insert_blank_page(DocId(doc), at, width_pt, height_pt)
    })
    .await
}

#[tauri::command]
pub async fn insert_pages_from_file(
    state: State<'_, AppState>,
    doc: u64,
    at: u32,
    source: String,
    password: Option<String>,
) -> Result<DocInfo, CoreError> {
    let job = insert_from_file_job(&state.grants, doc, at, &source, password)?;
    blocking(&state, job).await
}

#[tauri::command]
pub async fn extract_pages(
    state: State<'_, AppState>,
    doc: u64,
    pages: Vec<u32>,
    dest: String,
) -> Result<String, CoreError> {
    let job = extract_job(&state.grants, doc, pages, &dest)?;
    blocking(&state, job).await
}

#[tauri::command]
pub async fn undo(state: State<'_, AppState>, doc: u64) -> Result<DocInfo, CoreError> {
    blocking(&state, move |w| w.undo(DocId(doc))).await
}

#[tauri::command]
pub async fn redo(state: State<'_, AppState>, doc: u64) -> Result<DocInfo, CoreError> {
    blocking(&state, move |w| w.redo(DocId(doc))).await
}

#[tauri::command]
pub async fn get_outline(
    state: State<'_, AppState>,
    doc: u64,
) -> Result<Vec<OutlineItem>, CoreError> {
    blocking(&state, move |w| w.outline(DocId(doc))).await
}

fn signature_state_job(doc: u64) -> Job<SignatureState> {
    Box::new(move |w| w.signature_state(DocId(doc)))
}

/// The signatures of the file the document was read from (`{ kind, signatures? }`).
#[tauri::command]
pub async fn get_signature_state(
    state: State<'_, AppState>,
    doc: u64,
) -> Result<SignatureState, CoreError> {
    blocking(&state, signature_state_job(doc)).await
}

#[tauri::command]
pub async fn replace_unmapped_block(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    block: u32,
    revision: u64,
    content: serde_json::Value,
    frame: Option<RectPt>,
) -> Result<TextEditOutcome, CoreError> {
    blocking(&state, move |worker| {
        worker.replace_unmapped_block_in(DocId(doc), page, block, revision, content, frame)
    })
    .await
}

/// Opens the native print dialog for this window's contents. The UI first shows a print-only
/// sheet of the document's pages, which is what gets printed.
#[tauri::command]
pub fn print_window(window: tauri::WebviewWindow) -> Result<(), CoreError> {
    window
        .print()
        .map_err(|error| CoreError::Io(error.to_string()))
}

#[tauri::command]
pub async fn rebuild_markdown(
    window: WebviewWindow,
    state: State<'_, AppState>,
    doc: u64,
    revision: u64,
    pages: Vec<u32>,
    markdown: String,
    replace: bool,
) -> Result<DocInfo, CoreError> {
    if !state.windows.is_owned_by(doc, window.label()) {
        return Err(CoreError::Cancelled);
    }
    let info = blocking(&state, move |worker| {
        worker.rebuild_markdown(DocId(doc), revision, pages, markdown, replace)
    })
    .await?;
    if replace {
        Ok(info)
    } else {
        record_owner(&state, &window, info, None).await
    }
}

#[tauri::command]
pub async fn get_text_tables(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
) -> Result<Vec<TextTable>, CoreError> {
    blocking(&state, move |worker| worker.text_tables(DocId(doc), page)).await
}

#[tauri::command]
pub async fn get_text_blocks(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
) -> Result<Vec<TextBlock>, CoreError> {
    blocking(&state, move |worker| worker.text_blocks(DocId(doc), page)).await
}

#[tauri::command]
pub async fn edit_text_block(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    block: u32,
    revision: u64,
    content: serde_json::Value,
    frame: Option<RectPt>,
) -> Result<TextEditOutcome, CoreError> {
    blocking(&state, move |worker| {
        worker.edit_text_block_in(DocId(doc), page, block, revision, content, frame)
    })
    .await
}

#[tauri::command]
pub async fn preview_text_layout(
    state: State<'_, AppState>,
    doc: u64,
    page: u32,
    block: u32,
    revision: u64,
    content: serde_json::Value,
    frame: Option<RectPt>,
) -> Result<LayoutPreview, CoreError> {
    blocking(&state, move |worker| {
        worker.preview_text_layout_in(DocId(doc), page, block, revision, content, frame)
    })
    .await
}

#[tauri::command]
pub async fn list_font_families() -> Result<Vec<String>, CoreError> {
    tauri::async_runtime::spawn_blocking(|| {
        let mut families = system_source().families();
        families.extend(fonts::bundled_family_names().into_iter().map(str::to_owned));
        families.sort_unstable();
        families.dedup();
        families
    })
    .await
    .map_err(|_| CoreError::WorkerGone)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::PathGrants;

    fn worker() -> DocWorker {
        crate::test_worker()
    }

    fn fixture(name: &str) -> String {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../crates/pdf-core/tests/fixtures")
            .join(name)
            .to_string_lossy()
            .into_owned()
    }

    fn refused<T>(r: Result<T, CoreError>) -> bool {
        matches!(r, Err(CoreError::InvalidRequest(m)) if m.contains("file dialog"))
    }

    fn tmp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pdf-editor-app-{tag}-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn open_window_and_focus_require_a_granted_path() {
        let g = PathGrants::default();
        assert!(refused(granted_opt(&g, Some("/etc/hosts".into()))));
        assert_eq!(granted_opt(&g, None).unwrap(), None);
        let path = fixture("three_pages.pdf");
        g.grant(PathBuf::from(&path));
        assert_eq!(granted_opt(&g, Some(path.clone())).unwrap(), Some(path));
    }

    #[test]
    fn new_document_reply_is_untitled() {
        let w = worker();
        let doc = w.new_document(612.0, 792.0, 2).unwrap();
        let value = serde_json::to_value(&doc).unwrap();
        assert!(value["path"].is_null());
        assert!(doc.title.starts_with("Untitled"));
        assert_eq!(doc.pages.len(), 2);
        w.close(doc.id).unwrap();
    }

    #[test]
    fn save_as_of_untitled_requires_grant() {
        let w = worker();
        let g = PathGrants::default();
        let doc = w.new_document(612.0, 792.0, 1).unwrap();
        let dest = tmp_dir("untitled").join("Без названия.pdf");
        std::fs::remove_file(&dest).ok();
        let dest_s = dest.to_string_lossy();
        assert!(refused(save_as_job(&g, doc.id.0, &dest_s)));
        assert!(!dest.exists());
        g.grant(dest.clone());
        let outcome = save_as_job(&g, doc.id.0, &dest_s).unwrap()(w.clone()).unwrap();
        assert!(outcome.backup.is_none());
        assert_eq!(w.info(doc.id).unwrap().path, Some(dest.clone()));
        assert!(w.save(doc.id).unwrap().backup.is_none());
        assert!(!dest.with_extension("pdf.bak").exists());
        w.close(doc.id).unwrap();
        std::fs::remove_file(dest).unwrap();
    }

    #[test]
    fn insert_text_block_command_round_trip() {
        let w = worker();
        let doc = w.new_document(612.0, 792.0, 1).unwrap();
        let rect: pdf_core::RectPt = serde_json::from_value(serde_json::json!({
            "x": 72, "y": 72, "w": 200, "h": 20
        }))
        .unwrap();
        let outcome = w
            .insert_text_block(doc.id, 0, doc.revision, rect, edited_heading())
            .unwrap();
        assert_eq!(
            serde_json::to_value(outcome).unwrap()["info"]["revision"],
            1
        );
        w.close(doc.id).unwrap();
    }

    #[test]
    fn place_signature_command_round_trip() {
        let w = worker();
        let doc = w.new_document(612.0, 792.0, 1).unwrap();
        let rect: pdf_core::RectPt = serde_json::from_value(serde_json::json!({
            "x": 72, "y": 72, "w": 120, "h": 40
        }))
        .unwrap();
        let png = crate::signatures::tests::tiny_png();
        let outcome = place_signature_job(doc.id.0, 0, doc.revision, rect, png)(w.clone()).unwrap();
        let value = serde_json::to_value(outcome).unwrap();
        assert_eq!(value["info"]["revision"], 1);
        assert_eq!(value["info"]["canUndo"], true);
        assert!(matches!(
            place_signature_job(doc.id.0, 0, doc.revision, rect, Vec::new())(w.clone()),
            Err(CoreError::Stale)
        ));
        assert!(matches!(
            place_signature_job(doc.id.0, 0, 1, rect, Vec::new())(w.clone()),
            Err(CoreError::InvalidRequest(_))
        ));
        w.close(doc.id).unwrap();
    }

    #[test]
    fn markup_commands_round_trip() {
        let w = worker();
        let doc = w.new_document(612.0, 792.0, 1).unwrap();
        let rect = RectPt {
            x: 72.0,
            y: 72.0,
            w: 300.0,
            h: 40.0,
        };
        let content = serde_json::json!({"type":"doc","content":[{"type":"paragraph","content":[{"type":"text","text":"Hello world"}]}]});
        let placed = w
            .insert_text_block(doc.id, 0, doc.revision, rect, content)
            .unwrap();
        let hit = w.search(doc.id, "Hello".into()).unwrap()[0].rects[0];
        let y = hit.y + hit.h / 2.0;

        let selection =
            select_text_job(doc.id.0, 0, (hit.x + 1.0, y), (hit.x + hit.w - 1.0, y))(w.clone())
                .unwrap();
        let value = serde_json::to_value(&selection).unwrap();
        assert_eq!(value["text"], "Hello");
        assert!(value["rects"][0]["w"].as_f64().unwrap() > 0.0);

        let spec: pdf_core::MarkupSpec = serde_json::from_value(serde_json::json!({
            "kind": "highlight", "color": [255, 235, 0], "rects": value["rects"]
        }))
        .unwrap();
        let outcome =
            add_markup_job(doc.id.0, 0, placed.info.revision, spec.clone())(w.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(&outcome).unwrap()["info"]["canUndo"],
            true
        );
        assert!(matches!(
            add_markup_job(doc.id.0, 0, placed.info.revision, spec)(w.clone()),
            Err(CoreError::Stale)
        ));

        let list = list_annotations_job(doc.id.0, 0, outcome.info.revision)(w.clone()).unwrap();
        let json = serde_json::to_value(&list).unwrap();
        assert_eq!(json[0]["subtype"], "Highlight");
        assert_eq!(json[0]["color"], serde_json::json!([255, 235, 0]));
        let id = list[0].id;
        let info =
            delete_annotation_job(doc.id.0, 0, outcome.info.revision, id)(w.clone()).unwrap();
        assert_eq!(serde_json::to_value(&info).unwrap()["canUndo"], true);
        assert!(list_annotations_job(doc.id.0, 0, info.revision)(w.clone())
            .unwrap()
            .is_empty());
        w.close(doc.id).unwrap();
    }

    #[test]
    fn shape_command_round_trip() {
        let w = worker();
        let doc = w.new_document(300.0, 300.0, 1).unwrap();
        let spec = serde_json::from_value(serde_json::json!({
            "kind": "arrow", "rect": {"x": 30, "y": 60, "w": 100, "h": 0},
            "fromTo": [[130, 60], [30, 60]], "stroke": [0, 0, 0], "width": 2
        }))
        .unwrap();
        let added = add_shape_job(doc.id.0, 0, doc.revision, spec)(w.clone())
            .unwrap()
            .info;
        let annotations = list_annotations_job(doc.id.0, 0, added.revision)(w.clone()).unwrap();
        assert_eq!(annotations[0].subtype, "Line");
        assert_eq!(annotations[0].line_width, Some(2.0));
        w.close(doc.id).unwrap();
    }

    #[test]
    fn mark_commands_round_trip() {
        let w = worker();
        let doc = w.new_document(612.0, 792.0, 1).unwrap();
        let note: pdf_core::NoteSpec = serde_json::from_value(serde_json::json!({
            "point": [200, 300], "contents": "Check", "color": [255, 235, 0]
        }))
        .unwrap();
        let free: pdf_core::FreeTextSpec = serde_json::from_value(serde_json::json!({
            "rect": { "x": 100, "y": 100, "w": 200, "h": 40 }, "contents": "Hello",
            "color": [0, 0, 0], "fontSize": 12
        }))
        .unwrap();
        let ink: pdf_core::InkSpec = serde_json::from_value(serde_json::json!({
            "strokes": [[[100, 400], [150, 420], [200, 400]]], "color": [220, 0, 0], "width": 2
        }))
        .unwrap();
        let mut revision = doc.revision;
        revision = add_note_job(doc.id.0, 0, revision, note)(w.clone())
            .unwrap()
            .info
            .revision;
        revision = add_free_text_job(doc.id.0, 0, revision, free)(w.clone())
            .unwrap()
            .info
            .revision;
        let outcome = add_ink_job(doc.id.0, 0, revision, ink)(w.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(&outcome).unwrap()["info"]["canUndo"],
            true
        );
        revision = outcome.info.revision;

        let list = list_annotations_job(doc.id.0, 0, revision)(w.clone()).unwrap();
        let json = serde_json::to_value(&list).unwrap();
        let subtypes: Vec<_> = json
            .as_array()
            .unwrap()
            .iter()
            .map(|a| a["subtype"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(subtypes, ["Text", "FreeText", "Ink"]);
        assert!(json
            .as_array()
            .unwrap()
            .iter()
            .all(|a| a["editable"] == true));

        let patch: pdf_core::AnnotationPatch =
            serde_json::from_value(serde_json::json!({ "color": [0, 0, 200] })).unwrap();
        let info =
            update_annotation_job(doc.id.0, 0, revision, list[2].id, patch.clone())(w.clone())
                .unwrap();
        assert_eq!(serde_json::to_value(&info).unwrap()["canUndo"], true);
        assert!(matches!(
            update_annotation_job(doc.id.0, 0, revision, list[2].id, patch)(w.clone()),
            Err(CoreError::Stale)
        ));
        assert!(serde_json::from_value::<pdf_core::AnnotationPatch>(
            serde_json::json!({ "bogus": 1 })
        )
        .is_err());
        w.close(doc.id).unwrap();
    }

    #[test]
    fn form_commands_round_trip() {
        let w = worker();
        let g = PathGrants::default();
        let src = fixture("form.pdf");
        g.grant(PathBuf::from(&src));
        let doc = open_job(&g, &src, None).unwrap()(w.clone()).unwrap();
        let info = form_info_job(doc.id.0)(w.clone()).unwrap();
        let json = serde_json::to_value(&info).unwrap();
        assert_eq!(
            (json["fields"].as_u64(), json["xfa"].as_bool()),
            (Some(5), Some(false))
        );

        let fields = list_form_fields_job(doc.id.0, 0, doc.revision)(w.clone()).unwrap();
        let json = serde_json::to_value(&fields).unwrap();
        let kinds: Vec<_> = json
            .as_array()
            .unwrap()
            .iter()
            .map(|f| f["kind"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(
            kinds,
            ["text", "checkbox", "radio", "radio", "combo", "list"]
        );
        assert_eq!(
            json[0]["value"],
            serde_json::json!({ "kind": "text", "text": "" })
        );

        let patch = |field: u32, value: serde_json::Value| -> pdf_core::FieldPatch {
            serde_json::from_value(serde_json::json!({ "field": field, "value": value })).unwrap()
        };
        let mut revision = doc.revision;
        for (index, value) in [
            (0, serde_json::json!({ "kind": "text", "text": "Anna" })),
            (1, serde_json::json!({ "kind": "checked", "on": true })),
            (2, serde_json::json!({ "kind": "choice", "values": ["B"] })),
            (
                4,
                serde_json::json!({ "kind": "choice", "values": ["Germany"] }),
            ),
            (5, serde_json::json!({ "kind": "choice", "values": ["g"] })),
        ] {
            let info =
                set_field_value_job(doc.id.0, 0, revision, patch(fields[index].field, value))(
                    w.clone(),
                )
                .unwrap();
            assert!(serde_json::to_value(&info).unwrap()["canUndo"]
                .as_bool()
                .unwrap());
            revision = info.revision;
        }
        let after = list_form_fields_job(doc.id.0, 0, revision)(w.clone()).unwrap();
        let json = serde_json::to_value(&after).unwrap();
        assert_eq!(json[0]["value"]["text"], "Anna");
        assert_eq!(json[1]["value"]["on"], true);
        assert_eq!(json[2]["value"]["values"], serde_json::json!(["B"]));
        assert!(matches!(
            set_field_value_job(
                doc.id.0,
                0,
                doc.revision,
                patch(
                    fields[0].field,
                    serde_json::json!({ "kind": "text", "text": "x" })
                )
            )(w.clone()),
            Err(CoreError::Stale)
        ));
        assert!(serde_json::from_value::<pdf_core::FieldPatch>(
            serde_json::json!({ "field": 1, "value": { "kind": "none" }, "bogus": 1 })
        )
        .is_err());
        w.close(doc.id).unwrap();
    }

    #[test]
    fn page_object_command_lists_owned_images_and_refuses_foreign_changes_to_them() {
        let w = worker();
        let doc = w.new_document(300.0, 300.0, 1).unwrap();
        let placed = place_image_job(
            doc.id.0,
            0,
            doc.revision,
            RectPt {
                x: 10.0,
                y: 20.0,
                w: 30.0,
                h: 40.0,
            },
            crate::signatures::tests::tiny_png(),
        )(w.clone())
        .unwrap();
        let objects = list_page_objects_job(doc.id.0, 0, placed.info.revision)(w.clone()).unwrap();
        assert_eq!(objects.len(), 1);
        assert!(objects[0].ours);
        let change = serde_json::from_value(serde_json::json!({ "kind": "delete" })).unwrap();
        assert!(revise_foreign_object_job(
            doc.id.0,
            0,
            placed.info.revision,
            objects[0].id.clone(),
            change
        )(w.clone())
        .is_err());
        w.close(doc.id).unwrap();
    }

    #[test]
    fn image_commands_round_trip() {
        let w = worker();
        let doc = w.new_document(612.0, 792.0, 1).unwrap();
        let rect: RectPt =
            serde_json::from_value(serde_json::json!({ "x": 100, "y": 100, "w": 120, "h": 60 }))
                .unwrap();
        let png = crate::signatures::tests::tiny_png();
        let placed =
            place_image_job(doc.id.0, 0, doc.revision, rect, png.clone())(w.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(&placed).unwrap()["info"]["canUndo"],
            true
        );
        assert!(matches!(
            place_image_job(doc.id.0, 0, doc.revision, rect, png.clone())(w.clone()),
            Err(CoreError::Stale)
        ));
        let list = list_page_images_job(doc.id.0, 0, placed.info.revision)(w.clone()).unwrap();
        let json = serde_json::to_value(&list).unwrap();
        assert_eq!(json[0]["id"].as_str().unwrap().len(), 16);
        assert_eq!(json[0]["rotation"], 0);
        let id = list[0].id.clone();
        let target: RectPt =
            serde_json::from_value(serde_json::json!({ "x": 300, "y": 300, "w": 60, "h": 30 }))
                .unwrap();
        let moved = revise_image_job(doc.id.0, 0, placed.info.revision, id.clone(), Some(target))(
            w.clone(),
        )
        .unwrap();
        let replaced =
            replace_image_job(doc.id.0, 0, moved.revision, id.clone(), png)(w.clone()).unwrap();
        let deleted =
            revise_image_job(doc.id.0, 0, replaced.revision, id, None)(w.clone()).unwrap();
        assert!(serde_json::to_value(&deleted).unwrap()["canUndo"]
            .as_bool()
            .unwrap());
        assert!(
            list_page_images_job(doc.id.0, 0, deleted.revision)(w.clone())
                .unwrap()
                .is_empty()
        );
        assert!(matches!(
            replace_image_job(
                doc.id.0,
                0,
                deleted.revision,
                "0000000000000000".into(),
                Vec::new()
            )(w.clone()),
            Err(CoreError::InvalidRequest(_))
        ));
        w.close(doc.id).unwrap();
    }

    #[test]
    fn signature_state_command_round_trip() {
        let w = worker();
        let g = PathGrants::default();
        let src = fixture("three_pages.pdf");
        g.grant(PathBuf::from(&src));
        let id = open_job(&g, &src, None).unwrap()(w.clone()).unwrap().id;
        let state = signature_state_job(id.0)(w.clone()).unwrap();
        assert_eq!(
            serde_json::to_value(state).unwrap(),
            serde_json::json!({ "kind": "none" })
        );
        w.close(id).unwrap();
        assert!(matches!(
            signature_state_job(id.0)(w),
            Err(CoreError::UnknownDoc(_))
        ));
    }

    #[test]
    fn open_requires_grant() {
        let g = PathGrants::default();
        let path = fixture("three_pages.pdf");
        assert!(refused(open_job(&g, &path, None)));
        assert!(refused(open_job(&g, "/etc/hosts", None)));
        g.grant(PathBuf::from(&path));
        let info = open_job(&g, &path, None).unwrap()(worker()).unwrap();
        assert_eq!(info.pages.len(), 3);
    }

    #[test]
    fn save_as_requires_grant_and_writes_nothing_when_refused() {
        let w = worker();
        let g = PathGrants::default();
        let src = fixture("three_pages.pdf");
        g.grant(PathBuf::from(&src));
        let id = open_job(&g, &src, None).unwrap()(w.clone()).unwrap().id.0;
        let dest = tmp_dir("saveas").join("copy.pdf");
        let dest_s = dest.to_string_lossy().into_owned();
        assert!(refused(save_as_job(&g, id, &dest_s)));
        assert!(!dest.exists());
        g.grant(dest.clone());
        save_as_job(&g, id, &dest_s).unwrap()(w).unwrap();
        assert!(dest.exists());
        std::fs::remove_file(&dest).ok();
    }

    #[test]
    fn insert_from_file_requires_grant_on_source() {
        let w = worker();
        let g = PathGrants::default();
        let src = fixture("three_pages.pdf");
        g.grant(PathBuf::from(&src));
        let id = open_job(&g, &src, None).unwrap()(w.clone()).unwrap().id.0;
        let other = fixture("outline.pdf");
        assert!(refused(insert_from_file_job(&g, id, 0, &other, None)));
        // A lookalike of a granted path is still refused.
        let lookalike = src.replace("/fixtures/", "/fixtures/./");
        assert!(refused(insert_from_file_job(&g, id, 0, &lookalike, None)));
        let info = insert_from_file_job(&g, id, 3, &src, None).unwrap()(w).unwrap();
        assert_eq!(info.pages.len(), 6);
    }

    #[test]
    fn extract_requires_grant_on_dest_and_writes_nothing_when_refused() {
        let w = worker();
        let g = PathGrants::default();
        let src = fixture("three_pages.pdf");
        g.grant(PathBuf::from(&src));
        let id = open_job(&g, &src, None).unwrap()(w.clone()).unwrap().id.0;
        let dest = tmp_dir("extract").join("part.pdf");
        let dest_s = dest.to_string_lossy().into_owned();
        assert!(refused(extract_job(&g, id, vec![0], &dest_s)));
        assert!(!dest.exists());
        g.grant(dest.clone());
        let out = extract_job(&g, id, vec![0], &dest_s).unwrap()(w).unwrap();
        assert_eq!(out, dest_s);
        assert!(dest.exists());
        std::fs::remove_file(&dest).ok();
    }

    #[test]
    fn picked_path_conversion() {
        assert_eq!(
            picked_to_path(FilePath::Path(PathBuf::from("/x/y.pdf"))).unwrap(),
            PathBuf::from("/x/y.pdf")
        );
        let url = FilePath::Url("https://example.com/a.pdf".parse().unwrap());
        assert!(matches!(
            picked_to_path(url),
            Err(CoreError::InvalidRequest(_))
        ));
    }

    #[test]
    fn default_path_split() {
        assert_eq!(
            split_default_path("/Users/me/Docs/a b.pdf"),
            (
                Some(PathBuf::from("/Users/me/Docs")),
                Some("a b.pdf".to_string())
            )
        );
        assert_eq!(
            split_default_path("name.pdf"),
            (None, Some("name.pdf".to_string()))
        );
        assert_eq!(split_default_path(""), (None, None));
    }

    fn edited_heading() -> serde_json::Value {
        serde_json::json!({
            "type": "doc",
            "content": [{
                "type": "paragraph",
                "content": [{ "type": "text", "text": "Quarterly Results" }]
            }]
        })
    }

    #[test]
    fn edit_text_block_command_round_trip() {
        let w = worker();
        let opened = w
            .open(PathBuf::from(fixture("text_blocks.pdf")), None)
            .unwrap();
        let block = &w.text_blocks(opened.id, 0).unwrap()[0];
        let outcome = w
            .edit_text_block(opened.id, 0, block.id, block.revision, edited_heading())
            .unwrap();
        let reply = serde_json::to_value(outcome).unwrap();
        assert_eq!(reply["info"]["revision"], opened.revision + 1);
        assert_eq!(reply["info"]["canUndo"], true);
        assert!(reply["notices"].is_array());
        assert_eq!(
            w.search(opened.id, "Quarterly Results".into())
                .unwrap()
                .len(),
            1
        );
        w.close(opened.id).unwrap();
    }

    #[test]
    fn preview_text_layout_command_does_not_bump_revision() {
        let w = worker();
        let opened = w
            .open(PathBuf::from(fixture("text_blocks.pdf")), None)
            .unwrap();
        let block = &w.text_blocks(opened.id, 0).unwrap()[0];
        let preview = w
            .preview_text_layout(opened.id, 0, block.id, block.revision, edited_heading())
            .unwrap();
        assert!(preview.rect.w > 0.0);
        let reply = serde_json::to_value(preview).unwrap();
        assert_eq!(reply["exceedsPage"], false);
        assert!(reply["overlaps"].is_array());
        let after = w.info(opened.id).unwrap();
        assert_eq!(after.revision, opened.revision);
        assert!(!after.dirty && !after.can_undo);
        w.close(opened.id).unwrap();
    }

    #[test]
    fn list_font_families_includes_bundled() {
        let families = tauri::async_runtime::block_on(list_font_families()).unwrap();
        assert!(families.windows(2).all(|pair| pair[0] < pair[1]));
        for family in [
            "Noto Sans",
            "Noto Serif",
            "Noto Sans Mono",
            "Carlito",
            "Caladea",
            "Liberation Sans",
            "Liberation Serif",
            "Liberation Mono",
            "Selawik",
        ] {
            assert!(families.iter().any(|candidate| candidate == family));
        }
    }
}
