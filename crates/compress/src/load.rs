//! Bounded load (with decryption) and save with object streams.

use crate::{CompressError, Limits};
use lopdf::{Document, LoadOptions, SaveOptions};

/// Parses `input`, decrypting with `password` (empty for owner-only files).
pub(crate) fn load(
    input: &[u8],
    password: Option<&str>,
    limits: &Limits,
) -> Result<Document, CompressError> {
    if input.len() > limits.max_input_bytes {
        return Err(CompressError::TooLarge);
    }
    let mut options = LoadOptions::with_password(password.unwrap_or(""));
    options.max_decompressed_size = Some(limits.max_stream_bytes);
    let doc = Document::load_mem_with_options(input, options).map_err(|e| match e {
        lopdf::Error::Decryption(_) | lopdf::Error::InvalidPassword => CompressError::Protected,
        other => CompressError::InvalidPdf(other.to_string()),
    })?;
    if doc.is_encrypted() {
        return Err(CompressError::Protected);
    }
    Ok(doc)
}

/// Serialises with object streams and xref streams (PDF 1.5+).
pub(crate) fn save(doc: &mut Document) -> Result<Vec<u8>, CompressError> {
    if version_below_1_5(&doc.version) {
        doc.version = "1.5".to_string();
    }
    let options = SaveOptions::builder()
        .use_object_streams(true)
        .use_xref_streams(true)
        .compression_level(9)
        .build();
    let mut out = Vec::new();
    doc.save_with_options(&mut out, options)
        .map_err(|e| CompressError::Io(e.to_string()))?;
    Ok(out)
}

fn version_below_1_5(v: &str) -> bool {
    let mut parts = v.split('.');
    let major: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(1);
    let minor: u32 = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    (major, minor) < (1, 5)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_check() {
        assert!(version_below_1_5("1.4"));
        assert!(!version_below_1_5("1.5"));
        assert!(!version_below_1_5("2.0"));
    }
}
