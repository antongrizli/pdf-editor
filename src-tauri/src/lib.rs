mod commands;
mod compress;
mod conversion;
mod drop;
mod inpainting;
mod menu;
mod ocr;
mod paths;
mod signatures;
mod state;
mod tile_protocol;
mod windows;

/// One PDFium worker per test process: PDFium cannot be bound twice.
#[cfg(test)]
pub(crate) fn test_worker() -> DocWorker {
    static WORKER: std::sync::OnceLock<DocWorker> = std::sync::OnceLock::new();
    WORKER
        .get_or_init(|| {
            let dir = std::env::var_os("PDFIUM_LIB_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../vendor/pdfium/lib")
                });
            DocWorker::spawn(&dir).expect("pdfium")
        })
        .clone()
}

use std::path::PathBuf;

use paths::PathGrants;
use pdf_core::DocWorker;
use state::AppState;
use tauri::{Manager, Runtime, WindowEvent};
use tauri_plugin_dialog::{DialogExt, MessageDialogKind};
use windows::{QuitQueue, StartupPaths, WindowDocs};

fn pdfium_lib_dir<R: Runtime>(app: &tauri::App<R>) -> Result<PathBuf, String> {
    if let Some(dir) = std::env::var_os("PDFIUM_LIB_DIR") {
        return Ok(PathBuf::from(dir));
    }
    if cfg!(debug_assertions) {
        return Ok(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../vendor/pdfium/lib"));
    }
    app.path().resource_dir().map_err(|e| e.to_string())
}

pub fn run() {
    menu::install(tauri::Builder::default())
        .plugin(tauri_plugin_dialog::init())
        .on_window_event(|window, event| match event {
            WindowEvent::DragDrop(e) => drop::on_drag_drop(window, e),
            WindowEvent::Destroyed => windows::on_destroyed(window),
            _ => {}
        })
        .register_asynchronous_uri_scheme_protocol("pdftile", |ctx, request, responder| {
            let state = ctx.app_handle().state::<AppState>();
            let worker = state.worker.clone();
            let tile_cache = state.tile_cache.clone();
            let tile_gen = state.tile_gen.clone();
            let path = request.uri().path().to_string();
            let query = request.uri().query().map(str::to_owned);
            tauri::async_runtime::spawn(async move {
                let (status, content_type, body) =
                    tauri::async_runtime::spawn_blocking(move || {
                        tile_protocol::handle_request(
                            &worker,
                            &tile_cache,
                            &tile_gen,
                            &path,
                            query.as_deref(),
                        )
                    })
                    .await
                    .unwrap_or((500, "text/plain", Vec::new()));
                responder.respond(tile_protocol::build_response(status, content_type, body));
            });
        })
        .setup(|app| {
            let spawned = pdfium_lib_dir(app)
                .and_then(|dir| DocWorker::spawn(&dir).map_err(|e| e.to_string()));
            match spawned {
                Ok(worker) => {
                    app.manage(AppState {
                        worker,
                        tile_cache: tile_protocol::TileCache::default(),
                        tile_gen: tile_protocol::TileGenRegistry::default(),
                        compress: compress::CompressJobs::default(),
                        ocr: ocr::OcrJobs::default(),
                        grants: PathGrants::default(),
                        windows: WindowDocs::default(),
                        startup: StartupPaths::default(),
                        quit: QuitQueue::default(),
                    });
                    Ok(())
                }
                Err(e) => {
                    app.dialog()
                        .message(format!("Could not start the PDF engine: {e}"))
                        .kind(MessageDialogKind::Error)
                        .title("PDF Editor")
                        .blocking_show();
                    std::process::exit(1);
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            inpainting::scan_model_installed,
            inpainting::scan_model_enabled,
            inpainting::set_scan_model_enabled,
            inpainting::install_scan_model,
            inpainting::remove_scan_model,
            ocr::ocr_pages,
            ocr::ocr_languages,
            ocr::ocr_availability,
            ocr::scan_eligibility,
            ocr::prepare_searchable,
            ocr::commit_searchable,
            ocr::cancel_searchable,
            ocr::scan_edit_pages,
            ocr::prepare_scan_edit,
            ocr::reconstruct_scan_edit,
            ocr::retry_scan_line,
            ocr::preview_scan_edit,
            ocr::commit_scan_edit,
            commands::choose_open_path,
            commands::choose_save_path,
            commands::choose_certificate_path,
            commands::sign_with_certificate,
            commands::new_document,
            commands::insert_text_block,
            commands::preview_text_box,
            commands::place_signature,
            commands::revise_signature,
            commands::get_signature_stamps,
            commands::select_text,
            commands::add_markup,
            commands::list_annotations,
            commands::place_image,
            commands::list_page_images,
            commands::list_page_objects,
            commands::revise_foreign_object,
            commands::replace_foreign_image,
            commands::revise_image,
            commands::replace_image,
            commands::form_info,
            commands::list_form_fields,
            commands::set_field_value,
            commands::add_note,
            commands::add_free_text,
            commands::add_ink,
            commands::add_shape,
            commands::update_annotation,
            commands::delete_annotation,
            commands::open_document,
            commands::close_document,
            commands::document_info,
            commands::search_document,
            commands::save_document,
            commands::save_document_as,
            commands::delete_pages,
            commands::move_pages,
            commands::rotate_pages,
            commands::insert_blank_page,
            commands::insert_pages_from_file,
            commands::extract_pages,
            commands::undo,
            commands::redo,
            commands::get_outline,
            commands::get_signature_state,
            commands::get_text_blocks,
            commands::get_text_tables,
            commands::rebuild_markdown,
            commands::print_window,
            commands::replace_unmapped_block,
            commands::edit_text_block,
            commands::preview_text_layout,
            commands::list_font_families,
            commands::open_window,
            commands::take_startup_path,
            commands::focus_window_with,
            commands::quit_cancelled,
            signatures::list_signatures,
            signatures::save_signature,
            signatures::normalize_signature_image,
            signatures::delete_signature,
            conversion::choose_conversion_path,
            conversion::prepare_markdown,
            conversion::export_conversion,
            compress::compress_preview,
            compress::cancel_compress,
            compress::close_compress_preview,
            compress::save_compressed_copy,
        ])
        .run(tauri::generate_context!())
        .expect("error while running PDF Editor");
}
