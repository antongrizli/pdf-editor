//! Opening documents and describing them. Runs on the worker thread only.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use pdfium_render::prelude::*;

use crate::compress::{DiskStamp, PreviewOf, PREVIEW_TITLE};
use crate::error::{CoreError, CoreResult};
use crate::history::{UndoStack, DEFAULT_UNDO_BUDGET_BYTES};
use crate::pages::{check_page_size, MAX_NEW_DOCUMENT_PAGES};
use crate::save::serialize;
use crate::types::{DocId, DocInfo, PageInfo};

const PAGE_HANDLE_CACHE_CAP: usize = 16;

/// Bounded LRU cache of open `PdfPage` handles on one `OpenDoc`.
/// Must always be cleared before any `doc` replacement, structural op, mutation, or non-render
/// `FPDF_LoadPage` access (to prevent `pdfium-render` `PAGE_INDEX_CACHE` collisions).
#[derive(Default)]
pub(crate) struct PageHandleCache {
    entries: VecDeque<(u32, PdfPage<'static>)>,
}

impl PageHandleCache {
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Estimated memory that source snapshots may keep across all open documents (see
/// [`trim_source_caches`]). A document whose own snapshot is larger is still edited; its
/// snapshot is just rebuilt for each command instead of being kept warm.
pub(crate) const SOURCE_CACHE_BUDGET_BYTES: usize = 512 << 20;

/// Orders snapshot uses across documents, for least-recently-used eviction.
static SOURCE_USE: AtomicU64 = AtomicU64::new(0);

/// The document as lopdf sees it at one revision, for source-level text work.
pub(crate) struct SourceCache {
    pub revision: u64,
    /// `serialize(&doc)` at `revision`; also the undo snapshot of an edit made from it.
    pub bytes: Vec<u8>,
    pub doc: lopdf::Document,
    /// When this snapshot was last built or reused, from [`SOURCE_USE`].
    pub last_used: u64,
}

impl SourceCache {
    /// The serialized bytes plus the parsed document, which keeps every object (streams still
    /// encoded) and so is estimated at the same size again.
    pub(crate) fn estimated_bytes(&self) -> usize {
        self.bytes.len().saturating_mul(2)
    }
}

/// Keeps the most recently used snapshots whose estimated sizes fit in `budget` together and
/// drops the rest. A snapshot larger than the whole budget is always dropped. Edits made
/// from a snapshot deep-clone its parsed document while they run; that copy is transient.
pub(crate) fn trim_source_caches<'a>(
    caches: impl IntoIterator<Item = &'a mut Option<SourceCache>>,
    budget: usize,
) {
    let mut cached: Vec<_> = caches.into_iter().filter(|cache| cache.is_some()).collect();
    cached.sort_by_key(|cache| std::cmp::Reverse(cache.as_ref().map_or(0, |c| c.last_used)));
    let mut kept = 0usize;
    for cache in cached {
        let size = cache.as_ref().map_or(0, SourceCache::estimated_bytes);
        if kept.saturating_add(size) > budget {
            *cache = None;
        } else {
            kept += size;
        }
    }
}

pub(crate) struct OpenDoc {
    /// The file the document was opened from or last saved to; `None` until a new
    /// document is first saved.
    pub path: Option<PathBuf>,
    /// The number in `Untitled {n}` given to a new document; `None` for opened files.
    pub untitled: Option<u32>,
    /// Whether a plain Save makes the one-time `<file>.bak`: only for documents opened
    /// from a file, since a new document has no original to protect.
    pub backup_on_save: bool,
    /// Cached `PdfPage` handles for fast rendering; MUST be declared before `doc` so cached
    /// pages drop before `FPDF_CloseDocument`.
    pub(crate) page_cache: PageHandleCache,
    pub doc: PdfDocument<'static>,
    pub encrypted: bool,
    /// The password that opened the file, reused when reloading snapshots.
    pub password: Option<String>,
    pub history: UndoStack,
    pub stamp_session: String,
    /// Prevents undo snapshots carrying an old signature into a derivative save.
    pub clear_signatures_on_save: bool,
    /// Opaque id of the current content; equal ids mean equal content.
    pub state: u64,
    /// Next unused state id, handed out by each new edit.
    pub next_state: u64,
    /// State id of the content last opened or saved.
    pub saved_state: u64,
    /// Bumps on every content change (edit, undo, redo).
    pub revision: u64,
    /// Per-page revision numbers; entries equal the `revision` at which each page last changed.
    pub page_revisions: Vec<u64>,
    /// The lopdf view of the current revision, built on demand by [`OpenDoc::source`].
    pub source_cache: Option<SourceCache>,
    /// How many times the lopdf source snapshot was built for this document.
    pub source_builds: u64,
    /// `path`'s length and modification time when the document was opened from it or last
    /// saved to it; `None` without a path or when they could not be read.
    pub disk_stamp: Option<DiskStamp>,
    /// Advances on every successful save, even when the content revision is unchanged.
    pub save_generation: u64,
    /// `Some` for a read-only compressed preview (R15); `None` for every ordinary document.
    pub preview: Option<PreviewOf>,
    #[cfg(feature = "test-hooks")]
    pub text_edit_hooks: crate::text::hooks::TextEditHooks,
}

fn is_password_error(e: &PdfiumError) -> bool {
    matches!(
        e,
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError)
    )
}

fn map_load_error(e: PdfiumError) -> CoreError {
    match e {
        PdfiumError::IoError(io) => CoreError::Io(io.to_string()),
        PdfiumError::PdfiumLibraryInternalError(
            kind @ (PdfiumInternalError::FormatError
            | PdfiumInternalError::FileError
            | PdfiumInternalError::SecurityError
            | PdfiumInternalError::PageError),
        ) => CoreError::InvalidPdf(format!("{kind:?}")),
        other => CoreError::Pdfium(format!("{other:?}")),
    }
}

fn map_reload_error(e: PdfiumError) -> CoreError {
    if is_password_error(&e) {
        CoreError::WrongPassword
    } else {
        map_load_error(e)
    }
}

/// True unless the document is positively known to be unencrypted. AES-256
/// (R5/R6) yields `Err(UnknownPdfSecurityHandlerRevision)`, which counts as protected.
pub(crate) fn is_protected(doc: &PdfDocument) -> bool {
    !matches!(
        doc.permissions().security_handler_revision(),
        Ok(PdfSecurityHandlerRevision::Unprotected)
    )
}

pub(crate) fn open_document(
    pdfium: &'static Pdfium,
    path: &Path,
    password: Option<&str>,
) -> CoreResult<OpenDoc> {
    // Give PDFium the checked descriptor so it never reopens a path after validation.
    let (file, meta) = open_regular_file(path)?;
    let disk_stamp = DiskStamp::from_metadata(&meta);
    let retry = password
        .map(|_| file.try_clone())
        .transpose()
        .map_err(|e| io_error(path, e))?;

    // Try without a password first to learn whether one is needed.
    let (doc, needed_password) = match pdfium.load_pdf_from_reader(file, None) {
        Ok(doc) => (doc, false),
        Err(e) if is_password_error(&e) => match password {
            None => return Err(CoreError::PasswordRequired),
            Some(pw) => match pdfium
                .load_pdf_from_reader(retry.expect("password retry descriptor"), Some(pw))
            {
                Ok(doc) => (doc, true),
                Err(e) if is_password_error(&e) => return Err(CoreError::WrongPassword),
                Err(e) => return Err(map_load_error(e)),
            },
        },
        Err(e) => return Err(map_load_error(e)),
    };

    let encrypted = needed_password || is_protected(&doc);
    let password = if needed_password {
        password.map(str::to_owned)
    } else {
        None
    };
    let mut opened = OpenDoc::new(doc, Some(path.to_path_buf()), encrypted, password);
    opened.disk_stamp = disk_stamp;
    Ok(opened)
}

fn io_error(path: &Path, e: impl std::fmt::Display) -> CoreError {
    CoreError::Io(format!("{}: {e}", path.display()))
}

fn not_regular(path: &Path) -> CoreError {
    io_error(path, "not a regular file")
}

/// Refuses a path that is not a regular file (a FIFO, a directory, a device).
fn check_regular_file(path: &Path) -> CoreResult<()> {
    let meta = std::fs::metadata(path).map_err(|e| io_error(path, e))?;
    if !meta.is_file() {
        return Err(not_regular(path));
    }
    Ok(())
}

/// Validate before opening and check the descriptor again before handing it to a reader.
pub(crate) fn open_regular_file(path: &Path) -> CoreResult<(std::fs::File, std::fs::Metadata)> {
    check_regular_file(path)?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|e| io_error(path, e))?;
    let meta = file.metadata().map_err(|e| io_error(path, e))?;
    if !meta.is_file() {
        return Err(not_regular(path));
    }
    Ok((file, meta))
}

