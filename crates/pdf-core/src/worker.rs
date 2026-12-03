//! The single PDFium worker thread (spec §7.3). Every PDFium object lives on it;
//! callers talk to it through [`DocWorker`] over a channel.

use std::collections::{BinaryHeap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, sync_channel, Sender};
use std::sync::{
    atomic::{AtomicBool, AtomicU64, Ordering},
    Arc, Condvar, Mutex,
};
use std::thread;

use pdfium_render::prelude::*;

use crate::compress::{self, CompressSource, SourceVersion};
use crate::conversion::{self, ConversionFormat};
use crate::document::{self, open_document, OpenDoc};
use crate::edit::{self, EditOp};
use crate::error::{CoreError, CoreResult};
use crate::geometry::PageFrame;
use crate::markdown_pdf;
use crate::ocr::{self, OcrPageList, OcrPageResult, OcrRaster, OcrSourceVersion};
use crate::outline;
use crate::pages;
use crate::render;
use crate::save;
use crate::search;
use crate::signature;
use crate::text::scan_edit::{self, ScanLineTarget};
use crate::text::{self, LayoutPreview, TextBlock, TextEditOutcome, TextTable};
use crate::types::{DocId, DocInfo, OutlineItem, RawImage, SaveOutcome, SearchHit, TileRequest};

type Reply<T> = Sender<CoreResult<T>>;

struct MarkdownSource {
    layout: markdown_pdf::PageLayout,
    assets: Vec<(String, Vec<u8>)>,
    pages: Vec<u32>,
}

/// One variant per request. Adding a feature means a new variant, a match arm in
/// [`State::handle`] and a method on [`DocWorker`].
enum Command {
    Open {
        path: PathBuf,
        password: Option<String>,
        reply: Reply<DocInfo>,
    },
    NewDocument {
        width_pt: f32,
        height_pt: f32,
        pages: u32,
        reply: Reply<DocInfo>,
    },
    PrepareMarkdownRebuild {
        doc: DocId,
        revision: u64,
        pages: Vec<u32>,
        wants_assets: bool,
        reply: Reply<MarkdownSource>,
    },
    CommitMarkdownRebuild {
        doc: DocId,
        revision: u64,
        pages: Vec<u32>,
        bytes: Vec<u8>,
        replace: bool,
        reply: Reply<DocInfo>,
    },
    Close {
        doc: DocId,
        reply: Reply<()>,
    },
    Info {
        doc: DocId,
        reply: Reply<DocInfo>,
    },
    RenderTileRaw {
        req: TileRequest,
        priority: Priority,
        reply: Reply<RawImage>,
    },
    RenderThumbnailRaw {
        doc: DocId,
        page: u32,
        max_px: u32,
        priority: Priority,
        reply: Reply<RawImage>,
    },
    VerifyRasterCandidate {
        doc: DocId,
        version: SourceVersion,
        bytes: Vec<u8>,
        reply: Reply<Option<Vec<u8>>>,
    },
    RasterPage {
        doc: DocId,
        page: u32,
        dpi: u32,
        version: SourceVersion,
        reply: Reply<render::RasterPage>,
    },
    OcrPages {
        doc: DocId,
        revision: u64,
        reply: Reply<OcrPageList>,
    },
    OcrRaster {
        doc: DocId,
        source: OcrSourceVersion,
        page: u32,
        max_dpi: Option<u32>,
        reply: Reply<OcrRaster>,
    },
    ScanEditPages {
        doc: DocId,
        revision: u64,
        reply: Reply<OcrPageList>,
    },
    ScanEditSource {
        doc: DocId,
        revision: u64,
        page: u32,
        reply: Reply<OcrSourceVersion>,
    },
    ScanEditRaster {
        doc: DocId,
        revision: u64,
        page: u32,
        reply: Reply<(OcrSourceVersion, OcrRaster)>,
    },
    PrepareScanLines {
        doc: DocId,
        source: OcrSourceVersion,
        page: u32,
        lines: Vec<::ocr::OcrLine>,
        cancelled: Arc<AtomicBool>,
        reply: Reply<Vec<ScanLineTarget>>,
    },
    ScanLineCrop {
        doc: DocId,
        target: ScanLineTarget,
        reply: Reply<image::RgbImage>,
    },
    PrepareReconstructScanLine {
        doc: DocId,
        target: ScanLineTarget,
        cancelled: Arc<AtomicBool>,
        reply: Reply<scan_edit::ReconstructPrep>,
    },
    PreviewScanLine {
        doc: DocId,
        target: ScanLineTarget,
        content: serde_json::Value,
        rect: Option<crate::RectPt>,
        reply: Reply<LayoutPreview>,
    },
    CommitScanLine {
        doc: DocId,
        target: ScanLineTarget,
        content: serde_json::Value,
        rect: Option<crate::RectPt>,
        cancelled: Arc<AtomicBool>,
        reply: Reply<TextEditOutcome>,
    },
    CommitSearchable {
        doc: DocId,
        source: OcrSourceVersion,
        pages: Vec<OcrPageResult>,
        cancelled: Arc<AtomicBool>,
        reply: Reply<DocInfo>,
    },
    Search {
        doc: DocId,
        query: String,
        reply: Reply<Vec<SearchHit>>,
    },
    PrepareMarkdown {
        doc: DocId,
        revision: u64,
        pages: Vec<u32>,
        recognized: Vec<OcrPageResult>,
        reply: Reply<String>,
    },
    ExportConversion {
        doc: DocId,
        revision: u64,
        pages: Vec<u32>,
        format: ConversionFormat,
        dest: PathBuf,
        markdown: Option<String>,
        reply: Reply<()>,
    },
    TextBlocks {
        doc: DocId,
        page: u32,
        reply: Reply<Vec<TextBlock>>,
    },
    TextTables {
        doc: DocId,
        page: u32,
        reply: Reply<Vec<TextTable>>,
    },
    PreviewBox {
        doc: DocId,
        page: u32,
        revision: u64,
        rect: crate::RectPt,
        content: serde_json::Value,
        reply: Reply<LayoutPreview>,
    },
    PreviewText {
        doc: DocId,
        page: u32,
        block: u32,
        revision: u64,
        content: serde_json::Value,
        frame: Option<crate::RectPt>,
        reply: Reply<LayoutPreview>,
    },
    Save {
        doc: DocId,
        /// `None` saves over the document's own path (with one-time backup).
        dest: Option<PathBuf>,
        allow_signed_overwrite: bool,
        reply: Reply<SaveOutcome>,
    },
    Edit {
        doc: DocId,
        op: EditOp,
        reply: Reply<DocInfo>,
    },
    InsertText {
        doc: DocId,
        page: u32,
        revision: u64,
        rect: crate::RectPt,
        content: serde_json::Value,
        reply: Reply<TextEditOutcome>,
    },
    PlaceSignature {
        doc: DocId,
        page: u32,
        revision: u64,
        rect: crate::RectPt,
        png: Vec<u8>,
        reply: Reply<TextEditOutcome>,
    },
    SignatureStamps {
        doc: DocId,
        page: u32,
        revision: u64,
        reply: Reply<Vec<crate::StampPosition>>,
    },
    ReviseSignature {
        doc: DocId,
        page: u32,
        revision: u64,
        stamp: u64,
        rect: Option<crate::RectPt>,
        reply: Reply<DocInfo>,
    },
    ReplaceUnmapped {
        doc: DocId,
        page: u32,
        block: u32,
        revision: u64,
        content: serde_json::Value,
        frame: Option<crate::RectPt>,
        reply: Reply<TextEditOutcome>,
    },
    EditText {
        doc: DocId,
        page: u32,
        block: u32,
        revision: u64,
        content: serde_json::Value,
        frame: Option<crate::RectPt>,
        reply: Reply<TextEditOutcome>,
    },
    /// Not an edit: writes a new file and leaves the document and its history alone.
    Extract {
        doc: DocId,
        pages: Vec<u32>,
        dest: PathBuf,
        reply: Reply<PathBuf>,
    },
    Undo {
        doc: DocId,
        reply: Reply<DocInfo>,
    },
    Redo {
        doc: DocId,
        reply: Reply<DocInfo>,
    },
    SetUndoBudget {
        doc: DocId,
        bytes: usize,
        reply: Reply<()>,
    },
    AddMarkup {
        doc: DocId,
        page: u32,
        revision: u64,
        spec: crate::MarkupSpec,
        reply: Reply<TextEditOutcome>,
    },
    ReviseImage {
        doc: DocId,
        page: u32,
        revision: u64,
        id: String,
        rect: Option<crate::RectPt>,
        reply: Reply<TextEditOutcome>,
    },
    ReviseForeignObject {
        doc: DocId,
        page: u32,
        revision: u64,
        id: String,
        change: crate::ForeignObjectChange,
        reply: Reply<TextEditOutcome>,
    },
    ReplaceImage {
        doc: DocId,
        page: u32,
        revision: u64,
        id: String,
        bytes: Vec<u8>,
        reply: Reply<TextEditOutcome>,
    },
    ReplaceForeignImage {
        doc: DocId,
        page: u32,
        revision: u64,
        id: String,
        bytes: Vec<u8>,
        reply: Reply<TextEditOutcome>,
    },
    PlaceImage {
        doc: DocId,
        page: u32,
        revision: u64,
        rect: crate::RectPt,
        bytes: Vec<u8>,
        reply: Reply<TextEditOutcome>,
    },
    ListImages {
        doc: DocId,
        page: u32,
        revision: u64,
        reply: Reply<Vec<crate::PageImage>>,
    },
    ListPageObjects {
        doc: DocId,
        page: u32,
        revision: u64,
        reply: Reply<Vec<crate::PageObjectInfo>>,
    },
    SetFieldValue {
        doc: DocId,
        page: u32,
        revision: u64,
        patch: crate::FieldPatch,
        reply: Reply<TextEditOutcome>,
    },
    AddShape {
        doc: DocId,
        page: u32,
        revision: u64,
        spec: crate::ShapeSpec,
        reply: Reply<TextEditOutcome>,
    },
    AddInk {
        doc: DocId,
        page: u32,
        revision: u64,
        spec: crate::InkSpec,
        reply: Reply<TextEditOutcome>,
    },
    AddFreeText {
        doc: DocId,
        page: u32,
        revision: u64,
        spec: crate::FreeTextSpec,
        reply: Reply<TextEditOutcome>,
    },
    AddNote {
        doc: DocId,
        page: u32,
        revision: u64,
        spec: crate::NoteSpec,
        reply: Reply<TextEditOutcome>,
    },
    UpdateAnnotation {
        doc: DocId,
        page: u32,
        revision: u64,
        id: u32,
        patch: crate::AnnotationPatch,
        reply: Reply<TextEditOutcome>,
    },
    DeleteAnnotation {
        doc: DocId,
        page: u32,
        revision: u64,
        id: u32,
        reply: Reply<TextEditOutcome>,
    },
    ListAnnotations {
        doc: DocId,
        page: u32,
        revision: u64,
        reply: Reply<Vec<crate::AnnotationInfo>>,
    },
    ListFormFields {
        doc: DocId,
        page: u32,
        revision: u64,
        reply: Reply<Vec<crate::FormFieldInfo>>,
    },
    FormInfo {
        doc: DocId,
        reply: Reply<crate::FormInfo>,
    },
    SelectText {
        doc: DocId,
        page: u32,
        from: (f32, f32),
        to: (f32, f32),
        reply: Reply<crate::TextSelection>,
    },
    Outline {
        doc: DocId,
        reply: Reply<Vec<OutlineItem>>,
    },
    SourceBuilds {
        doc: DocId,
        reply: Reply<u64>,
    },
    SignWithCertificate {
        doc: DocId,
        revision: u64,
        p12_path: PathBuf,
        password: zeroize::Zeroizing<String>,
        appearance: Option<signature::CertificateAppearance>,
        dest: PathBuf,
        reply: Reply<PathBuf>,
    },
    SignatureState {
        doc: DocId,
        reply: Reply<sign::SignatureState>,
    },
    CompressSource {
        doc: DocId,
        reply: Reply<CompressSource>,
    },
    OpenPreview {
        source: DocId,
        source_revision: u64,
        version: Option<SourceVersion>,
        bytes: Vec<u8>,
        reply: Reply<DocInfo>,
    },
    SavePreview {
        preview: DocId,
        dest: PathBuf,
        reply: Reply<SaveOutcome>,
    },
    #[cfg(feature = "test-hooks")]
    SetTextEditFaults {
        doc: DocId,
        faults: crate::TextEditFaults,
        reply: Reply<()>,
    },
    #[cfg(feature = "test-hooks")]
    TextEditAttempts {
        doc: DocId,
        reply: Reply<u32>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Priority {
    Control = 0,
    VisibleTile = 1,
    Thumbnail = 2,
    Prefetch = 3,
    Background = 4,
}

impl Priority {
    fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::Control,
            1 => Self::VisibleTile,
            2 => Self::Thumbnail,
            3 => Self::Prefetch,
            _ => Self::Background,
        }
    }
}

