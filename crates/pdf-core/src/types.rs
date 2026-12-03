use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct DocId(pub u64);

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageInfo {
    pub index: u32,
    /// Displayed width (rotation applied), in points.
    pub width_pt: f32,
    /// Displayed height (rotation applied), in points.
    pub height_pt: f32,
    pub rotation_deg: u16,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DocInfo {
    pub id: DocId,
    /// `None` (JSON `null`) for a new document that has not been saved yet.
    pub path: Option<PathBuf>,
    /// The file name, or `Untitled` / `Untitled {n}` for an unsaved new document.
    pub title: String,
    pub pages: Vec<PageInfo>,
    pub encrypted: bool,
    /// Bumps on every content change, including undo and redo; starts at 0.
    pub revision: u64,
    /// Per-page revision numbers; each entry equals the `revision` at which that page last changed.
    #[serde(default)]
    pub page_revisions: Vec<u64>,
    /// The content differs from what was last opened or saved.
    pub dirty: bool,
    pub can_undo: bool,
    pub can_redo: bool,
}

/// An uncompressed 8-bit RGB image returned by raw render APIs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawImage {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

impl RawImage {
    pub fn from_rgb_image(img: image::RgbImage) -> Self {
        let (width, height) = img.dimensions();
        Self {
            width,
            height,
            rgb: img.into_raw(),
        }
    }

    pub fn into_rgb_image(self) -> Option<image::RgbImage> {
        image::RgbImage::from_raw(self.width, self.height, self.rgb)
    }
}

/// A rectangle of one page rendered at `scale`. `x`, `y`, `w`, `h` are device pixels
/// in the page drawn at that scale (top-left origin, displayed orientation).
#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TileRequest {
    pub doc: DocId,
    pub page: u32,
    pub scale: f32,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// A rectangle in PDF points, top-left origin, in the page's displayed orientation.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct RectPt {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// One occurrence of a search query; several rects when it wraps across lines.
#[derive(Clone, Debug, Serialize)]
pub struct SearchHit {
    pub page: u32,
    pub rects: Vec<RectPt>,
}

/// Result of a save: where it went, the one-time backup (if made now), and whether
/// the saved bytes no longer need a password.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveOutcome {
    pub path: PathBuf,
    pub backup: Option<PathBuf>,
    pub encryption_dropped: bool,
}

/// One bookmark in the document outline.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OutlineItem {
    pub title: String,
    /// 0-based target page; `None` when it has no target or the page was deleted.
    pub page: Option<u32>,
    pub children: Vec<OutlineItem>,
}
