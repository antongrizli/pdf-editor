use serde::Serialize;

#[derive(Debug, thiserror::Error, Serialize)]
#[serde(tag = "kind", content = "message")]
pub enum CoreError {
    #[error("i/o error: {0}")]
    Io(String),
    #[error("invalid PDF: {0}")]
    InvalidPdf(String),
    #[error("a password is required")]
    PasswordRequired,
    #[error("wrong password")]
    WrongPassword,
    #[error("unknown document {0}")]
    UnknownDoc(u64),
    #[error("page {page} out of range (document has {count} pages)")]
    PageOutOfRange { page: u32, count: u32 },
    #[error("invalid request: {0}")]
    InvalidRequest(String),
    #[error("pdfium error: {0}")]
    Pdfium(String),
    #[error("the edited text did not read back as typed")]
    TextReadBack,
    #[error("the page changed since this block was opened")]
    Stale,
    #[error("cancelled")]
    Cancelled,
    #[error("pdfium worker thread is gone")]
    WorkerGone,
}

pub type CoreResult<T> = Result<T, CoreError>;