struct ScheduledCommand {
    epoch: u64,
    priority: Priority,
    seq: u64,
    doc: Option<DocId>,
    gen: Option<(Arc<AtomicU64>, u64)>,
    is_tile_or_thumb: bool,
    cmd: Command,
}

impl PartialEq for ScheduledCommand {
    fn eq(&self, other: &Self) -> bool {
        (self.epoch, self.priority, self.seq) == (other.epoch, other.priority, other.seq)
    }
}

impl Eq for ScheduledCommand {}

impl PartialOrd for ScheduledCommand {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ScheduledCommand {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // Reverse so BinaryHeap pops the smallest (epoch, priority, seq).
        (other.epoch, other.priority, other.seq).cmp(&(self.epoch, self.priority, self.seq))
    }
}

struct QueueState {
    heap: BinaryHeap<ScheduledCommand>,
    current_epoch: u64,
    next_seq: u64,
    closed: bool,
}

struct Scheduler {
    state: Mutex<QueueState>,
    cvar: Condvar,
}

impl Scheduler {
    fn new() -> Self {
        Self {
            state: Mutex::new(QueueState {
                heap: BinaryHeap::new(),
                current_epoch: 0,
                next_seq: 0,
                closed: false,
            }),
            cvar: Condvar::new(),
        }
    }

    fn close(&self) {
        let mut q = self.state.lock().expect("scheduler mutex");
        q.closed = true;
        self.cvar.notify_all();
    }

    fn push(&self, cmd: Command, gen: Option<(Arc<AtomicU64>, u64)>) {
        if let Some((ref atom, req_gen)) = gen {
            if atom.load(Ordering::Acquire) > req_gen {
                cancel_command(cmd);
                return;
            }
        }
        let (barrier, priority, doc, is_tile_or_thumb) = classify(&cmd);
        let close_doc = match &cmd {
            Command::Close { doc, .. } => Some(*doc),
            _ => None,
        };
        let mut cancelled = Vec::new();
        {
            let mut q = self.state.lock().expect("scheduler mutex");
            if q.closed {
                // Dropping the command drops its reply, which reads as `WorkerGone`.
                return;
            }
            if let Some(target_doc) = close_doc {
                let mut kept = BinaryHeap::with_capacity(q.heap.len());
                for item in q.heap.drain() {
                    if item.is_tile_or_thumb && item.doc == Some(target_doc) {
                        cancelled.push(item.cmd);
                    } else {
                        kept.push(item);
                    }
                }
                q.heap = kept;
            }
            if let Some((ref atom, _)) = gen {
                let latest = atom.load(Ordering::Acquire);
                let mut kept = BinaryHeap::with_capacity(q.heap.len());
                for item in q.heap.drain() {
                    if let Some((ref item_atom, item_gen)) = item.gen {
                        if Arc::ptr_eq(item_atom, atom) && item_gen < latest {
                            cancelled.push(item.cmd);
                            continue;
                        }
                    }
                    kept.push(item);
                }
                q.heap = kept;
            }
            if barrier {
                if !q.heap.is_empty() {
                    q.current_epoch += 1;
                }
                let epoch = q.current_epoch;
                let seq = q.next_seq;
                q.next_seq += 1;
                q.heap.push(ScheduledCommand {
                    epoch,
                    priority,
                    seq,
                    doc,
                    gen,
                    is_tile_or_thumb,
                    cmd,
                });
                q.current_epoch += 1;
            } else {
                let epoch = q.current_epoch;
                let seq = q.next_seq;
                q.next_seq += 1;
                q.heap.push(ScheduledCommand {
                    epoch,
                    priority,
                    seq,
                    doc,
                    gen,
                    is_tile_or_thumb,
                    cmd,
                });
            }
            self.cvar.notify_one();
        }
        for c in cancelled {
            cancel_command(c);
        }
    }

    /// Closes the queue and drops what waits in it, so every caller is told the worker is gone.
    fn abandon(&self) {
        // A panic never happens while the lock is held, but this runs during unwinding.
        let mut q = self.state.lock().unwrap_or_else(|e| e.into_inner());
        q.closed = true;
        let waiting = std::mem::take(&mut q.heap);
        drop(q);
        drop(waiting);
        self.cvar.notify_all();
    }

    fn pop(&self) -> Option<Command> {
        loop {
            let mut q = self.state.lock().expect("scheduler mutex");
            while q.heap.is_empty() && !q.closed {
                q = self.cvar.wait(q).expect("scheduler mutex");
            }
            let item = q.heap.pop()?;
            drop(q);
            if let Some((ref atom, req_gen)) = item.gen {
                if atom.load(Ordering::Acquire) > req_gen {
                    cancel_command(item.cmd);
                    continue;
                }
            }
            return Some(item.cmd);
        }
    }
}

fn cancel_command(cmd: Command) {
    match cmd {
        Command::RenderTileRaw { reply, .. } | Command::RenderThumbnailRaw { reply, .. } => {
            let _ = reply.send(Err(CoreError::Cancelled));
        }
        _ => {}
    }
}

fn classify(cmd: &Command) -> (bool, Priority, Option<DocId>, bool) {
    match cmd {
        Command::RenderTileRaw { req, priority, .. } => (false, *priority, Some(req.doc), true),
        Command::RenderThumbnailRaw { doc, priority, .. } => (false, *priority, Some(*doc), true),
        Command::Info { doc, .. }
        | Command::SelectText { doc, .. }
        | Command::TextBlocks { doc, .. }
        | Command::TextTables { doc, .. }
        | Command::PreviewBox { doc, .. }
        | Command::PreviewText { doc, .. }
        | Command::PreviewScanLine { doc, .. }
        | Command::SignatureStamps { doc, .. }
        | Command::ListImages { doc, .. }
        | Command::ListPageObjects { doc, .. }
        | Command::ListAnnotations { doc, .. }
        | Command::ListFormFields { doc, .. }
        | Command::FormInfo { doc, .. }
        | Command::Outline { doc, .. }
        | Command::SignatureState { doc, .. }
        | Command::ScanLineCrop { doc, .. }
        | Command::PrepareReconstructScanLine { doc, .. }
        | Command::PrepareScanLines { doc, .. }
        | Command::PrepareMarkdownRebuild { doc, .. }
        | Command::SourceBuilds { doc, .. } => (false, Priority::Control, Some(*doc), false),
        #[cfg(feature = "test-hooks")]
        Command::TextEditAttempts { doc, .. } => (false, Priority::Control, Some(*doc), false),
        Command::OcrPages { doc, .. }
        | Command::OcrRaster { doc, .. }
        | Command::ScanEditPages { doc, .. }
        | Command::ScanEditSource { doc, .. }
        | Command::ScanEditRaster { doc, .. }
        | Command::VerifyRasterCandidate { doc, .. }
        | Command::RasterPage { doc, .. }
        | Command::CompressSource { doc, .. }
        | Command::Search { doc, .. }
        | Command::PrepareMarkdown { doc, .. }
        | Command::ExportConversion { doc, .. } => (false, Priority::Background, Some(*doc), false),
        Command::Open { .. }
        | Command::NewDocument { .. }
        | Command::Close { .. }
        | Command::CommitMarkdownRebuild { .. }
        | Command::Save { .. }
        | Command::SavePreview { .. }
        | Command::OpenPreview { .. }
        | Command::Edit { .. }
        | Command::InsertText { .. }
        | Command::PlaceSignature { .. }
        | Command::ReviseSignature { .. }
        | Command::ReplaceUnmapped { .. }
        | Command::EditText { .. }
        | Command::Undo { .. }
        | Command::Redo { .. }
        | Command::SetUndoBudget { .. }
        | Command::AddMarkup { .. }
        | Command::ReviseImage { .. }
        | Command::ReviseForeignObject { .. }
        | Command::ReplaceImage { .. }
        | Command::ReplaceForeignImage { .. }
        | Command::PlaceImage { .. }
        | Command::SetFieldValue { .. }
        | Command::AddShape { .. }
        | Command::AddInk { .. }
        | Command::AddFreeText { .. }
        | Command::AddNote { .. }
        | Command::UpdateAnnotation { .. }
        | Command::DeleteAnnotation { .. }
        | Command::CommitScanLine { .. }
        | Command::CommitSearchable { .. }
        | Command::SignWithCertificate { .. }
        | Command::Extract { .. } => (true, Priority::Control, None, false),
        #[cfg(feature = "test-hooks")]
        Command::SetTextEditFaults { .. } => (true, Priority::Control, None, false),
    }
}

struct State {
    pdfium: &'static Pdfium,
    docs: HashMap<DocId, OpenDoc>,
    next_id: u64,
    /// Where tier-2 fonts come from (spec §7.5.4).
    fonts: Box<dyn fonts::SystemFontSource>,
    raster_cache: render::PageRasterCache,
}

impl State {
    fn doc(&mut self, id: DocId) -> CoreResult<&OpenDoc> {
        let open = self.docs.get_mut(&id).ok_or(CoreError::UnknownDoc(id.0))?;
        open.invalidate_page_cache();
        Ok(&*open)
    }

    fn doc_mut(&mut self, id: DocId) -> CoreResult<&mut OpenDoc> {
        let open = self.docs.get_mut(&id).ok_or(CoreError::UnknownDoc(id.0))?;
        open.invalidate_page_cache();
        Ok(open)
    }

    /// Refuses a compressed preview (R15): it is read-only. Called at the top of every arm
    /// that could change a document, its history or the files it came from.
    fn editable(&self, id: DocId) -> CoreResult<()> {
        let open = self.docs.get(&id).ok_or(CoreError::UnknownDoc(id.0))?;
        if open.preview.is_some() {
            return Err(CoreError::InvalidRequest(
                compress::PREVIEW_READ_ONLY.into(),
            ));
        }
        Ok(())
    }

