//! The document side of Reduce file size (M6b): the starting bytes (R13) and the read-only
//! preview documents (R15). Runs on the worker thread only; the compression itself never does.

use std::io::Read;
use std::path::Path;
use std::time::SystemTime;

use pdfium_render::prelude::*;
use serde::Serialize;

use crate::document::{open_regular_file, OpenDoc};
use crate::error::{CoreError, CoreResult};
use crate::save;
use crate::types::DocId;

/// The refusal for every edit, save, undo, redo, extract or text command on a preview (R15).
pub(crate) const PREVIEW_READ_ONLY: &str = "the compressed preview can't be edited";

/// The title a preview document reports.
pub(crate) const PREVIEW_TITLE: &str = "Compressed preview";

/// The refusal for writing a compressed copy over an open document's file (R16).
pub(crate) const REPLACES_OPEN_DOCUMENT: &str =
    "Choose another name: the compressed copy can't replace an open document.";

const UNOPENABLE: &str = "the compressed result could not be opened";

/// A file's length and modification time, recorded at open and after each save, so a file
/// changed by another app is not compressed in place of what is on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DiskStamp {
    len: u64,
    modified: SystemTime,
}

/// The stamp of the regular file at `path`; `None` when it is missing, not a regular file,
/// or its modification time is unavailable.
pub(crate) fn stamp(path: &Path) -> Option<DiskStamp> {
    DiskStamp::from_metadata(&std::fs::metadata(path).ok()?)
}

impl DiskStamp {
    pub(crate) fn from_metadata(meta: &std::fs::Metadata) -> Option<Self> {
        if !meta.is_file() {
            return None;
        }
        Some(Self {
            len: meta.len(),
            modified: meta.modified().ok()?,
        })
    }
}

/// What a preview document was made from.
pub(crate) struct PreviewOf {
    pub source: DocId,
    /// The open content and disk state when the compression started.
    pub version: SourceVersion,
    /// The exact bytes the preview shows and that `save_preview` writes.
    pub bytes: Vec<u8>,
    pub source_encrypted: bool,
}

/// Identifies the open content and disk state from which a result was generated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SourceVersion {
    revision: u64,
    save_generation: u64,
    disk: Option<DiskStamp>,
}

impl SourceVersion {
    pub(crate) fn of(open: &OpenDoc) -> Self {
        Self {
            revision: open.revision,
            save_generation: open.save_generation,
            disk: open.path.as_deref().and_then(stamp),
        }
    }
}

/// Where the starting bytes came from (R13).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SourceOrigin {
    /// The file's own bytes: nothing unsaved and the file unchanged on disk.
    File,
    /// The serialized document, because it has unsaved edits.
    UnsavedEdits,
    /// The serialized document, because it was never saved.
    NewDocument,
    /// The serialized document, because the file changed (or vanished) since it was opened
    /// or last saved.
    ChangedOnDisk,
}

/// The bytes a compression starts from, with what is needed to load them.
pub struct CompressSource {
    pub bytes: Vec<u8>,
    /// The password that opened the document, if one was needed.
    pub password: Option<String>,
    pub origin: SourceOrigin,
    /// The document revision these bytes show.
    pub revision: u64,
    pub page_count: u32,
    pub encrypted: bool,
    pub(crate) version: SourceVersion,
}

impl std::fmt::Debug for CompressSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CompressSource")
            .field("bytes", &self.bytes.len())
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field("origin", &self.origin)
            .field("revision", &self.revision)
            .field("page_count", &self.page_count)
            .field("encrypted", &self.encrypted)
            .finish()
    }
}

/// The starting bytes of `open` (R13): its file's bytes when it has a path, no unsaved
/// edits and the file still matches its stamp, else the serialized document.
pub(crate) fn compress_source(open: &OpenDoc) -> CoreResult<CompressSource> {
    let version = SourceVersion::of(open);
    let origin = match &open.path {
        None => SourceOrigin::NewDocument,
        Some(_) if open.state != open.saved_state => SourceOrigin::UnsavedEdits,
        Some(path) => match disk_bytes(path, open.disk_stamp)? {
            Some(bytes) => return Ok(source(open, bytes, SourceOrigin::File, version)),
            None => SourceOrigin::ChangedOnDisk,
        },
    };
    let bytes = save::serialize(&open.doc)?;
    check_input_size(bytes.len() as u64)?;
    Ok(source(open, bytes, origin, version))
}

fn check_input_size(len: u64) -> CoreResult<()> {
    if len > ::compress::Limits::default().max_input_bytes as u64 {
        return Err(map_compress_error(::compress::CompressError::TooLarge));
    }
    Ok(())
}

