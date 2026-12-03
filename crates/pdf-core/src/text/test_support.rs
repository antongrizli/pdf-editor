//! Helpers shared by this module's unit tests.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use fonts::NoSystemFonts;

use crate::DocWorker;

/// The process-wide worker: PDFium must not be initialised twice in one process.
pub(crate) fn worker() -> DocWorker {
    static WORKER: OnceLock<DocWorker> = OnceLock::new();
    WORKER
        .get_or_init(|| {
            let dir = std::env::var_os("PDFIUM_LIB_DIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/pdfium/lib")
                });
            DocWorker::spawn_with_fonts(&dir, Box::new(NoSystemFonts)).unwrap()
        })
        .clone()
}