    /// Runs a mutation, then describes the document as it now is.
    fn mutate(
        &mut self,
        id: DocId,
        f: impl FnOnce(&'static Pdfium, &mut OpenDoc) -> CoreResult<()>,
    ) -> CoreResult<DocInfo> {
        let pdfium = self.pdfium;
        let open = self.docs.get_mut(&id).ok_or(CoreError::UnknownDoc(id.0))?;
        open.invalidate_page_cache();
        f(pdfium, open)?;
        self.raster_cache
            .evict_stale_for_doc(id, &open.page_revisions);
        open.info(id)
    }

    fn handle(&mut self, cmd: Command) {
        // A dropped receiver just means the caller gave up; ignore send errors.
        match cmd {
            Command::Open {
                path,
                password,
                reply,
            } => {
                let _ = reply.send(self.open(&path, password.as_deref()));
            }
            Command::NewDocument {
                width_pt,
                height_pt,
                pages,
                reply,
            } => {
                let _ = reply.send(self.new_document(width_pt, height_pt, pages));
            }
            Command::PrepareMarkdownRebuild {
                doc,
                revision,
                pages,
                wants_assets,
                reply,
            } => {
                let _ =
                    reply.send(self.prepare_markdown_rebuild(doc, revision, &pages, wants_assets));
            }
            Command::CommitMarkdownRebuild {
                doc,
                revision,
                pages,
                bytes,
                replace,
                reply,
            } => {
                let _ =
                    reply.send(self.commit_markdown_rebuild(doc, revision, pages, bytes, replace));
            }
            Command::Close { doc, reply } => {
                self.raster_cache.evict_doc(doc);
                if let Some(open) = self.docs.get_mut(&doc) {
                    open.invalidate_page_cache();
                }
                let preview_ids: Vec<DocId> = self
                    .docs
                    .iter()
                    .filter_map(|(&id, open)| {
                        open.preview
                            .as_ref()
                            .filter(|p| p.source == doc)
                            .map(|_| id)
                    })
                    .collect();
                for pid in &preview_ids {
                    self.raster_cache.evict_doc(*pid);
                    if let Some(open) = self.docs.get_mut(pid) {
                        open.invalidate_page_cache();
                    }
                }
                let result = self
                    .docs
                    .remove(&doc)
                    .map(|_| ())
                    .ok_or(CoreError::UnknownDoc(doc.0));
                // A preview never outlives its source.
                self.docs.retain(|_, open| {
                    open.preview
                        .as_ref()
                        .is_none_or(|preview| preview.source != doc)
                });
                let _ = reply.send(result);
            }
            Command::Info { doc, reply } => {
                let _ = reply.send(self.doc(doc).and_then(|d| d.info(doc)));
            }
            Command::RenderTileRaw {
                req,
                priority: _,
                reply,
            } => {
                let cache = &mut self.raster_cache;
                let res = self
                    .docs
                    .get_mut(&req.doc)
                    .ok_or(CoreError::UnknownDoc(req.doc.0))
                    .and_then(|open| render::render_tile_raw(open, req.doc, req, cache));
                let _ = reply.send(res);
            }
            Command::RenderThumbnailRaw {
                doc,
                page,
                max_px,
                priority: _,
                reply,
            } => {
                let res = self
                    .docs
                    .get_mut(&doc)
                    .ok_or(CoreError::UnknownDoc(doc.0))
                    .and_then(|open| render::render_thumbnail_raw(open, page, max_px));
                let _ = reply.send(res);
            }
            Command::VerifyRasterCandidate {
                doc,
                version,
                bytes,
                reply,
            } => {
                let pdfium = self.pdfium;
                let result = self.doc(doc).and_then(|source| {
                    if SourceVersion::of(source) != version {
                        return Err(CoreError::Stale);
                    }
                    let valid = compress::raster_geometry_matches(pdfium, source, &bytes);
                    Ok(valid.then_some(bytes))
                });
                let _ = reply.send(result);
            }
            Command::RasterPage {
                doc,
                page,
                dpi,
                version,
                reply,
            } => {
                let result = self.doc(doc).and_then(|source| {
                    if SourceVersion::of(source) != version {
                        return Err(CoreError::Stale);
                    }
                    render::raster_page(source, page, dpi)
                });
                let _ = reply.send(result);
            }
            Command::OcrPages {
                doc,
                revision,
                reply,
            } => {
                let _ = reply.send(
                    self.doc_mut(doc)
                        .and_then(|open| ocr::pages(open, doc, revision)),
                );
            }
            Command::OcrRaster {
                doc,
                source,
                page,
                max_dpi,
                reply,
            } => {
                let _ = reply.send(
                    self.doc_mut(doc)
                        .and_then(|open| ocr::raster(open, doc, source, page, max_dpi)),
                );
            }
            Command::ScanEditPages {
                doc,
                revision,
                reply,
            } => {
                let _ = reply
                    .send(self.doc_mut(doc).and_then(|open| {
                        ocr::pages_with(open, doc, revision, scan_edit::eligible)
                    }));
            }
            Command::ScanEditSource {
                doc,
                revision,
                page,
                reply,
            } => {
                let _ = reply.send(self.doc_mut(doc).and_then(|open| {
                    crate::text::scan_edit::editable_source(open, doc, revision, page)
                }));
            }
            Command::ScanEditRaster {
                doc,
                revision,
                page,
                reply,
            } => {
                let _ = reply.send(
                    self.doc_mut(doc)
                        .and_then(|open| scan_edit::raster(open, doc, revision, page)),
                );
            }
            Command::PrepareScanLines {
                doc,
                source,
                page,
                lines,
                cancelled,
                reply,
            } => {
                let _ = reply.send(self.doc_mut(doc).and_then(|open| {
                    scan_edit::prepare_lines(open, doc, source, page, lines, &cancelled)
                }));
            }
            Command::ScanLineCrop { doc, target, reply } => {
                let _ = reply.send(
                    self.doc(doc)
                        .and_then(|open| scan_edit::recognition_crop(open, doc, &target)),
                );
            }
            Command::PrepareReconstructScanLine {
                doc,
                target,
                cancelled,
                reply,
            } => {
                let result = self.editable(doc).and_then(|()| {
                    scan_edit::prepare_reconstruct(self.doc(doc)?, doc, &target, &cancelled)
                });
                let _ = reply.send(result);
            }
            Command::PreviewScanLine {
                doc,
                target,
                content,
                rect,
                reply,
            } => {
                let result = self.editable(doc).and_then(|()| {
                    let fonts = &*self.fonts;
                    let open = self
                        .docs
                        .get_mut(&doc)
                        .ok_or(CoreError::UnknownDoc(doc.0))?;
                    open.invalidate_page_cache();
                    scan_edit::preview(open, fonts, doc, &target, &content, rect)
                });
                let _ = reply.send(result);
            }
            Command::CommitScanLine {
                doc,
                target,
                content,
                rect,
                cancelled,
                reply,
            } => {
                let result = self.editable(doc).and_then(|()| {
                    let pdfium = self.pdfium;
                    let fonts = &*self.fonts;
                    let open = self
                        .docs
                        .get_mut(&doc)
                        .ok_or(CoreError::UnknownDoc(doc.0))?;
                    open.invalidate_page_cache();
                    let prev_revs = open.page_revisions.clone();
                    let rev_before = open.revision;
                    let notices = scan_edit::commit(
                        pdfium, open, fonts, doc, &target, &content, rect, &cancelled,
                    )?;
                    if open.revision != rev_before
                        && prev_revs.len() == open.doc.pages().len() as usize
                    {
                        open.page_revisions = prev_revs;
                        open.bump_page_revisions(&[target.page()]);
                    }
                    self.raster_cache
                        .evict_stale_for_doc(doc, &open.page_revisions);
                    Ok(TextEditOutcome {
                        info: open.info(doc)?,
                        notices,
                    })
                });
                let _ = reply.send(result);
            }
            Command::CommitSearchable {
                doc,
                source,
                pages,
                cancelled,
                reply,
            } => {
                let target_pages: Vec<u32> = pages
                    .iter()
                    .filter(|p| !p.lines.is_empty())
                    .map(|p| p.page)
                    .collect();
                let result = self.editable(doc).and_then(|()| {
                    self.mutate(doc, |pdfium, open| {
                        let prev_revs = open.page_revisions.clone();
                        let rev_before = open.revision;
                        text::searchable::commit(pdfium, open, doc, source, pages, &cancelled)?;
                        if open.revision != rev_before
                            && prev_revs.len() == open.doc.pages().len() as usize
                        {
                            open.page_revisions = prev_revs;
                            open.bump_page_revisions(&target_pages);
                        }
                        Ok(())
                    })
                });
                let _ = reply.send(result);
            }
            Command::Search { doc, query, reply } => {
                let _ = reply.send(self.doc(doc).and_then(|d| search::search(d, &query)));
            }
            Command::PrepareMarkdown {
                doc,
                revision,
                pages,
                recognized,
                reply,
            } => {
                let pdfium = self.pdfium;
                let result = self
                    .editable(doc)
                    .and_then(|()| self.doc(doc))
                    .and_then(|open| {
                        conversion::markdown(pdfium, open, revision, pages, recognized)
                    });
                let _ = reply.send(result);
            }
            Command::ExportConversion {
                doc,
                revision,
                pages,
                format,
                dest,
                markdown,
                reply,
            } => {
                let pdfium = self.pdfium;
                let result = self.editable(doc).and_then(|()| {
                    if self
                        .docs
                        .values()
                        .filter_map(|open| open.path.as_deref())
                        .any(|path| conversion::same_path(path, &dest))
                    {
                        return Err(CoreError::InvalidRequest(
                            "Choose another name: an export can't replace an open document.".into(),
                        ));
                    }
                    conversion::export(
                        pdfium,
                        self.doc(doc)?,
                        revision,
                        pages,
                        format,
                        &dest,
                        markdown,
                    )
                });
                let _ = reply.send(result);
            }
            Command::TextBlocks { doc, page, reply } => {
                let result = self
                    .editable(doc)
                    .and_then(|()| self.doc_mut(doc))
                    .and_then(|d| text::text_blocks(d, page));
                let _ = reply.send(result);
            }
            Command::TextTables { doc, page, reply } => {
                let result = self
                    .editable(doc)
                    .and_then(|()| self.doc_mut(doc))
                    .and_then(|d| text::text_tables(d, page));
                let _ = reply.send(result);
            }
            Command::PreviewBox {
                doc,
                page,
                revision,
                rect,
                content,
                reply,
            } => {
                let result = self.editable(doc).and_then(|()| {
                    let fonts = &*self.fonts;
                    let open = self
                        .docs
                        .get_mut(&doc)
                        .ok_or(CoreError::UnknownDoc(doc.0))?;
                    open.invalidate_page_cache();
                    text::commit::preview_text_box(open, fonts, page, rect, revision, &content)
                });
                let _ = reply.send(result);
            }
            Command::PreviewText {
                doc,
                page,
                block,
                revision,
                content,
                frame,
                reply,
            } => {
                let result = self.editable(doc).and_then(|()| {
                    let fonts = &*self.fonts;
                    let open = self
                        .docs
                        .get_mut(&doc)
                        .ok_or(CoreError::UnknownDoc(doc.0))?;
                    open.invalidate_page_cache();
                    text::commit::preview_text_block(
                        open, fonts, page, block, revision, &content, frame,
                    )
                });
                let _ = reply.send(result);
            }
            Command::Save {
                doc,
                dest,
                allow_signed_overwrite,
                reply,
            } => {
                let _ = reply.send(
                    self.editable(doc)
                        .and_then(|()| self.save(doc, dest, allow_signed_overwrite)),
                );
            }
            Command::Edit { doc, op, reply } => {
                let result = self.editable(doc).and_then(|()| self.edit(doc, op));
                let _ = reply.send(result.map(|outcome| outcome.info));
            }
            Command::InsertText {
                doc,
                page,
                revision,
                rect,
                content,
                reply,
            } => {
                let op = EditOp::InsertText {
                    page,
                    rect,
                    revision,
                    content,
                };
                let _ = reply.send(self.editable(doc).and_then(|()| self.edit(doc, op)));
            }
            Command::PlaceSignature {
                doc,
                page,
                revision,
                rect,
                png,
                reply,
            } => {
                let op = EditOp::PlaceSignature {
                    page,
                    rect,
                    revision,
                    png,
                };
                let _ = reply.send(self.editable(doc).and_then(|()| self.edit(doc, op)));
            }
            Command::SignatureStamps {
                doc,
                page,
                revision,
                reply,
            } => {
                let result = self
                    .doc_mut(doc)
                    .and_then(|open| crate::stamp::positions(open, revision, page));
                let _ = reply.send(result);
            }
            Command::ReviseSignature {
                doc,
                page,
                revision,
                stamp,
                rect,
                reply,
            } => {
                let result = self.editable(doc).and_then(|()| {
                    self.mutate(doc, |pdfium, open| {
                        let prev_revs = open.page_revisions.clone();
                        let rev_before = open.revision;
                        crate::stamp::revise_signature(pdfium, open, page, revision, stamp, rect)?;
                        if open.revision != rev_before
                            && prev_revs.len() == open.doc.pages().len() as usize
                        {
                            open.page_revisions = prev_revs;
                            open.bump_page_revisions(&[page]);
                        }
                        Ok(())
                    })
                });
                let _ = reply.send(result);
            }
            Command::ReplaceUnmapped {
                doc,
                page,
                block,
                revision,
                content,
                frame,
                reply,
            } => {
                let op = EditOp::ReplaceUnmapped {
                    page,
                    block,
                    revision,
                    content,
                    frame,
                };
                let _ = reply.send(self.editable(doc).and_then(|()| self.edit(doc, op)));
            }
            Command::EditText {
                doc,
                page,
                block,
                revision,
                content,
                frame,
                reply,
            } => {
                let op = EditOp::EditText {
                    page,
                    block,
                    revision,
                    content,
                    frame,
                };
                let _ = reply.send(self.editable(doc).and_then(|()| self.edit(doc, op)));
            }
            Command::Extract {
                doc,
                pages,
                dest,
                reply,
            } => {
                let pdfium = self.pdfium;
                let _ = reply.send(
                    self.editable(doc)
                        .and_then(|()| self.doc(doc))
                        .and_then(|d| pages::extract_pages(pdfium, d, &pages, &dest)),
                );
            }
            Command::Undo { doc, reply } => {
                let result = self
                    .editable(doc)
                    .and_then(|()| self.mutate(doc, edit::undo));
                let _ = reply.send(result);
            }
            Command::Redo { doc, reply } => {
                let result = self
                    .editable(doc)
                    .and_then(|()| self.mutate(doc, edit::redo));
                let _ = reply.send(result);
            }
            Command::SetUndoBudget { doc, bytes, reply } => {
                let result = self
                    .editable(doc)
                    .and_then(|()| self.doc_mut(doc))
                    .map(|o| o.history.set_budget(bytes));
                let _ = reply.send(result);
            }
            Command::AddMarkup {
                doc,
                page,
                revision,
                spec,
                reply,
            } => {
                let op = EditOp::AddMarkup {
                    page,
                    revision,
                    spec,
                };
                let _ = reply.send(self.editable(doc).and_then(|()| self.edit(doc, op)));
            }
            Command::ReviseImage {
                doc,
                page,
                revision,
                id,
                rect,
                reply,
            } => {
                let op = EditOp::ReviseImage {
                    page,
                    revision,
                    id,
                    rect,
                };
                let _ = reply.send(self.editable(doc).and_then(|()| self.edit(doc, op)));
            }
            Command::ReviseForeignObject {
                doc,
                page,
                revision,
                id,
                change,
                reply,
            } => {
                let op = EditOp::ReviseForeignObject {
                    page,
                    revision,
                    id,
                    change,
                };
                let _ = reply.send(self.editable(doc).and_then(|()| self.edit(doc, op)));
            }
            Command::ReplaceImage {
                doc,
                page,
                revision,
                id,
                bytes,
                reply,
            } => {
                let op = EditOp::ReplaceImage {
                    page,
                    revision,
                    id,
                    bytes,
                };
                let _ = reply.send(self.editable(doc).and_then(|()| self.edit(doc, op)));
            }
            Command::ReplaceForeignImage {
                doc,
                page,
                revision,
                id,
                bytes,
                reply,
            } => {
                let op = EditOp::ReplaceForeignImage {
                    page,
                    revision,
                    id,
                    bytes,
                };
                let _ = reply.send(self.editable(doc).and_then(|()| self.edit(doc, op)));
            }
            Command::PlaceImage {
                doc,
                page,
                revision,
                rect,
                bytes,
                reply,
            } => {
                let op = EditOp::PlaceImage {
                    page,
                    rect,
                    revision,
                    bytes,
                };
                let _ = reply.send(self.editable(doc).and_then(|()| self.edit(doc, op)));
            }
            Command::ListImages {
                doc,
                page,
                revision,
                reply,
            } => {
                let result = self
                    .doc_mut(doc)
                    .and_then(|open| crate::images::list_images(open, page, revision));
                let _ = reply.send(result);
            }
            Command::ListPageObjects {
                doc,
                page,
                revision,
                reply,
            } => {
                let result = self
                    .doc_mut(doc)
                    .and_then(|open| crate::images::list_page_objects(open, page, revision));
                let _ = reply.send(result);
            }
            Command::SetFieldValue {
                doc,
                page,
                revision,
                patch,
                reply,
            } => {
                let op = EditOp::SetFieldValue {
                    page,
                    revision,
                    patch,
                };
                let _ = reply.send(self.editable(doc).and_then(|()| self.edit(doc, op)));
            }
            Command::AddShape {
                doc,
                page,
                revision,
                spec,
                reply,
            } => {
                let op = EditOp::AddShape {
                    page,
                    revision,
                    spec,
                };
                let _ = reply.send(self.editable(doc).and_then(|()| self.edit(doc, op)));
            }
            Command::AddInk {
                doc,
                page,
                revision,
                spec,
                reply,
            } => {
                let op = EditOp::AddInk {
                    page,
                    revision,
                    spec,
                };
                let _ = reply.send(self.editable(doc).and_then(|()| self.edit(doc, op)));
            }
            Command::AddFreeText {
                doc,
                page,
                revision,
                spec,
                reply,
            } => {
                let op = EditOp::AddFreeText {
                    page,
                    revision,
                    spec,
                };
                let _ = reply.send(self.editable(doc).and_then(|()| self.edit(doc, op)));
            }
            Command::AddNote {
                doc,
                page,
                revision,
                spec,
                reply,
            } => {
                let op = EditOp::AddNote {
                    page,
                    revision,
                    spec,
                };
                let _ = reply.send(self.editable(doc).and_then(|()| self.edit(doc, op)));
            }
            Command::UpdateAnnotation {
                doc,
                page,
                revision,
                id,
                patch,
                reply,
            } => {
                let op = EditOp::UpdateAnnotation {
                    page,
                    revision,
                    id,
                    patch,
                };
                let _ = reply.send(self.editable(doc).and_then(|()| self.edit(doc, op)));
            }
            Command::DeleteAnnotation {
                doc,
                page,
                revision,
                id,
                reply,
            } => {
                let op = EditOp::DeleteAnnotation { page, revision, id };
                let _ = reply.send(self.editable(doc).and_then(|()| self.edit(doc, op)));
            }
            Command::ListAnnotations {
                doc,
                page,
                revision,
                reply,
            } => {
                let result = self
                    .doc_mut(doc)
                    .and_then(|open| crate::markup::list_annotations(open, page, revision));
                let _ = reply.send(result);
            }
            Command::ListFormFields {
                doc,
                page,
                revision,
                reply,
            } => {
                let result = self
                    .doc_mut(doc)
                    .and_then(|open| crate::forms::list_form_fields(open, page, revision));
                let _ = reply.send(result);
            }
            Command::FormInfo { doc, reply } => {
                let result = self.doc_mut(doc).and_then(crate::forms::form_info);
                let _ = reply.send(result);
            }
            Command::SelectText {
                doc,
                page,
                from,
                to,
                reply,
            } => {
                let _ = reply.send(
                    self.doc(doc)
                        .and_then(|open| crate::markup::select_text(open, page, from, to)),
                );
            }
            Command::Outline { doc, reply } => {
                let _ = reply.send(self.doc(doc).and_then(outline::outline));
            }
            Command::SignWithCertificate {
                doc,
                revision,
                p12_path,
                password,
                appearance,
                dest,
                reply,
            } => {
                let result = (|| {
                    self.editable(doc)?;
                    let target = canonical_or_raw(&dest);
                    if target == canonical_or_raw(&p12_path)
                        || self
                            .docs
                            .values()
                            .filter_map(|open| open.path.as_deref())
                            .any(|path| canonical_or_raw(path) == target)
                    {
                        return Err(CoreError::InvalidRequest(
                            "Choose a new path for the signed copy.".into(),
                        ));
                    }
                    let open = self.doc(doc)?;
                    if open.revision != revision {
                        return Err(CoreError::Stale);
                    }
                    signature::sign_copy(open, &p12_path, &password, appearance, &dest)?;
                    Ok(dest)
                })();
                let _ = reply.send(result);
            }
            Command::SignatureState { doc, reply } => {
                let _ = reply.send(self.doc(doc).map(signature::signature_state));
            }
            Command::SourceBuilds { doc, reply } => {
                let _ = reply.send(self.doc(doc).map(|d| d.source_builds));
            }
            Command::CompressSource { doc, reply } => {
                let result = self
                    .editable(doc)
                    .and_then(|()| self.doc(doc))
                    .and_then(compress::compress_source);
                let _ = reply.send(result);
            }
            Command::OpenPreview {
                source,
                source_revision,
                version,
                bytes,
                reply,
            } => {
                let _ = reply.send(self.open_preview(source, source_revision, version, bytes));
            }
            Command::SavePreview {
                preview,
                dest,
                reply,
            } => {
                if let Some(open) = self.docs.get_mut(&preview) {
                    open.invalidate_page_cache();
                }
                let _ = reply.send(self.save_preview(preview, dest));
            }
            #[cfg(feature = "test-hooks")]
            Command::SetTextEditFaults { doc, faults, reply } => {
                let _ = reply.send(self.doc(doc).map(|d| d.text_edit_hooks.set(faults)));
            }
            #[cfg(feature = "test-hooks")]
            Command::TextEditAttempts { doc, reply } => {
                let _ = reply.send(self.doc(doc).map(|d| d.text_edit_hooks.attempts()));
            }
        }
    }

    /// Applies an edit, then describes the document as it now is.
    fn edit(&mut self, id: DocId, op: EditOp) -> CoreResult<TextEditOutcome> {
        let open = self.docs.get_mut(&id).ok_or(CoreError::UnknownDoc(id.0))?;
        open.invalidate_page_cache();
        let notices = edit::apply_edit(self.pdfium, open, op, &*self.fonts)?;
        self.raster_cache
            .evict_stale_for_doc(id, &open.page_revisions);
        Ok(TextEditOutcome {
            info: open.info(id)?,
            notices,
        })
    }

    fn save(
        &mut self,
        id: DocId,
        dest: Option<PathBuf>,
        allow_signed_overwrite: bool,
    ) -> CoreResult<SaveOutcome> {
        let pdfium = self.pdfium;
        let open = self.doc_mut(id)?;
        let make_backup = dest.is_none() && open.backup_on_save;
        let Some(dest) = dest.or_else(|| open.path.clone()) else {
            return Err(CoreError::InvalidRequest(
                "this document has not been saved yet; use Save As".into(),
            ));
        };
        let mut clear_signatures = open.clear_signatures_on_save;
        let same_path = open
            .path
            .as_deref()
            .is_some_and(|path| canonical_or_raw(path) == canonical_or_raw(&dest));
        if let Some(path) = &open.path {
            // Refuse to overwrite a file we can no longer compare to the open document.
            let disk_stamp = compress::stamp(path);
            if same_path && disk_stamp.is_some() && disk_stamp != open.disk_stamp {
                return Err(CoreError::InvalidRequest(
                    "The original file changed on disk. Use Save As to save a copy.".into(),
                ));
            }
            let disk_bytes = compress::disk_bytes(path, open.disk_stamp).ok().flatten();
            if disk_stamp.is_some() && same_path && disk_bytes.is_none() {
                return Err(CoreError::Io(
                    "The original PDF could not be read to check its signatures. Use Save As to save a copy.".into(),
                ));
            }
            if let Some(bytes) = disk_bytes {
                let state = sign::signature_state(&bytes, open.password.as_deref());
                let signed = matches!(state, sign::SignatureState::Signed(_));
                let unknown = state == sign::SignatureState::Unreadable;
                if (signed || unknown) && open.state == open.saved_state {
                    if !same_path {
                        save::write_atomic(&dest, &bytes, false)?;
                        open.disk_stamp = compress::stamp(&dest);
                        open.path = Some(dest.clone());
                        open.save_generation += 1;
                    }
                    return Ok(SaveOutcome {
                        path: dest,
                        backup: None,
                        encryption_dropped: false,
                    });
                }
                if same_path && (unknown || (signed && !allow_signed_overwrite)) {
                    return Err(CoreError::InvalidRequest(
                        "Use Save As to preserve the original PDF and its signatures.".into(),
                    ));
                }
                clear_signatures |= signed;
            }
        }
        let outcome = save::persist(
            pdfium,
            open,
            dest,
            make_backup,
            clear_signatures,
            same_path && allow_signed_overwrite,
        )?;
        let revs = open.page_revisions.clone();
        self.raster_cache.evict_stale_for_doc(id, &revs);
        Ok(outcome)
    }

    /// Loads compressed bytes as a read-only preview of `source` (R15). Every check runs
    /// before the preview is registered; the source is only read.
    fn open_preview(
        &mut self,
        source: DocId,
        source_revision: u64,
        version: Option<SourceVersion>,
        bytes: Vec<u8>,
    ) -> CoreResult<DocInfo> {
        self.editable(source)?;
        let pdfium = self.pdfium;
        let src = self.doc(source)?;
        let preview = compress::open_preview(pdfium, source, src, source_revision, version, bytes)?;
        self.insert(preview)
    }

    /// Writes a preview's exact bytes to `dest` (never over an open document's file) while
    /// its source still shows the revision it was made from. No document changes.
    fn save_preview(&self, preview: DocId, dest: PathBuf) -> CoreResult<SaveOutcome> {
        let Some(p) = self
            .docs
            .get(&preview)
            .ok_or(CoreError::UnknownDoc(preview.0))?
            .preview
            .as_ref()
        else {
            return Err(CoreError::InvalidRequest(
                "this document is not a compressed preview".into(),
            ));
        };
        let current = self
            .docs
            .get(&p.source)
            .is_some_and(|src| SourceVersion::of(src) == p.version);
        if !current {
            return Err(CoreError::Stale);
        }
        let target = canonical_or_raw(&dest);
        let replaces_open = self
            .docs
            .values()
            .filter_map(|open| open.path.as_deref())
            .any(|path| canonical_or_raw(path) == target);
        if replaces_open {
            return Err(CoreError::InvalidRequest(
                compress::REPLACES_OPEN_DOCUMENT.into(),
            ));
        }
        save::write_atomic(&dest, &p.bytes, false)?;
        Ok(SaveOutcome {
            path: dest,
            backup: None,
            encryption_dropped: p.source_encrypted,
        })
    }

    fn open(&mut self, path: &Path, password: Option<&str>) -> CoreResult<DocInfo> {
        let opened = open_document(self.pdfium, path, password)?;
        self.insert(opened)
    }

    fn prepare_markdown_rebuild(
        &mut self,
        id: DocId,
        revision: u64,
        selection: &[u32],
        wants_assets: bool,
    ) -> CoreResult<MarkdownSource> {
        self.editable(id)?;
        let pdfium = self.pdfium;
        let open = self.doc(id)?;
        if open.revision != revision {
            return Err(CoreError::Stale);
        }
        let pages = pages::validate_pages(selection, open.doc.pages().len() as u32)?;
        let layout = {
            let first = open
                .doc
                .pages()
                .get(pages[0] as PdfPageIndex)
                .map_err(|e| CoreError::Pdfium(format!("{e:?}")))?;
            let frame = PageFrame::of(&first)?;
            let width = frame.displayed_width();
            let height = frame.displayed_height();
            pages::check_page_size(width, height)?;
            let text = first.text().ok();
            let segments = text.as_ref().map(PdfPageText::segments);
            let bounds = segments
                .iter()
                .flat_map(|s| s.iter())
                .map(|s| frame.to_displayed_rect(&s.bounds()));
            markdown_pdf::PageLayout::new(width, height, bounds)
        };
        let assets = if wants_assets {
            crate::conversion::markdown_assets(pdfium, open, revision, pages.clone())?
        } else {
            Vec::new()
        };
        Ok(MarkdownSource {
            layout,
            assets,
            pages,
        })
    }

    fn commit_markdown_rebuild(
        &mut self,
        id: DocId,
        revision: u64,
        pages: Vec<u32>,
        bytes: Vec<u8>,
        replace: bool,
    ) -> CoreResult<DocInfo> {
        self.editable(id)?;
        if self.doc(id)?.revision != revision {
            return Err(CoreError::Stale);
        }
        let pdfium = self.pdfium;
        let generated = pdfium
            .load_pdf_from_byte_vec(bytes, None)
            .map_err(|e| CoreError::Pdfium(format!("{e:?}")))?;
        if !replace {
            let mut created = OpenDoc::new(generated, None, false, None);
            created.state = created.next_state;
            created.next_state += 1;
            return self.insert_untitled(created);
        }

        let open = self.doc_mut(id)?;
        let before = save::serialize(&open.doc)?;
        let snapshot = open.reload(pdfium, before.clone())?;
        let mut candidate = OpenDoc::new(snapshot, None, open.encrypted, None);
        // Insert at the first selected index. Unselected pages retain their
        // relative order, even when the selection contains gaps.
        let insert_count = generated.pages().len() as u32;
        pages::insert_pages_from(&mut candidate, pages[0], &generated)?;
        let shifted: Vec<_> = pages
            .into_iter()
            .map(|index| index + insert_count)
            .collect();
        pages::delete_pages(&mut candidate, &shifted)?;
        open.invalidate_page_cache();
        open.doc = candidate.doc;
        edit::record_edit(open, before);
        let info = open.info(id)?;
        self.raster_cache.evict_doc(id);
        Ok(info)
    }

    /// Creates an untitled document numbered with the smallest `n ≥ 1` that no open,
    /// still unsaved document holds.
    fn new_document(&mut self, width_pt: f32, height_pt: f32, pages: u32) -> CoreResult<DocInfo> {
        let created = document::new_document(self.pdfium, width_pt, height_pt, pages)?;
        self.insert_untitled(created)
    }

    fn insert_untitled(&mut self, mut created: OpenDoc) -> CoreResult<DocInfo> {
        let held: Vec<u32> = self
            .docs
            .values()
            .filter(|open| open.path.is_none())
            .filter_map(|open| open.untitled)
            .collect();
        created.untitled = (1..).find(|n| !held.contains(n));
        self.insert(created)
    }

    /// Registers a document under the next id and describes it.
    fn insert(&mut self, opened: OpenDoc) -> CoreResult<DocInfo> {
        let id = DocId(self.next_id);
        let info = opened.info(id)?;
        self.next_id += 1;
        self.docs.insert(id, opened);
        Ok(info)
    }
}

/// `path` with symlinks and `..` resolved when it exists, else as given.
fn canonical_or_raw(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Held by the worker thread: however it ends, nothing is left waiting on it.
struct ExitGuard(Arc<Scheduler>);

impl Drop for ExitGuard {
    fn drop(&mut self) {
        self.0.abandon();
    }
}

struct WorkerGuard {
    scheduler: Arc<Scheduler>,
}

impl Drop for WorkerGuard {
    fn drop(&mut self) {
        self.scheduler.close();
    }
}

/// Handle to the PDFium worker thread. Cheap to clone; usable from any thread.
#[derive(Clone)]
pub struct DocWorker {
    guard: Arc<WorkerGuard>,
}

impl DocWorker {
    pub const PRIORITY_CONTROL: u8 = 0;
    pub const PRIORITY_VISIBLE: u8 = 1;
    pub const PRIORITY_THUMBNAIL: u8 = 2;
    pub const PRIORITY_PREFETCH: u8 = 3;
    pub const PRIORITY_BACKGROUND: u8 = 4;

    /// Starts the worker thread, loading PDFium from `pdfium_lib_dir`, with the platform's
    /// installed fonts. Returns once the library is bound (or failed to bind).
    pub fn spawn(pdfium_lib_dir: &Path) -> CoreResult<DocWorker> {
        Self::spawn_with_fonts(pdfium_lib_dir, fonts::system_source())
    }

    /// As [`DocWorker::spawn`], finding installed fonts in `fonts` instead.
    pub fn spawn_with_fonts(
        pdfium_lib_dir: &Path,
        fonts: Box<dyn fonts::SystemFontSource>,
    ) -> CoreResult<DocWorker> {
        let lib_path = Pdfium::pdfium_platform_library_name_at_path(pdfium_lib_dir);
        let scheduler = Arc::new(Scheduler::new());
        let worker_scheduler = Arc::clone(&scheduler);
        let (ready_tx, ready_rx) = sync_channel::<CoreResult<()>>(1);

        thread::Builder::new()
            .name("pdfium-worker".into())
            .spawn(move || {
                let _exit = ExitGuard(Arc::clone(&worker_scheduler));
                let bindings = match Pdfium::bind_to_library(&lib_path) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = ready_tx.send(Err(CoreError::Pdfium(format!("{e:?}"))));
                        return;
                    }
                };
                // Leaked so documents can be `PdfDocument<'static>`; the worker
                // lives for the whole process anyway.
                let pdfium: &'static Pdfium = Box::leak(Box::new(Pdfium::new(bindings)));
                let _ = ready_tx.send(Ok(()));

                let mut state = State {
                    pdfium,
                    docs: HashMap::new(),
                    next_id: 1,
                    fonts,
                    raster_cache: render::PageRasterCache::new(render::PAGE_RASTER_CACHE_BYTES),
                };
                while let Some(cmd) = worker_scheduler.pop() {
                    state.handle(cmd);
                    // After the reply: bound what source snapshots keep across documents.
                    document::trim_source_caches(
                        state.docs.values_mut().map(|open| &mut open.source_cache),
                        document::SOURCE_CACHE_BUDGET_BYTES,
                    );
                }
                // Drop documents before exiting the thread.
                state.docs.clear();
            })
            .map_err(|e| CoreError::Io(e.to_string()))?;

        ready_rx.recv().map_err(|_| CoreError::WorkerGone)??;
        Ok(DocWorker {
            guard: Arc::new(WorkerGuard { scheduler }),
        })
    }