/// Check the descriptor actually read, then confirm that the path still has the same stamp.
pub(crate) fn disk_bytes(path: &Path, expected: Option<DiskStamp>) -> CoreResult<Option<Vec<u8>>> {
    let Some(expected) = expected else {
        return Ok(None);
    };
    let Ok((mut file, meta)) = open_regular_file(path) else {
        return Ok(None);
    };
    if DiskStamp::from_metadata(&meta) != Some(expected) {
        return Ok(None);
    }
    check_input_size(expected.len)?;
    let mut bytes = Vec::new();
    if (&mut file)
        .take(expected.len + 1)
        .read_to_end(&mut bytes)
        .is_err()
        || bytes.len() as u64 != expected.len
        || stamp(path) != Some(expected)
        || file
            .metadata()
            .ok()
            .as_ref()
            .and_then(DiskStamp::from_metadata)
            != Some(expected)
    {
        return Ok(None);
    }
    Ok(Some(bytes))
}

fn source(
    open: &OpenDoc,
    bytes: Vec<u8>,
    origin: SourceOrigin,
    version: SourceVersion,
) -> CompressSource {
    CompressSource {
        bytes,
        password: open.password.clone(),
        origin,
        revision: open.revision,
        page_count: open.doc.pages().len() as u32,
        encrypted: open.encrypted,
        version,
    }
}

/// Loads compressed bytes as a read-only preview of `src` (id `source`). It must open in
/// PDFium with the source's page count, and `source_revision` must still be current.
pub(crate) fn open_preview(
    pdfium: &'static Pdfium,
    source: DocId,
    src: &OpenDoc,
    source_revision: u64,
    expected: Option<SourceVersion>,
    bytes: Vec<u8>,
) -> CoreResult<OpenDoc> {
    let version = SourceVersion::of(src);
    if source_revision != src.revision || expected.is_some_and(|expected| expected != version) {
        return Err(CoreError::Stale);
    }
    let unopenable = || CoreError::InvalidPdf(UNOPENABLE.into());
    let doc = pdfium
        .load_pdf_from_byte_vec(bytes.clone(), None)
        .map_err(|_| unopenable())?;
    if doc.pages().len() != src.doc.pages().len() {
        return Err(unopenable());
    }
    let mut preview = OpenDoc::new(doc, None, false, None);
    preview.preview = Some(PreviewOf {
        source,
        version,
        bytes,
        source_encrypted: src.encrypted,
    });
    Ok(preview)
}

/// A verified read-only preview and the report for the exact bytes it displays.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CompressPreview {
    pub preview: crate::DocInfo,
    pub source_revision: u64,
    pub origin: SourceOrigin,
    pub report: ::compress::Report,
    pub target: u64,
    pub target_met: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rasterized_pages: Vec<u32>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub accessibility_tags_removed: bool,
}

impl crate::DocWorker {
    /// Snapshot the document and verify the result on the worker. Run the search on the caller.
    pub fn compress(
        &self,
        doc: DocId,
        target: ::compress::Target,
        cancel: &std::sync::atomic::AtomicBool,
        progress: &(dyn Fn(::compress::Progress) + Sync),
    ) -> CoreResult<CompressPreview> {
        self.compress_with_options(doc, target, cancel, progress, false)
    }

    /// Opt in to the page-rasterization fallback for an exact byte target.
    pub fn compress_smaller_copy(
        &self,
        doc: DocId,
        target: ::compress::Target,
        cancel: &std::sync::atomic::AtomicBool,
        progress: &(dyn Fn(::compress::Progress) + Sync),
    ) -> CoreResult<CompressPreview> {
        if !matches!(target, ::compress::Target::MaxBytes(_)) {
            return Err(CoreError::InvalidRequest(
                "Choose a maximum size for Smaller Copy.".into(),
            ));
        }
        self.compress_with_options(doc, target, cancel, progress, true)
    }