/// A new in-memory document of `pages` blank, unrotated pages of the given size. All input
/// is validated before anything is created.
pub(crate) fn new_document(
    pdfium: &'static Pdfium,
    width_pt: f32,
    height_pt: f32,
    pages: u32,
) -> CoreResult<OpenDoc> {
    check_page_size(width_pt, height_pt)?;
    if !(1..=MAX_NEW_DOCUMENT_PAGES).contains(&pages) {
        return Err(CoreError::InvalidRequest("page count out of range".into()));
    }
    let pdfium_err = |e: PdfiumError| CoreError::Pdfium(format!("{e:?}"));
    let mut doc = pdfium.create_new_pdf().map_err(pdfium_err)?;
    let size = PdfPagePaperSize::new_custom(PdfPoints::new(width_pt), PdfPoints::new(height_pt));
    for _ in 0..pages {
        doc.pages_mut()
            .create_page_at_end(size)
            .map_err(pdfium_err)?;
    }
    Ok(OpenDoc::new(doc, None, false, None))
}

impl OpenDoc {
    /// A document with fresh history: clean at state 0, revision 0. A plain Save makes a
    /// backup only when the document came from a file.
    pub(crate) fn new(
        doc: PdfDocument<'static>,
        path: Option<PathBuf>,
        encrypted: bool,
        password: Option<String>,
    ) -> OpenDoc {
        let page_count = doc.pages().len() as usize;
        OpenDoc {
            backup_on_save: path.is_some(),
            path,
            untitled: None,
            page_cache: PageHandleCache::default(),
            doc,
            encrypted,
            password,
            history: UndoStack::new(DEFAULT_UNDO_BUDGET_BYTES),
            stamp_session: crate::signature_lib::new_id(),
            clear_signatures_on_save: false,
            state: 0,
            next_state: 1,
            saved_state: 0,
            revision: 0,
            page_revisions: vec![0; page_count],
            source_cache: None,
            source_builds: 0,
            disk_stamp: None,
            save_generation: 0,
            preview: None,
            #[cfg(feature = "test-hooks")]
            text_edit_hooks: Default::default(),
        }
    }