    fn call<T>(&self, make: impl FnOnce(Reply<T>) -> Command) -> CoreResult<T> {
        self.call_with_gen(None, make)
    }

    fn call_with_gen<T>(
        &self,
        gen: Option<(Arc<AtomicU64>, u64)>,
        make: impl FnOnce(Reply<T>) -> Command,
    ) -> CoreResult<T> {
        let (reply_tx, reply_rx) = channel();
        self.guard.scheduler.push(make(reply_tx), gen);
        reply_rx.recv().map_err(|_| CoreError::WorkerGone)?
    }

    pub fn open(&self, path: PathBuf, password: Option<String>) -> CoreResult<DocInfo> {
        self.call(|reply| Command::Open {
            path,
            password,
            reply,
        })
    }

    /// Creates an unsaved document of `pages` blank pages of the given size (see
    /// [`crate::MIN_PAGE_PT`], [`crate::MAX_PAGE_PT`], [`crate::MAX_NEW_DOCUMENT_PAGES`]).
    /// Its `path` is `None` and its title `Untitled` / `Untitled {n}` until Save As.
    pub fn new_document(&self, width_pt: f32, height_pt: f32, pages: u32) -> CoreResult<DocInfo> {
        self.call(|reply| Command::NewDocument {
            width_pt,
            height_pt,
            pages,
            reply,
        })
    }

