//! Certificate signing primitives (no PDFium): load `.p12` identities and build or
//! verify detached CMS signatures over a SHA-256 digest, and read the signatures
//! in a PDF's bytes ([`signature_state`]).
//!
//! Secrets: the `.p12` password is copied into a zeroizing buffer for the decode
//! and dropped before `load_identity` returns; the private key lives only inside
//! [`Identity`] (whose key types zeroize on drop) and is never printed. No
//! [`SignError`] variant carries text from the input or the password.

mod appearance_font;
mod cms;
mod incremental;
mod p12;
mod state;

pub use cms::{sign_digest, verify_cms, CmsCheck, CmsOutcome};
pub use incremental::{sign_pdf, Appearance};
pub use p12::{load_identity, Identity};
pub use state::{
    clear_signatures, signature_state, signature_state_of, SigStatus, SignatureInfo, SignatureState,
};

/// Errors from loading an identity or building a signature. Variants carry no
/// data, so neither `Debug` nor `Display` can ever show the password or key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum SignError {
    #[error("the password for the certificate file is incorrect")]
    BadPassword,
    #[error("the certificate file does not contain a private key")]
    NoPrivateKey,
    #[error("the certificate file has no certificate that matches its private key")]
    NoCertificate,
    #[error("the certificate's key type is not supported (RSA or ECDSA P-256 only)")]
    UnsupportedKey,
    #[error("the file is not a readable .p12/.pfx certificate file")]
    InvalidP12,
    #[error("the PDF could not be read for signing")]
    InvalidPdf,
    #[error("this PDF already has a certificate signature")]
    AlreadySigned,
    #[error("encrypted PDFs cannot be signed with a certificate")]
    Encrypted,
    #[error("the signer name contains characters the visible signature font cannot draw")]
    AppearanceFont,
    #[error("the signature could not be built")]
    Signing,
}
