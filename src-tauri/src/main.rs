#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Apple Vision recognizes once per process on some macOS builds, so each recognition runs in
    // a fresh copy of this executable (see `ocr::ProcessEngine`).
    if ocr::run_worker_if_requested() {
        return;
    }
    pdf_editor_app_lib::run()
}