    /// Reflows edited Markdown using the first selected page's geometry.
    /// Layout runs on the calling thread. The source revision is checked before
    /// extracting its assets and again before applying or opening the result.
    pub fn rebuild_markdown(
        &self,
        doc: DocId,
        revision: u64,
        pages: Vec<u32>,
        markdown: String,
        replace: bool,
    ) -> CoreResult<DocInfo> {
        let wants_assets = markdown_pdf::validate(&markdown)?;
        let source = self.call(|reply| Command::PrepareMarkdownRebuild {
            doc,
            revision,
            pages,
            wants_assets,
            reply,
        })?;
        let bytes = markdown_pdf::render(&markdown, source.layout, source.assets)?;
        self.call(|reply| Command::CommitMarkdownRebuild {
            doc,
            revision,
            pages: source.pages,
            bytes,
            replace,
            reply,
        })
    }

    pub fn close(&self, doc: DocId) -> CoreResult<()> {
        self.call(|reply| Command::Close { doc, reply })
    }

    pub fn info(&self, doc: DocId) -> CoreResult<DocInfo> {
        self.call(|reply| Command::Info { doc, reply })
    }

    /// Renders one tile as raw RGB pixels on the worker thread; see [`TileRequest`].
    pub fn render_tile_raw(&self, req: TileRequest) -> CoreResult<RawImage> {
        self.render_tile_raw_with_priority(req, Self::PRIORITY_VISIBLE, None)
    }

