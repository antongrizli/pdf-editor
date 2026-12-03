use pdf_core::DocWorker;

use crate::compress::CompressJobs;
use crate::paths::PathGrants;
use crate::tile_protocol::{TileCache, TileGenRegistry};
use crate::windows::{QuitQueue, StartupPaths, WindowDocs};

pub struct AppState {
    pub worker: DocWorker,
    pub tile_cache: TileCache,
    pub tile_gen: TileGenRegistry,
    pub compress: CompressJobs,
    pub ocr: crate::ocr::OcrJobs,
    pub grants: PathGrants,
    pub windows: WindowDocs,
    pub startup: StartupPaths,
    pub quit: QuitQueue,
}