    fn compress_with_options(
        &self,
        doc: DocId,
        target: ::compress::Target,
        cancel: &std::sync::atomic::AtomicBool,
        progress: &(dyn Fn(::compress::Progress) + Sync),
        smaller_copy: bool,
    ) -> CoreResult<CompressPreview> {
        check_cancel(cancel)?;
        let deadline = std::time::Instant::now() + crate::smaller_copy::TIME_LIMIT;
        let source = self.compress_source(doc)?;
        if smaller_copy && source.bytes.len() > crate::smaller_pdf::MAX_SMALLER_SOURCE_BYTES {
            return Err(CoreError::InvalidRequest(
                "Smaller PDF copy is unavailable for files over 64 MB.".into(),
            ));
        }
        if smaller_copy {
            crate::smaller_pdf::refuse_signature_state(self.signature_state(doc)?)?;
        }
        let mut result = ::compress::search(
            &source.bytes,
            source.password.as_deref(),
            target,
            &::compress::Limits::default(),
            cancel,
            progress,
        )
        .map_err(map_compress_error)?;
        if !smaller_copy
            && matches!(
                sign::signature_state(&source.bytes, source.password.as_deref()),
                sign::SignatureState::Signed(_)
            )
            && crate::signature::clear_saved_signatures(&mut result.doc.bytes, None)?
        {
            result.doc.report.bytes_after = result.doc.bytes.len() as u64;
            result.target_met = result.doc.report.bytes_after <= result.target;
        }
        let mut rasterized_pages = Vec::new();
        let mut accessibility_tags_removed = false;
        if smaller_copy && !result.target_met && std::time::Instant::now() < deadline {
            let plan =
                crate::smaller_pdf::RasterPlan::new(&source.bytes, source.password.as_deref())?;
            if let Some(candidate) = crate::smaller_copy::search(
                &plan,
                crate::smaller_copy::SearchGoal {
                    target: result.target,
                    baseline_bytes: result.doc.bytes.len(),
                    deadline,
                },
                cancel,
                progress,
                |page, dpi| self.raster_page(doc, page, dpi, source.version),
                |bytes| self.verify_raster_candidate(doc, source.version, bytes),
            )? {
                result.target_met = candidate.bytes.len() as u64 <= result.target;
                result.doc.report.bytes_after = candidate.bytes.len() as u64;
                result.doc.report.settings =
                    ::compress::Settings::rung(candidate.dpi, candidate.quality);
                // Image statistics from the ordinary pass do not describe this replacement.
                result.doc.report.images = ::compress::ImageReport::default();
                result.doc.report.steps.clear();
                result.doc.bytes = candidate.bytes;
                rasterized_pages = candidate.pages;
                rasterized_pages.sort_unstable();
                accessibility_tags_removed = plan.tagged();
            }
        }
        check_cancel(cancel)?;
        let preview = self.open_preview_for_version(
            doc,
            source.revision,
            Some(source.version),
            result.doc.bytes,
        )?;
        if let Err(error) = check_cancel(cancel) {
            let _ = self.close(preview.id);
            return Err(error);
        }
        Ok(CompressPreview {
            preview,
            source_revision: source.revision,
            origin: source.origin,
            report: result.doc.report,
            target: result.target,
            target_met: result.target_met,
            rasterized_pages,
            accessibility_tags_removed,
        })
    }
}

/// Check the geometry of every page on the worker before replacing the best candidate.
pub(crate) fn raster_geometry_matches(
    pdfium: &'static Pdfium,
    source: &OpenDoc,
    bytes: &[u8],
) -> bool {
    let Ok(candidate) = pdfium.load_pdf_from_byte_slice(bytes, None) else {
        return false;
    };
    let original = source.doc.pages();
    let output = candidate.pages();
    if original.len() != output.len() {
        return false;
    }
    (0..output.len()).all(|index| {
        let (Ok(a), Ok(b)) = (original.get(index), output.get(index)) else {
            return false;
        };
        let near = |x: f32, y: f32| (x - y).abs() <= 0.01;
        near(a.width().value, b.width().value)
            && near(a.height().value, b.height().value)
            && matches!((a.rotation(), b.rotation()), (Ok(a), Ok(b)) if a == b)
    })
}

pub(crate) fn check_cancel(cancel: &std::sync::atomic::AtomicBool) -> CoreResult<()> {
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        Err(CoreError::Cancelled)
    } else {
        Ok(())
    }
}

fn map_compress_error(error: ::compress::CompressError) -> CoreError {
    use ::compress::CompressError;
    match error {
        CompressError::Cancelled => CoreError::Cancelled,
        CompressError::Protected => {
            CoreError::InvalidRequest("This protected PDF can't be compressed.".into())
        }
        CompressError::InvalidPdf(message) => CoreError::InvalidPdf(message),
        CompressError::TooLarge => {
            CoreError::InvalidRequest("This file is too large to compress.".into())
        }
        CompressError::InvalidTarget(message) => CoreError::InvalidRequest(message),
        CompressError::Io(message) => CoreError::Io(message),
    }
}