    /// Renders one tile as raw RGB pixels with explicit scheduling priority and optional
    /// viewport generation cancellation token.
    pub fn render_tile_raw_with_priority(
        &self,
        req: TileRequest,
        priority: u8,
        gen: Option<(Arc<AtomicU64>, u64)>,
    ) -> CoreResult<RawImage> {
        self.call_with_gen(gen, |reply| Command::RenderTileRaw {
            req,
            priority: Priority::from_u8(priority),
            reply,
        })
    }

    /// Renders one tile as PNG bytes (encoding off-worker); see [`TileRequest`].
    pub fn render_tile(&self, req: TileRequest) -> CoreResult<Vec<u8>> {
        let raw = self.render_tile_raw(req)?;
        render::encode_png_fast(&raw)
    }

    /// Renders a whole page as raw RGB pixels with its longest side equal to `max_px`.
    pub fn render_thumbnail_raw(&self, doc: DocId, page: u32, max_px: u32) -> CoreResult<RawImage> {
        self.render_thumbnail_raw_with_priority(doc, page, max_px, Self::PRIORITY_THUMBNAIL, None)
    }

    /// Renders a whole page as raw RGB pixels with explicit scheduling priority and optional
    /// generation cancellation token.
    pub fn render_thumbnail_raw_with_priority(
        &self,
        doc: DocId,
        page: u32,
        max_px: u32,
        priority: u8,
        gen: Option<(Arc<AtomicU64>, u64)>,
    ) -> CoreResult<RawImage> {
        self.call_with_gen(gen, |reply| Command::RenderThumbnailRaw {
            doc,
            page,
            max_px,
            priority: Priority::from_u8(priority),
            reply,
        })
    }

    /// Renders a whole page as PNG (encoding off-worker) with its longest side equal to `max_px`.
    pub fn render_thumbnail(&self, doc: DocId, page: u32, max_px: u32) -> CoreResult<Vec<u8>> {
        let raw = self.render_thumbnail_raw(doc, page, max_px)?;
        render::encode_png_fast(&raw)
    }

    pub(crate) fn verify_raster_candidate(
        &self,
        doc: DocId,
        version: SourceVersion,
        bytes: Vec<u8>,
    ) -> CoreResult<Option<Vec<u8>>> {
        self.call(|reply| Command::VerifyRasterCandidate {
            doc,
            version,
            bytes,
            reply,
        })
    }

    pub(crate) fn raster_page(
        &self,
        doc: DocId,
        page: u32,
        dpi: u32,
        version: SourceVersion,
    ) -> CoreResult<render::RasterPage> {
        self.call(|reply| Command::RasterPage {
            doc,
            page,
            dpi,
            version,
            reply,
        })
    }

    pub fn ocr_pages(&self, doc: DocId, revision: u64) -> CoreResult<OcrPageList> {
        self.call(|reply| Command::OcrPages {
            doc,
            revision,
            reply,
        })
    }

    pub fn ocr_raster(
        &self,
        doc: DocId,
        source: OcrSourceVersion,
        page: u32,
    ) -> CoreResult<OcrRaster> {
        self.ocr_raster_capped(doc, source, page, None)
    }

    /// [`Self::ocr_raster`] no finer than `max_dpi`, for a caller that opted into less detail.
    pub fn ocr_raster_capped(
        &self,
        doc: DocId,
        source: OcrSourceVersion,
        page: u32,
        max_dpi: Option<u32>,
    ) -> CoreResult<OcrRaster> {
        self.call(|reply| Command::OcrRaster {
            doc,
            source,
            page,
            max_dpi,
            reply,
        })
    }

    pub fn scan_edit_pages(&self, doc: DocId, revision: u64) -> CoreResult<OcrPageList> {
        self.call(|reply| Command::ScanEditPages {
            doc,
            revision,
            reply,
        })
    }

    pub fn scan_edit_source(
        &self,
        doc: DocId,
        revision: u64,
        page: u32,
    ) -> CoreResult<OcrSourceVersion> {
        self.call(|reply| Command::ScanEditSource {
            doc,
            revision,
            page,
            reply,
        })
    }

    pub fn scan_edit_raster(
        &self,
        doc: DocId,
        revision: u64,
        page: u32,
    ) -> CoreResult<(OcrSourceVersion, OcrRaster)> {
        self.call(|reply| Command::ScanEditRaster {
            doc,
            revision,
            page,
            reply,
        })
    }

    pub fn prepare_scan_lines(
        &self,
        doc: DocId,
        source: OcrSourceVersion,
        page: u32,
        lines: Vec<::ocr::OcrLine>,
        cancelled: Arc<AtomicBool>,
    ) -> CoreResult<Vec<ScanLineTarget>> {
        self.call(|reply| Command::PrepareScanLines {
            doc,
            source,
            page,
            lines,
            cancelled,
            reply,
        })
    }

    pub fn scan_line_crop(
        &self,
        doc: DocId,
        target: ScanLineTarget,
    ) -> CoreResult<image::RgbImage> {
        self.call(|reply| Command::ScanLineCrop { doc, target, reply })
    }

    pub fn reconstruct_scan_line(
        &self,
        doc: DocId,
        target: ScanLineTarget,
        helper: PathBuf,
        model: PathBuf,
        cancelled: Arc<AtomicBool>,
    ) -> CoreResult<Vec<u8>> {
        let prep = self.call(|reply| Command::PrepareReconstructScanLine {
            doc,
            target: target.clone(),
            cancelled: cancelled.clone(),
            reply,
        })?;
        match prep {
            scan_edit::ReconstructPrep::Cached(png) => Ok(png),
            scan_edit::ReconstructPrep::Crop(job) => {
                scan_edit::finish_reconstruct(&target, job, &helper, &model, &cancelled)
            }
        }
    }

    pub fn preview_scan_line(
        &self,
        doc: DocId,
        target: ScanLineTarget,
        content: serde_json::Value,
        rect: Option<crate::RectPt>,
    ) -> CoreResult<LayoutPreview> {
        self.call(|reply| Command::PreviewScanLine {
            doc,
            target,
            content,
            rect,
            reply,
        })
    }

    pub fn commit_scan_line(
        &self,
        doc: DocId,
        target: ScanLineTarget,
        content: serde_json::Value,
        rect: Option<crate::RectPt>,
        cancelled: Arc<AtomicBool>,
    ) -> CoreResult<TextEditOutcome> {
        self.call(|reply| Command::CommitScanLine {
            doc,
            target,
            content,
            rect,
            cancelled,
            reply,
        })
    }

    pub fn commit_searchable(
        &self,
        doc: DocId,
        source: OcrSourceVersion,
        pages: Vec<OcrPageResult>,
        cancelled: Arc<AtomicBool>,
    ) -> CoreResult<DocInfo> {
        self.call(|reply| Command::CommitSearchable {
            doc,
            source,
            pages,
            cancelled,
            reply,
        })
    }

    /// Case-insensitive text search; one hit per occurrence, in page order.
    /// A blank query yields no hits.
    pub fn search(&self, doc: DocId, query: String) -> CoreResult<Vec<SearchHit>> {
        self.call(|reply| Command::Search { doc, query, reply })
    }

    /// Detects text blocks on a page without modifying the document.
    pub fn prepare_markdown(
        &self,
        doc: DocId,
        revision: u64,
        pages: Vec<u32>,
    ) -> CoreResult<String> {
        self.prepare_markdown_with_ocr(doc, revision, pages, Vec::new())
    }

    /// Use recognized lines for image-only pages without editing the source PDF.
    pub fn prepare_markdown_with_ocr(
        &self,
        doc: DocId,
        revision: u64,
        pages: Vec<u32>,
        recognized: Vec<OcrPageResult>,
    ) -> CoreResult<String> {
        self.call(|reply| Command::PrepareMarkdown {
            doc,
            revision,
            pages,
            recognized,
            reply,
        })
    }

    pub fn export_conversion(
        &self,
        doc: DocId,
        revision: u64,
        pages: Vec<u32>,
        format: ConversionFormat,
        dest: PathBuf,
        markdown: Option<String>,
    ) -> CoreResult<()> {
        self.call(|reply| Command::ExportConversion {
            doc,
            revision,
            pages,
            format,
            dest,
            markdown,
            reply,
        })
    }

    pub fn text_blocks(&self, doc: DocId, page: u32) -> CoreResult<Vec<TextBlock>> {
        self.call(|reply| Command::TextBlocks { doc, page, reply })
    }

    /// The grids of text cells on `page`; every cell's `block` is a block from `text_blocks`.
    pub fn text_tables(&self, doc: DocId, page: u32) -> CoreResult<Vec<TextTable>> {
        self.call(|reply| Command::TextTables { doc, page, reply })
    }

    /// Replaces one unique, complete text instruction using the existing simple font.
    /// The candidate is verified before becoming visible or entering undo history.
    pub fn replace_text_show(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
        expected: String,
        replacement: String,
    ) -> CoreResult<DocInfo> {
        self.call(|reply| Command::Edit {
            doc,
            op: EditOp::ReplaceText {
                page,
                revision,
                selection: crate::text::replace::Selection::UniqueText(expected),
                replacement,
            },
            reply,
        })
    }

    /// Replaces a supported block returned by `text_blocks` for this page revision.
    /// Pass each paragraph's text joined by a newline, preserving run lengths and spacing.
    /// All supported text instructions in the block are verified and committed as one edit.
    pub fn replace_text_block(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
        block: u32,
        replacement: String,
    ) -> CoreResult<DocInfo> {
        self.call(|reply| Command::Edit {
            doc,
            op: EditOp::ReplaceText {
                page,
                revision,
                selection: crate::text::replace::Selection::Block(block),
                replacement,
            },
            reply,
        })
    }

    /// Replaces a block returned by `text_blocks` for this page revision with `content`, a
    /// ProseMirror document, as one undoable edit. The block's source text is blanked and the
    /// new text is laid out in its place, in the page's font when it can draw every character,
    /// else the same family from the system, else a bundled one (each substitution comes back
    /// as a notice). Content equal to the block's is not an edit. A revision other than the
    /// document's is refused as [`CoreError::Stale`].
    pub fn edit_text_block(
        &self,
        doc: DocId,
        page: u32,
        block: u32,
        revision: u64,
        content: serde_json::Value,
    ) -> CoreResult<TextEditOutcome> {
        self.edit_text_block_in(doc, page, block, revision, content, None)
    }

