//! Minimal worker host used by the process-isolation test; the app does the same in `main`.
fn main() {
    if !ocr::run_worker_if_requested() {
        eprintln!("usage: ocr_worker --ocr-worker [language...] < image.png");
        std::process::exit(2);
    }
}
