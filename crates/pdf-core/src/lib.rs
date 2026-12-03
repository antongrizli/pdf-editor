//! PDF core library (PDFium-backed).
//!
//! All PDFium access happens on a single worker thread; see [`DocWorker`].

mod compress;
mod conversion;
mod document;
mod edit;
mod error;
mod forms;
mod geometry;
mod history;
mod images;
mod markdown_pdf;
mod markup;
mod ocr;
mod outline;
mod pages;
mod render;
mod save;
mod search;
mod signature;
pub mod signature_lib;
mod smaller_copy;
mod smaller_pdf;
mod stamp;
mod text;
mod types;
mod worker;

pub use ::compress::{Progress, Report, SkipReason, Target, MB};
pub use compress::{CompressPreview, CompressSource, SourceOrigin};
pub use conversion::ConversionFormat;
pub use error::{CoreError, CoreResult};
pub use forms::{ChoiceOption, FieldKind, FieldPatch, FieldValue, FormFieldInfo, FormInfo};
pub use history::DEFAULT_UNDO_BUDGET_BYTES;
#[doc(hidden)]
pub use images::{
    prepare_image_info, ForeignObjectChange, PageImage, PageObjectInfo, PageObjectKind,
    PreparedInfo,
};
pub use markup::{
    AnnotationInfo, AnnotationPatch, FreeTextSpec, InkSpec, MarkupKind, MarkupSpec, NoteSpec,
    ShapeKind, ShapeSpec, TextSelection,
};
pub use outline::{MAX_OUTLINE_DEPTH, MAX_OUTLINE_ITEMS};
pub use pages::{MAX_NEW_DOCUMENT_PAGES, MAX_PAGE_PT, MIN_PAGE_PT};
pub use render::{MAX_SCALE, MAX_TILE_PX};
pub use sign::{SigStatus, SignatureInfo, SignatureState};
pub use signature::CertificateAppearance;
pub use signature_lib::{Loaded, Signature, SignatureKind};
pub use stamp::StampPosition;
pub use text::layout as text_layout;
pub use text::prosemirror as text_schema;
#[cfg(feature = "test-hooks")]
pub use text::TextEditFaults;
pub use text::{
    Align, BlockContent, ComplexReason, FontNotice, LayoutPreview, ParaKind, Paragraph, Run,
    RunStyle, TextBlock, TextEditOutcome, TextTable, TextTableCell,
};
pub use types::{
    DocId, DocInfo, OutlineItem, PageInfo, RawImage, RectPt, SaveOutcome, SearchHit, TileRequest,
};
pub use worker::DocWorker;

pub use ocr::{OcrPageInfo, OcrPageList, OcrPageResult, OcrRaster, OcrSourceVersion};

pub use text::scan_edit::{ScanLineInfo, ScanLineTarget};