    /// Like [`Self::edit_text_block`], laying the text out in `frame` (displayed points,
    /// clamped to the page) instead of the block's own rect. A move with unchanged text is an
    /// edit; an unchanged frame with unchanged text is not.
    pub fn edit_text_block_framed(
        &self,
        doc: DocId,
        page: u32,
        block: u32,
        revision: u64,
        content: serde_json::Value,
        frame: crate::RectPt,
    ) -> CoreResult<TextEditOutcome> {
        self.edit_text_block_in(doc, page, block, revision, content, Some(frame))
    }

    /// The shared form used by the desktop command, where the frame is optional.
    pub fn edit_text_block_in(
        &self,
        doc: DocId,
        page: u32,
        block: u32,
        revision: u64,
        content: serde_json::Value,
        frame: Option<crate::RectPt>,
    ) -> CoreResult<TextEditOutcome> {
        self.call(|reply| Command::EditText {
            doc,
            page,
            block,
            revision,
            content,
            frame,
            reply,
        })
    }

    /// Replaces a block that is only flagged "text the editor cannot rewrite yet" (it cannot be
    /// mapped to one drawing instruction): its page objects are removed through PDFium and
    /// `content` is written as a text box at the block's place, as one undoable edit. Empty
    /// content deletes the block. Other blocks are refused.
    pub fn replace_unmapped_block(
        &self,
        doc: DocId,
        page: u32,
        block: u32,
        revision: u64,
        content: serde_json::Value,
    ) -> CoreResult<TextEditOutcome> {
        self.replace_unmapped_block_in(doc, page, block, revision, content, None)
    }

    /// Like [`Self::replace_unmapped_block`], writing the text into `frame` (displayed points,
    /// kept on the page) instead of the default box.
    pub fn replace_unmapped_block_framed(
        &self,
        doc: DocId,
        page: u32,
        block: u32,
        revision: u64,
        content: serde_json::Value,
        frame: crate::RectPt,
    ) -> CoreResult<TextEditOutcome> {
        self.replace_unmapped_block_in(doc, page, block, revision, content, Some(frame))
    }

    /// The shared form used by the desktop command, where the frame is optional.
    pub fn replace_unmapped_block_in(
        &self,
        doc: DocId,
        page: u32,
        block: u32,
        revision: u64,
        content: serde_json::Value,
        frame: Option<crate::RectPt>,
    ) -> CoreResult<TextEditOutcome> {
        self.call(|reply| Command::ReplaceUnmapped {
            doc,
            page,
            block,
            revision,
            content,
            frame,
            reply,
        })
    }

    /// Inserts a new searchable text box as one undoable edit, in displayed points.
    pub fn insert_text_block(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
        rect: crate::RectPt,
        content: serde_json::Value,
    ) -> CoreResult<TextEditOutcome> {
        self.call(|reply| Command::InsertText {
            doc,
            page,
            revision,
            rect,
            content,
            reply,
        })
    }

    /// Draws a signature image (PNG bytes) on `page`, filling `rect` (displayed points, top-left
    /// origin), as one undoable edit. A revision other than the document's is refused as
    /// [`CoreError::Stale`]; an empty, corrupt or oversized image, or a rectangle off the page,
    /// as `InvalidRequest`. Nothing outside `rect` changes, on this page or any other.
    pub fn place_signature(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
        rect: crate::RectPt,
        png: Vec<u8>,
    ) -> CoreResult<TextEditOutcome> {
        self.call(|reply| Command::PlaceSignature {
            doc,
            page,
            revision,
            rect,
            png,
            reply,
        })
    }

    /// Returns session stamp positions on the current page and its neighbors.
    pub fn signature_stamps(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
    ) -> CoreResult<Vec<crate::StampPosition>> {
        self.call(|reply| Command::SignatureStamps {
            doc,
            page,
            revision,
            reply,
        })
    }

    /// Adjusts or removes a stamp identified by the revision returned when it was placed.
    pub fn revise_signature(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
        stamp: u64,
        rect: Option<crate::RectPt>,
    ) -> CoreResult<DocInfo> {
        self.call(|reply| Command::ReviseSignature {
            doc,
            page,
            revision,
            stamp,
            rect,
            reply,
        })
    }

    /// Previews the layout at the given revision without changing the document or history.
    pub fn preview_text_box(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
        rect: crate::RectPt,
        content: serde_json::Value,
    ) -> CoreResult<LayoutPreview> {
        self.call(|reply| Command::PreviewBox {
            doc,
            page,
            revision,
            rect,
            content,
            reply,
        })
    }

    pub fn preview_text_layout(
        &self,
        doc: DocId,
        page: u32,
        block: u32,
        revision: u64,
        content: serde_json::Value,
    ) -> CoreResult<LayoutPreview> {
        self.preview_text_layout_in(doc, page, block, revision, content, None)
    }

    /// Like [`Self::preview_text_layout`] for the text laid out in `frame`.
    pub fn preview_text_layout_framed(
        &self,
        doc: DocId,
        page: u32,
        block: u32,
        revision: u64,
        content: serde_json::Value,
        frame: crate::RectPt,
    ) -> CoreResult<LayoutPreview> {
        self.preview_text_layout_in(doc, page, block, revision, content, Some(frame))
    }

    /// The shared form used by the desktop command, where the frame is optional.
    pub fn preview_text_layout_in(
        &self,
        doc: DocId,
        page: u32,
        block: u32,
        revision: u64,
        content: serde_json::Value,
        frame: Option<crate::RectPt>,
    ) -> CoreResult<LayoutPreview> {
        self.call(|reply| Command::PreviewText {
            doc,
            page,
            block,
            revision,
            content,
            frame,
            reply,
        })
    }

    /// Saves over the document's own file, making a one-time `<file>.bak` first when it was
    /// opened from a file. A new document that has never been saved is refused (use Save As).
    pub fn save(&self, doc: DocId) -> CoreResult<SaveOutcome> {
        self.call(|reply| Command::Save {
            doc,
            dest: None,
            allow_signed_overwrite: false,
            reply,
        })
    }

    /// Saves to `dest` (no backup); the document's path becomes `dest`.
    pub fn save_as(&self, doc: DocId, dest: PathBuf) -> CoreResult<SaveOutcome> {
        self.save_as_confirmed(doc, dest, false)
    }

    /// Saves after the user explicitly confirmed invalidating the original signature.
    pub fn save_as_confirmed(
        &self,
        doc: DocId,
        dest: PathBuf,
        allow_signed_overwrite: bool,
    ) -> CoreResult<SaveOutcome> {
        self.call(|reply| Command::Save {
            doc,
            dest: Some(dest),
            allow_signed_overwrite,
            reply,
        })
    }

    /// Deletes the given pages (0-based, any order). At least one page must remain.
    pub fn delete_pages(&self, doc: DocId, pages: Vec<u32>) -> CoreResult<DocInfo> {
        self.call(|reply| Command::Edit {
            doc,
            op: EditOp::Delete { pages },
            reply,
        })
    }

    /// Adds quarter_turns × 90° clockwise to each page's /Rotate (any i32; normalised mod 4).
    pub fn rotate_pages(
        &self,
        doc: DocId,
        pages: Vec<u32>,
        quarter_turns: i32,
    ) -> CoreResult<DocInfo> {
        self.call(|reply| Command::Edit {
            doc,
            op: EditOp::Rotate {
                pages,
                quarter_turns,
            },
            reply,
        })
    }

    /// Moves `pages` (kept in ascending order) so the first lands at index `to` of the result.
    pub fn move_pages(&self, doc: DocId, pages: Vec<u32>, to: u32) -> CoreResult<DocInfo> {
        self.call(|reply| Command::Edit {
            doc,
            op: EditOp::Move { pages, to },
            reply,
        })
    }

    /// Inserts an unrotated blank page of the given size before index `at` (at == count appends).
    pub fn insert_blank_page(
        &self,
        doc: DocId,
        at: u32,
        width_pt: f32,
        height_pt: f32,
    ) -> CoreResult<DocInfo> {
        self.call(|reply| Command::Edit {
            doc,
            op: EditOp::InsertBlank {
                at,
                width_pt,
                height_pt,
            },
            reply,
        })
    }

    /// Inserts every page of `source` before index `at` (at == count appends = merge).
    pub fn insert_pages_from_file(
        &self,
        doc: DocId,
        at: u32,
        source: PathBuf,
        password: Option<String>,
    ) -> CoreResult<DocInfo> {
        self.call(|reply| Command::Edit {
            doc,
            op: EditOp::InsertFromFile {
                at,
                source,
                password,
            },
            reply,
        })
    }

    /// Writes `pages` (ascending document order) to a new PDF at `dest` atomically. Does not change `doc`.
    pub fn extract_pages(&self, doc: DocId, pages: Vec<u32>, dest: PathBuf) -> CoreResult<PathBuf> {
        self.call(|reply| Command::Extract {
            doc,
            pages,
            dest,
            reply,
        })
    }

    /// Steps back one edit; returns the unchanged info when there is nothing to undo.
    pub fn undo(&self, doc: DocId) -> CoreResult<DocInfo> {
        self.call(|reply| Command::Undo { doc, reply })
    }

    /// Re-applies the last undone edit; returns the unchanged info when there is none.
    pub fn redo(&self, doc: DocId) -> CoreResult<DocInfo> {
        self.call(|reply| Command::Redo { doc, reply })
    }

    /// Sets the total undo+redo memory budget, evicting the oldest undo steps now
    /// if over it (the newest one is always kept).
    pub fn set_undo_budget(&self, doc: DocId, bytes: usize) -> CoreResult<()> {
        self.call(|reply| Command::SetUndoBudget { doc, bytes, reply })
    }

    /// The bookmark tree (empty when the document has none). Capped at
    /// `MAX_OUTLINE_ITEMS` items and `MAX_OUTLINE_DEPTH` levels.
    /// Adds a text-markup annotation as one undoable edit (see `markup::add_markup`).
    pub fn add_markup(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
        spec: crate::MarkupSpec,
    ) -> CoreResult<TextEditOutcome> {
        self.call(|reply| Command::AddMarkup {
            doc,
            page,
            revision,
            spec,
            reply,
        })
    }

    /// Draws a PNG or JPEG on `page` filling `rect` (displayed points) as one undoable edit.
    pub fn place_image(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
        rect: crate::RectPt,
        bytes: Vec<u8>,
    ) -> CoreResult<TextEditOutcome> {
        self.call(|reply| Command::PlaceImage {
            doc,
            page,
            revision,
            rect,
            bytes,
            reply,
        })
    }

    /// Moves or resizes an added image to `rect`, or deletes it when `rect` is `None`.
    pub fn revise_image(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
        id: String,
        rect: Option<crate::RectPt>,
    ) -> CoreResult<TextEditOutcome> {
        self.call(|reply| Command::ReviseImage {
            doc,
            page,
            revision,
            id,
            rect,
            reply,
        })
    }

    pub fn revise_foreign_object(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
        id: String,
        change: crate::ForeignObjectChange,
    ) -> CoreResult<TextEditOutcome> {
        self.call(|reply| Command::ReviseForeignObject {
            doc,
            page,
            revision,
            id,
            change,
            reply,
        })
    }

    /// Swaps an added image's picture, keeping its centre and width.
    pub fn replace_image(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
        id: String,
        bytes: Vec<u8>,
    ) -> CoreResult<TextEditOutcome> {
        self.call(|reply| Command::ReplaceImage {
            doc,
            page,
            revision,
            id,
            bytes,
            reply,
        })
    }

    pub fn replace_foreign_image(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
        id: String,
        bytes: Vec<u8>,
    ) -> CoreResult<TextEditOutcome> {
        self.call(|reply| Command::ReplaceForeignImage {
            doc,
            page,
            revision,
            id,
            bytes,
            reply,
        })
    }

