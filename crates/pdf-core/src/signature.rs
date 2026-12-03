//! The shared signature state of an open document (design: "Calls made after the
//! builder check", items 4–5). The reader itself lives in the `sign` crate; this
//! wrapper picks the bytes on the worker thread.

use sign::SignatureState;

use crate::compress::disk_bytes;
use crate::document::OpenDoc;

/// The signatures of the bytes `open` was read from:
/// - a compressed preview: the preview's own bytes;
/// - a document with no file (a new document): `None`;
/// - otherwise the file on disk, but only while it still has the length and
///   modification time recorded at open or last save. A file changed or removed by
///   another app, or one too large to read, is `Unreadable`.
///
/// Unsaved edits are not considered: the state describes the file.
pub(crate) fn signature_state(open: &OpenDoc) -> SignatureState {
    let password = open.password.as_deref();
    if let Some(preview) = &open.preview {
        return sign::signature_state(&preview.bytes, password);
    }
    let Some(path) = &open.path else {
        return SignatureState::None;
    };
    match disk_bytes(path, open.disk_stamp) {
        Ok(Some(bytes)) => sign::signature_state(&bytes, password),
        Ok(None) | Err(_) => SignatureState::Unreadable,
    }
}

/// Removes invalidated signatures from a PDF being exported after a full rewrite.
pub(crate) fn clear_saved_signatures(
    bytes: &mut Vec<u8>,
    password: Option<&str>,
) -> crate::CoreResult<bool> {
    let unreadable =
        || crate::CoreError::InvalidRequest("The old signatures could not be cleared.".into());
    let mut options = lopdf::LoadOptions::with_password(password.unwrap_or_default());
    options.max_decompressed_size = Some(64 * 1024 * 1024);
    let mut doc =
        lopdf::Document::load_mem_with_options(bytes, options).map_err(|_| unreadable())?;
    if !sign::clear_signatures(&mut doc).map_err(|_| unreadable())? {
        return Ok(false);
    }
    bytes.clear();
    doc.save_to(bytes)
        .map_err(|error| crate::CoreError::Io(error.to_string()))?;
    Ok(true)
}

/// Optional visible certificate appearance in displayed page points.
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CertificateAppearance {
    pub page: u32,
    pub rect: crate::RectPt,
    pub png: Option<Vec<u8>>,
}

pub(crate) fn sign_copy(
    open: &OpenDoc,
    p12_path: &std::path::Path,
    password: &str,
    appearance: Option<CertificateAppearance>,
    dest: &std::path::Path,
) -> crate::CoreResult<()> {
    use std::io::Read;

    use crate::{document::open_regular_file, geometry::PageFrame, save, stamp, CoreError};
    use sign::{load_identity, sign_pdf, Appearance, SigStatus, SignError};

    let signing_error = |error: SignError| CoreError::InvalidRequest(error.to_string());
    if open.encrypted {
        return Err(signing_error(SignError::Encrypted));
    }
    let original = open
        .path
        .as_ref()
        .map(|path| {
            disk_bytes(path, open.disk_stamp)?.ok_or_else(|| {
                CoreError::InvalidRequest(
                    "The original PDF changed on disk. Reopen it before signing.".into(),
                )
            })
        })
        .transpose()?;
    // A clean document is signed as it is on disk, so that file must not already be signed. A
    // document edited since opening is rewritten; any stale, now invalid signature in that
    // rewrite is cleared, so signing the copy is allowed.
    let clean = open.state == open.saved_state;
    if let (true, Some(bytes)) = (clean, &original) {
        match sign::signature_state(bytes, None) {
            SignatureState::Signed(_) => return Err(signing_error(SignError::AlreadySigned)),
            SignatureState::Unreadable => return Err(signing_error(SignError::InvalidPdf)),
            SignatureState::EmptyField | SignatureState::None => {}
        }
    }
    let (file, _) = open_regular_file(p12_path)?;
    const MAX_CERTIFICATE_BYTES: u64 = 16 * 1024 * 1024;
    let mut certificate = zeroize::Zeroizing::new(Vec::new());
    file.take(MAX_CERTIFICATE_BYTES + 1)
        .read_to_end(&mut certificate)
        .map_err(|_| signing_error(SignError::InvalidP12))?;
    if certificate.len() as u64 > MAX_CERTIFICATE_BYTES {
        return Err(signing_error(SignError::InvalidP12));
    }
    let identity = load_identity(&certificate, password).map_err(signing_error)?;
    let input = match original {
        Some(bytes) if clean => bytes,
        _ => {
            let mut bytes = save::serialize(&open.doc)?;
            clear_saved_signatures(&mut bytes, None)?;
            bytes
        }
    };
    let appearance = appearance
        .map(|appearance| {
            crate::text::commit::check_revision_page(open, appearance.page, open.revision)?;
            let page = open
                .doc
                .pages()
                .get(appearance.page as i32)
                .map_err(|error| CoreError::Pdfium(format!("{error:?}")))?;
            let frame = PageFrame::of(&page)?;
            stamp::check_rect(frame, appearance.rect)?;
            let image = appearance
                .png
                .as_deref()
                .map(|png| stamp::decode_png(png).and_then(|image| stamp::image_streams(&image)))
                .transpose()?;
            Ok::<_, CoreError>(Appearance {
                page: appearance.page,
                matrix: frame.rect_matrix(appearance.rect),
                width: appearance.rect.w,
                height: appearance.rect.h,
                image,
            })
        })
        .transpose()?;
    let signed = sign_pdf(&input, &identity, appearance).map_err(signing_error)?;
    if !matches!(sign::signature_state(&signed, None),
        SignatureState::Signed(infos) if infos.len() == 1 && infos[0].status == SigStatus::Valid)
    {
        return Err(signing_error(SignError::Signing));
    }
    save::write_atomic(dest, &signed, false)?;
    Ok(())
}
