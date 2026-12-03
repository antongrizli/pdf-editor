fn main() {
    if !ocr::run_worker_if_requested() {
        eprintln!("usage: ocr-worker --ocr-worker");
        std::process::exit(2);
    }
}