    /// The images this editor placed on `page`, in content order.
    pub fn list_images(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
    ) -> CoreResult<Vec<crate::PageImage>> {
        self.call(|reply| Command::ListImages {
            doc,
            page,
            revision,
            reply,
        })
    }

    pub fn list_page_objects(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
    ) -> CoreResult<Vec<crate::PageObjectInfo>> {
        self.call(|reply| Command::ListPageObjects {
            doc,
            page,
            revision,
            reply,
        })
    }

    /// Fills a form field as one undoable edit (the value and every widget's appearance).
    pub fn set_field_value(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
        patch: crate::FieldPatch,
    ) -> CoreResult<TextEditOutcome> {
        self.call(|reply| Command::SetFieldValue {
            doc,
            page,
            revision,
            patch,
            reply,
        })
    }

    /// Adds a shape as one undoable edit.
    pub fn add_shape(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
        spec: crate::ShapeSpec,
    ) -> CoreResult<TextEditOutcome> {
        self.call(|reply| Command::AddShape {
            doc,
            page,
            revision,
            spec,
            reply,
        })
    }

    /// Adds a freehand drawing (strokes in one annotation) as one undoable edit.
    pub fn add_ink(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
        spec: crate::InkSpec,
    ) -> CoreResult<TextEditOutcome> {
        self.call(|reply| Command::AddInk {
            doc,
            page,
            revision,
            spec,
            reply,
        })
    }

    /// Adds a free-text box with an embedded font as one undoable edit.
    pub fn add_free_text(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
        spec: crate::FreeTextSpec,
    ) -> CoreResult<TextEditOutcome> {
        self.call(|reply| Command::AddFreeText {
            doc,
            page,
            revision,
            spec,
            reply,
        })
    }

    /// Adds a sticky note with a linked popup as one undoable edit.
    pub fn add_note(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
        spec: crate::NoteSpec,
    ) -> CoreResult<TextEditOutcome> {
        self.call(|reply| Command::AddNote {
            doc,
            page,
            revision,
            spec,
            reply,
        })
    }

    /// Changes an annotation this editor made (move, resize, recolour, text) as one undoable edit.
    pub fn update_annotation(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
        id: u32,
        patch: crate::AnnotationPatch,
    ) -> CoreResult<TextEditOutcome> {
        self.call(|reply| Command::UpdateAnnotation {
            doc,
            page,
            revision,
            id,
            patch,
            reply,
        })
    }

    /// Deletes annotation `id` (its object number) with its popup and replies, as one undoable edit.
    pub fn delete_annotation(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
        id: u32,
    ) -> CoreResult<TextEditOutcome> {
        self.call(|reply| Command::DeleteAnnotation {
            doc,
            page,
            revision,
            id,
            reply,
        })
    }

    /// The page's annotations that can be shown and deleted (not links, widgets or popups).
    pub fn list_annotations(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
    ) -> CoreResult<Vec<crate::AnnotationInfo>> {
        self.call(|reply| Command::ListAnnotations {
            doc,
            page,
            revision,
            reply,
        })
    }

    /// The form widgets on `page`, in field-tree order with their tab rank.
    pub fn list_form_fields(
        &self,
        doc: DocId,
        page: u32,
        revision: u64,
    ) -> CoreResult<Vec<crate::FormFieldInfo>> {
        self.call(|reply| Command::ListFormFields {
            doc,
            page,
            revision,
            reply,
        })
    }

    /// Field, widget and signature-field counts of the whole form (including unsaved fills).
    pub fn form_info(&self, doc: DocId) -> CoreResult<crate::FormInfo> {
        self.call(|reply| Command::FormInfo { doc, reply })
    }

    /// The text between two displayed points on `page` and one rectangle per line.
    pub fn select_text(
        &self,
        doc: DocId,
        page: u32,
        from: (f32, f32),
        to: (f32, f32),
    ) -> CoreResult<crate::TextSelection> {
        self.call(|reply| Command::SelectText {
            doc,
            page,
            from,
            to,
            reply,
        })
    }

    pub fn outline(&self, doc: DocId) -> CoreResult<Vec<OutlineItem>> {
        self.call(|reply| Command::Outline { doc, reply })
    }

    /// Signs the current revision into a separate file, leaving the open original untouched.
    #[allow(clippy::too_many_arguments)]
    pub fn sign_with_certificate(
        &self,
        doc: DocId,
        revision: u64,
        p12_path: PathBuf,
        password: zeroize::Zeroizing<String>,
        appearance: Option<signature::CertificateAppearance>,
        dest: PathBuf,
    ) -> CoreResult<PathBuf> {
        self.call(|reply| Command::SignWithCertificate {
            doc,
            revision,
            p12_path,
            password,
            appearance,
            dest,
            reply,
        })
    }

    /// The signatures of the file `doc` was read from (see the design's shared
    /// `signature_state`): `None`, `EmptyField`, `Signed` with each signature's status,
    /// or `Unreadable`. A new, never-saved document is `None`; a file changed on disk
    /// since it was opened or saved is `Unreadable`.
    pub fn signature_state(&self, doc: DocId) -> CoreResult<sign::SignatureState> {
        self.call(|reply| Command::SignatureState { doc, reply })
    }

    /// The bytes a compression of `doc` starts from (R13): the file's own bytes when nothing
    /// is unsaved and the file is unchanged on disk, else the serialized document, with the
    /// reason in `origin`. A compressed preview is refused.
    pub fn compress_source(&self, doc: DocId) -> CoreResult<CompressSource> {
        self.call(|reply| Command::CompressSource { doc, reply })
    }

    /// Opens compressed `bytes` as a hidden, read-only preview of `source`, titled
    /// `Compressed preview`. Bytes PDFium cannot open, or with another page count, are
    /// refused as `InvalidPdf`; a `source_revision` that is no longer current as `Stale`.
    /// The preview is closed with its source.
    pub fn open_preview(
        &self,
        source: DocId,
        source_revision: u64,
        bytes: Vec<u8>,
    ) -> CoreResult<DocInfo> {
        self.open_preview_for_version(source, source_revision, None, bytes)
    }

    pub(crate) fn open_preview_for_version(
        &self,
        source: DocId,
        source_revision: u64,
        version: Option<SourceVersion>,
        bytes: Vec<u8>,
    ) -> CoreResult<DocInfo> {
        self.call(|reply| Command::OpenPreview {
            source,
            source_revision,
            version,
            bytes,
            reply,
        })
    }

    /// Writes the preview's exact bytes to `dest` atomically (no backup). Refused as `Stale`
    /// once its source changed or closed, and refused when `dest` is an open document's file.
    /// `encryption_dropped` is set when the source was encrypted. No document changes.
    pub fn save_preview(&self, preview: DocId, dest: PathBuf) -> CoreResult<SaveOutcome> {
        self.call(|reply| Command::SavePreview {
            preview,
            dest,
            reply,
        })
    }

    /// How many times the per-revision lopdf source snapshot was built. Diagnostic for tests.
    #[doc(hidden)]
    pub fn source_builds(&self, doc: DocId) -> CoreResult<u64> {
        self.call(|reply| Command::SourceBuilds { doc, reply })
    }

    /// Injects faults into the verification of this document's text edits and resets the
    /// attempt count. Test builds only.
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub fn set_text_edit_faults(
        &self,
        doc: DocId,
        faults: crate::TextEditFaults,
    ) -> CoreResult<()> {
        self.call(|reply| Command::SetTextEditFaults { doc, faults, reply })
    }

    /// How many edit candidates were verified since faults were last set. Test builds only.
    #[cfg(feature = "test-hooks")]
    #[doc(hidden)]
    pub fn text_edit_attempts(&self, doc: DocId) -> CoreResult<u32> {
        self.call(|reply| Command::TextEditAttempts { doc, reply })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dead_worker_fails_waiting_and_later_calls_instead_of_hanging() {
        let scheduler = Arc::new(Scheduler::new());
        let ask = |scheduler: &Scheduler| {
            let (reply, answer) = channel();
            scheduler.push(
                Command::Search {
                    doc: DocId(1),
                    query: String::new(),
                    reply,
                },
                None,
            );
            answer
        };
        let queued = ask(&scheduler);
        let worker = Arc::clone(&scheduler);
        let died = thread::spawn(move || {
            let _exit = ExitGuard(worker);
            panic!("the PDF thread dies");
        })
        .join();
        assert!(died.is_err());
        let wait = std::time::Duration::from_secs(2);
        use std::sync::mpsc::RecvTimeoutError::Disconnected;
        assert!(matches!(queued.recv_timeout(wait), Err(Disconnected)));
        assert!(matches!(
            ask(&scheduler).recv_timeout(wait),
            Err(Disconnected)
        ));
    }

    #[test]
    fn scheduler_orders_tiers_respects_barriers_and_cancels_stale_gen() {
        let sched = Scheduler::new();
        let gen_atom = Arc::new(AtomicU64::new(2));

        let (tx_bg, _rx_bg) = channel();
        let (tx_pref, _rx_pref) = channel();
        let (tx_stale, rx_stale) = channel();
        let (tx_thumb, _rx_thumb) = channel();
        let (tx_vis, _rx_vis) = channel();
        let (tx_ctrl, _rx_ctrl) = channel();
        let (tx_edit, _rx_edit) = channel();
        let (tx_after, _rx_after) = channel();

        let tile_req = |page| TileRequest {
            doc: DocId(1),
            page,
            scale: 1.0,
            x: 0,
            y: 0,
            w: 64,
            h: 64,
        };

        // Push in reverse priority order within epoch 0.
        sched.push(
            Command::OcrPages {
                doc: DocId(1),
                revision: 0,
                reply: tx_bg,
            },
            None,
        );
        sched.push(
            Command::RenderTileRaw {
                req: tile_req(1),
                priority: Priority::Prefetch,
                reply: tx_pref,
            },
            Some((Arc::clone(&gen_atom), 2)),
        );
        sched.push(
            Command::RenderTileRaw {
                req: tile_req(2),
                priority: Priority::VisibleTile,
                reply: tx_stale,
            },
            Some((Arc::clone(&gen_atom), 1)),
        );
        sched.push(
            Command::RenderThumbnailRaw {
                doc: DocId(1),
                page: 0,
                max_px: 80,
                priority: Priority::Thumbnail,
                reply: tx_thumb,
            },
            None,
        );
        sched.push(
            Command::RenderTileRaw {
                req: tile_req(3),
                priority: Priority::VisibleTile,
                reply: tx_vis,
            },
            Some((Arc::clone(&gen_atom), 2)),
        );
        sched.push(
            Command::Info {
                doc: DocId(1),
                reply: tx_ctrl,
            },
            None,
        );

        // Barrier command (Undo) enters a separate epoch; a subsequent VisibleTile stays behind it.
        sched.push(
            Command::Undo {
                doc: DocId(1),
                reply: tx_edit,
            },
            None,
        );
        sched.push(
            Command::RenderTileRaw {
                req: tile_req(4),
                priority: Priority::VisibleTile,
                reply: tx_after,
            },
            None,
        );

        assert!(matches!(rx_stale.try_recv(), Ok(Err(CoreError::Cancelled))));

        let tag = |cmd: Command| match cmd {
            Command::Info { .. } => "control",
            Command::RenderTileRaw { req, .. } => match req.page {
                3 => "visible_pre",
                1 => "prefetch",
                4 => "visible_post",
                _ => "other_tile",
            },
            Command::RenderThumbnailRaw { .. } => "thumb",
            Command::OcrPages { .. } => "background",
            Command::Undo { .. } => "barrier_undo",
            _ => "other",
        };

        let mut popped = Vec::new();
        for _ in 0..7 {
            popped.push(tag(sched.pop().unwrap()));
        }
        assert_eq!(
            popped,
            vec![
                "control",
                "visible_pre",
                "thumb",
                "prefetch",
                "background",
                "barrier_undo",
                "visible_post",
            ]
        );
    }
}