    /// Drops all cached `PdfPage` handles. Must be called before any `doc` replacement,
    /// mutation, structural operation, or non-render `FPDF_LoadPage` call.
    pub(crate) fn invalidate_page_cache(&mut self) {
        self.page_cache.clear();
    }

    /// Returns a cached `PdfPage` handle for rendering, loading and inserting it into the
    /// bounded LRU on miss. Caller must ensure `invalidate_page_cache()` runs before any
    /// non-render access or mutation.
    pub(crate) fn get_or_load_page(&mut self, page: u32) -> CoreResult<&PdfPage<'static>> {
        if let Some(pos) = self.page_cache.entries.iter().position(|(p, _)| *p == page) {
            if pos + 1 != self.page_cache.entries.len() {
                if let Some(entry) = self.page_cache.entries.remove(pos) {
                    self.page_cache.entries.push_back(entry);
                }
            }
            return Ok(&self.page_cache.entries.back().expect("entry present").1);
        }

        let pages = self.doc.pages();
        let count = pages.len() as u32;
        if page >= count {
            return Err(CoreError::PageOutOfRange { page, count });
        }
        let loaded = pages
            .get(page as PdfPageIndex)
            .map_err(|e| CoreError::Pdfium(format!("{e:?}")))?;
        // SAFETY: `page_cache` is declared before `doc` in `OpenDoc` so cached handles always
        // drop before `FPDF_CloseDocument`; `OpenDoc` never leaves the single worker thread;
        // `invalidate_page_cache()` clears all cached handles before any doc replacement,
        // mutation, structural op, or non-render page load; `PdfPage<'a>` holds only
        // `PhantomData<&'a FPDF_PAGE>`.
        let static_page: PdfPage<'static> = unsafe { std::mem::transmute(loaded) };
        if self.page_cache.entries.len() >= PAGE_HANDLE_CACHE_CAP {
            self.page_cache.entries.pop_front();
        }
        self.page_cache.entries.push_back((page, static_page));
        Ok(&self.page_cache.entries.back().expect("just pushed").1)
    }

    pub(crate) fn sync_all_page_revisions(&mut self) {
        let count = self.doc.pages().len() as usize;
        self.page_revisions.clear();
        self.page_revisions.resize(count, self.revision);
    }

    pub(crate) fn bump_page_revisions(&mut self, pages: &[u32]) {
        let count = self.doc.pages().len() as usize;
        if self.page_revisions.len() != count {
            self.sync_all_page_revisions();
            return;
        }
        for &p in pages {
            if let Some(rev) = self.page_revisions.get_mut(p as usize) {
                *rev = self.revision;
            }
        }
    }

    pub(crate) fn page_revision(&self, page: u32) -> u64 {
        self.page_revisions
            .get(page as usize)
            .copied()
            .unwrap_or(self.revision)
    }

    /// `Compressed preview` for a preview, else the file name, else `Untitled` (number 1) or `Untitled {n}`.
    pub(crate) fn title(&self) -> String {
        if self.preview.is_some() {
            return PREVIEW_TITLE.to_owned();
        }
        match (&self.path, self.untitled) {
            (Some(path), _) => path.file_name().map_or_else(
                || path.display().to_string(),
                |name| name.to_string_lossy().into_owned(),
            ),
            (None, None | Some(1)) => "Untitled".to_owned(),
            (None, Some(n)) => format!("Untitled {n}"),
        }
    }

    /// The lopdf view of the current revision. It is rebuilt only when the revision changed.
    pub(crate) fn source(&mut self) -> CoreResult<&SourceCache> {
        self.invalidate_page_cache();
        let refused = |message: &str| CoreError::InvalidRequest(message.into());
        if self
            .source_cache
            .as_ref()
            .is_none_or(|cache| cache.revision != self.revision)
        {
            self.source_cache = None;
            let bytes = serialize(&self.doc)?;
            let protected_refusal = || refused("Text in this protected PDF can't be edited");
            let doc = if self.encrypted {
                let password = self.password.as_deref().unwrap_or_default();
                let options = lopdf::LoadOptions::with_password(password);
                lopdf::Document::load_mem_with_options(&bytes, options)
                    .map_err(|_| protected_refusal())?
            } else {
                lopdf::Document::load_mem(&bytes)
                    .map_err(|_| refused("Cannot parse the document snapshot"))?
            };
            if doc.is_encrypted() {
                return Err(protected_refusal());
            }
            self.source_builds += 1;
            self.source_cache = Some(SourceCache {
                revision: self.revision,
                bytes,
                doc,
                last_used: 0,
            });
        }
        let cache = self
            .source_cache
            .as_mut()
            .expect("the cache was just filled");
        cache.last_used = SOURCE_USE.fetch_add(1, Ordering::Relaxed) + 1;
        Ok(cache)
    }

    /// Loads serialized document bytes, first without a password and, on a
    /// password error, with the one that opened the file.
    pub(crate) fn reload(
        &self,
        pdfium: &'static Pdfium,
        bytes: Vec<u8>,
    ) -> CoreResult<PdfDocument<'static>> {
        let Some(pw) = self.password.as_deref() else {
            return pdfium
                .load_pdf_from_byte_vec(bytes, None)
                .map_err(map_reload_error);
        };
        // The first attempt consumes its buffer, so keep a copy for the retry.
        match pdfium.load_pdf_from_byte_vec(bytes.clone(), None) {
            Ok(doc) => Ok(doc),
            Err(e) if is_password_error(&e) => pdfium
                .load_pdf_from_byte_vec(bytes, Some(pw))
                .map_err(map_reload_error),
            Err(e) => Err(map_reload_error(e)),
        }
    }

    pub(crate) fn info(&self, id: DocId) -> CoreResult<DocInfo> {
        debug_assert!(
            self.page_cache.is_empty(),
            "page_cache must be invalidated before OpenDoc::info"
        );
        let mut pages = Vec::new();
        for (i, page) in self.doc.pages().iter().enumerate() {
            let rotation_deg = match page.rotation() {
                Ok(PdfPageRenderRotation::None) | Err(_) => 0,
                Ok(PdfPageRenderRotation::Degrees90) => 90,
                Ok(PdfPageRenderRotation::Degrees180) => 180,
                Ok(PdfPageRenderRotation::Degrees270) => 270,
            };
            pages.push(PageInfo {
                index: i as u32,
                width_pt: page.width().value,
                height_pt: page.height().value,
                rotation_deg,
            });
        }
        Ok(DocInfo {
            id,
            path: self.path.clone(),
            title: self.title(),
            pages,
            encrypted: self.encrypted,
            revision: self.revision,
            page_revisions: self.page_revisions.clone(),
            dirty: self.state != self.saved_state,
            can_undo: self.history.can_undo(),
            can_redo: self.history.can_redo(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{open_regular_file, trim_source_caches, SourceCache};
    use crate::error::CoreError;

    #[test]
    fn open_regular_file_opens_files_and_refuses_others() {
        let dir = tempfile::TempDir::new().unwrap();
        let file = dir.path().join("a.pdf");
        std::fs::write(&file, b"%PDF-1.7 bytes").unwrap();
        assert_eq!(open_regular_file(&file).unwrap().1.len(), 14);
        assert!(
            matches!(open_regular_file(dir.path()), Err(CoreError::Io(m)) if m.contains("not a regular file"))
        );
        assert!(matches!(
            open_regular_file(&dir.path().join("missing.pdf")),
            Err(CoreError::Io(_))
        ));
    }

    #[cfg(unix)]
    #[test]
    fn open_regular_file_refuses_a_fifo_without_blocking() {
        let dir = tempfile::TempDir::new().unwrap();
        let fifo = dir.path().join("f.pdf");
        assert!(std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success());
        assert!(
            matches!(open_regular_file(&fifo), Err(CoreError::Io(m)) if m.contains("not a regular file"))
        );
    }

    fn cache(len: usize, last_used: u64) -> Option<SourceCache> {
        Some(SourceCache {
            revision: 0,
            bytes: vec![0; len],
            doc: lopdf::Document::with_version("1.7"),
            last_used,
        })
    }

    fn kept(caches: &[Option<SourceCache>]) -> Vec<bool> {
        caches.iter().map(Option::is_some).collect()
    }

    #[test]
    fn least_recently_used_snapshots_are_evicted_over_budget() {
        // Each costs 2 * 10 = 20 bytes; a 50-byte budget keeps the two newest.
        let mut caches = [cache(10, 1), cache(10, 3), None, cache(10, 2)];
        trim_source_caches(caches.iter_mut(), 50);
        assert_eq!(kept(&caches), [false, true, false, true]);
    }

    #[test]
    fn snapshots_within_budget_are_all_kept() {
        let mut caches = [cache(10, 1), cache(10, 2)];
        trim_source_caches(caches.iter_mut(), 40);
        assert_eq!(kept(&caches), [true, true]);
    }

    #[test]
    fn a_snapshot_larger_than_the_budget_is_dropped_even_when_newest() {
        let mut caches = [cache(10, 1), cache(100, 2)];
        trim_source_caches(caches.iter_mut(), 50);
        assert_eq!(kept(&caches), [true, false]);
    }
}
