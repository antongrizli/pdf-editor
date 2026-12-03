//! Finding a PDF's signatures and reporting their state (design: "Calls made after
//! the builder check", items 2–5).
//!
//! Detection: the AcroForm field tree is walked (with inherited `/FT`), and every
//! object reachable from the trailer is scanned for signature values (`/Type /Sig`,
//! `/Type /DocTimeStamp`, or a `/ByteRange`) and signature fields (`/FT /Sig`).
//! Anything that marks a signature but cannot be read — a non-dictionary
//! AcroForm, unreadable `/SigFlags`, an unknown field type, a field reached
//! twice, `/Perms` or nonzero `/SigFlags` with no signature behind them — makes
//! the whole state [`SignatureState::Unreadable`].
//!
//! Each signature value is then checked on the raw bytes: the `/ByteRange` must be
//! four non-negative integers `[a b c d]` with `a + b <= c` and `c + d` inside the
//! file, and the gap between the two ranges must be exactly the hex `/Contents`
//! string (read from the file bytes, never from the parsed object, so encryption
//! cannot alter it). The covered bytes are hashed with SHA-256 and the CMS is
//! checked with [`verify_cms`].
//!
//! "Covers the whole file": the first range starts at offset 0 and nothing but
//! PDF whitespace (NUL, TAB, LF, FF, CR, space) follows the second range. A
//! trailing newline after `%%EOF` therefore does not count as a change, but any
//! other byte (an appended incremental update) does.

use std::collections::HashSet;

use lopdf::{Dictionary, Document, LoadOptions, Object, ObjectId};
use serde::Serialize;
use sha2::{Digest, Sha256};

use crate::{verify_cms, CmsOutcome};

/// Most signatures checked per document; more are ignored (each one hashes up to
/// the whole file, and real documents carry a handful).
const MAX_SIGNATURES: usize = 32;
/// Largest decompressed stream the reader accepts (guards against stream bombs).
/// Total bytes all signatures of one file may make us hash, as a multiple of the file size plus a
/// fixed allowance. Beyond it the remaining signatures are reported `Unknown`, so a hostile file
/// with many overlapping ranges cannot keep the worker thread busy for long.
const HASH_BUDGET_FACTOR: usize = 8;
const HASH_BUDGET_EXTRA: usize = 16 << 20;

/// Bytes still allowed to be hashed for one file.
struct HashBudget(usize);

impl HashBudget {
    fn for_file(len: usize) -> Self {
        Self(
            len.saturating_mul(HASH_BUDGET_FACTOR)
                .saturating_add(HASH_BUDGET_EXTRA),
        )
    }

    /// Takes `bytes` from the budget; false (and nothing taken) when it does not fit.
    fn spend(&mut self, bytes: usize) -> bool {
        match self.0.checked_sub(bytes) {
            Some(rest) => {
                self.0 = rest;
                true
            }
            None => false,
        }
    }
}

const MAX_STREAM_BYTES: usize = 256 << 20;

/// What a document's signatures look like. Serialized as `{ "kind": … }`, with
/// the list under `"signatures"` for `signed`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "signatures", rename_all = "camelCase")]
pub enum SignatureState {
    /// No signature fields and no signatures.
    None,
    /// At least one signature field, none of them signed.
    EmptyField,
    /// One entry per signature, in file order (at most 32 are checked).
    Signed(Vec<SignatureInfo>),
    /// The signature state cannot be determined (the file or its form cannot be read).
    Unreadable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SignatureInfo {
    /// The signer certificate's common name, else the signature's `/Name`, else empty.
    pub signer: String,
    /// The signature dictionary's `/M` as RFC 3339 (no offset when the PDF date has
    /// none), else the CMS signing time.
    pub signed_at: Option<String>,
    pub status: SigStatus,
    /// The signed ranges cover the whole file (see the module notes).
    pub covers_whole_file: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum SigStatus {
    /// Covered bytes intact, signature verifies, and the whole file is covered.
    Valid,
    /// Covered bytes intact and the signature verifies, but bytes follow the signed ranges.
    ValidButChanged,
    /// The covered bytes changed or the signature does not verify.
    Modified,
    /// The signature cannot be read or uses something this reader cannot check.
    Unknown,
}

/// Reads `bytes` (decrypting with `password` when needed) and reports its signatures.
pub fn signature_state(bytes: &[u8], password: Option<&str>) -> SignatureState {
    let mut options = LoadOptions::with_password(password.unwrap_or_default());
    options.max_decompressed_size = Some(MAX_STREAM_BYTES);
    match Document::load_mem_with_options(bytes, options) {
        Ok(doc) if !doc.is_encrypted() => signature_state_of(&doc, bytes),
        _ => SignatureState::Unreadable,
    }
}

/// Like [`signature_state`] for a document already parsed from `bytes`.
pub fn signature_state_of(doc: &Document, bytes: &[u8]) -> SignatureState {
    match find_signatures(doc) {
        Some(found) => classify(doc, bytes, found),
        None => SignatureState::Unreadable,
    }
}

#[derive(Default)]
struct Found<'a> {
    values: Vec<&'a Dictionary>,
    has_field: bool,
    flagged: bool,
    /// More distinct signature values than [`MAX_SIGNATURES`]: the rest cannot be reported.
    overflow: bool,
}

impl<'a> Found<'a> {
    fn add_value(&mut self, dict: &'a Dictionary) {
        if self.values.iter().any(|v| std::ptr::eq(*v, dict)) {
            return;
        }
        if self.values.len() < MAX_SIGNATURES {
            self.values.push(dict);
        } else {
            self.overflow = true;
        }
    }
}

fn non_null<'a>(doc: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Option<Option<&'a Object>> {
    let Ok(value) = dict.get(key) else {
        return Some(None);
    };
    let (_, value) = doc.dereference(value).ok()?;
    Some((!matches!(value, Object::Null)).then_some(value))
}

fn name<'a>(doc: &'a Document, dict: &'a Dictionary, key: &[u8]) -> Option<&'a [u8]> {
    dict.get_deref(key, doc).and_then(Object::as_name).ok()
}

/// `None` when something marks a signature but cannot be read.
fn find_signatures(doc: &Document) -> Option<Found<'_>> {
    let mut found = Found::default();
    let catalog = doc.catalog().ok()?;
    found.flagged |= non_null(doc, catalog, b"Perms")?.is_some();
    match non_null(doc, catalog, b"AcroForm")? {
        Some(Object::Dictionary(form)) => walk_form(doc, form, &mut found)?,
        Some(_) => return None,
        None => {}
    }

    let mut seen = HashSet::new();
    let mut pending: Vec<_> = doc.trailer.iter().map(|(_, value)| value).collect();
    while let Some(object) = pending.pop() {
        let dict = match object {
            Object::Reference(id) if seen.insert(*id) => {
                pending.extend(doc.objects.get(id));
                continue;
            }
            Object::Array(array) => {
                pending.extend(array);
                continue;
            }
            Object::Dictionary(dict) => dict,
            Object::Stream(stream) => &stream.dict,
            _ => continue,
        };
        if matches!(name(doc, dict, b"Type"), Some(b"Sig" | b"DocTimeStamp"))
            || dict.has(b"ByteRange")
        {
            found.add_value(dict);
        }
        found.has_field |= name(doc, dict, b"FT") == Some(b"Sig");
        pending.extend(dict.iter().map(|(_, value)| value));
    }
    Some(found)
}

fn walk_form<'a>(doc: &'a Document, form: &'a Dictionary, found: &mut Found<'a>) -> Option<()> {
    if let Some(flags) = non_null(doc, form, b"SigFlags")? {
        found.flagged |= flags.as_i64().ok()? != 0;
    }
    let Some(fields) = non_null(doc, form, b"Fields")? else {
        return Some(());
    };
    // Iterative, and every indirect field is visited once, so cycles end the walk.
    let mut pending: Vec<(&Object, Option<&[u8]>)> =
        fields.as_array().ok()?.iter().map(|f| (f, None)).collect();
    let mut seen: HashSet<ObjectId> = HashSet::new();
    while let Some((value, inherited_type)) = pending.pop() {
        let (id, value) = doc.dereference(value).ok()?;
        if id.is_some_and(|id| !seen.insert(id)) {
            return None;
        }
        let field = value.as_dict().ok()?;
        let field_type = match non_null(doc, field, b"FT")? {
            Some(value) => Some(value.as_name().ok()?),
            None => inherited_type,
        };
        match field_type {
            Some(b"Sig") => {
                found.has_field = true;
                match non_null(doc, field, b"V")? {
                    Some(Object::Dictionary(value)) => found.add_value(value),
                    Some(_) => return None,
                    None => {}
                }
            }
            Some(b"Btn" | b"Tx" | b"Ch") | None => {}
            Some(_) => return None,
        }
        match non_null(doc, field, b"Kids")? {
            Some(Object::Array(children)) if !children.is_empty() => {
                pending.extend(children.iter().map(|c| (c, field_type)));
            }
            None | Some(Object::Array(_)) if field_type.is_some() => {}
            _ => return None,
        }
    }
    Some(())
}

fn classify(doc: &Document, bytes: &[u8], found: Found<'_>) -> SignatureState {
    // Reporting only some signatures could show Valid while others are not: fail closed.
    if found.overflow {
        return SignatureState::Unreadable;
    }
    if !found.values.is_empty() {
        // File order of signing, so the budget goes to the earliest signatures first.
        let mut values: Vec<_> = found
            .values
            .iter()
            .map(|value| (range_start(doc, value), *value))
            .collect();
        values.sort_by_key(|(start, _)| *start);
        let mut budget = HashBudget::for_file(bytes.len());
        return SignatureState::Signed(
            values
                .into_iter()
                .map(|(_, value)| check_signature(doc, bytes, value, &mut budget))
                .collect(),
        );
    }
    if found.has_field {
        SignatureState::EmptyField
    } else if found.flagged {
        SignatureState::Unreadable
    } else {
        SignatureState::None
    }
}

/// `[a, b, c, d]` from `/ByteRange` when it is four non-negative integers.
fn byte_range(doc: &Document, value: &Dictionary) -> Option<[usize; 4]> {
    let array = value.get_deref(b"ByteRange", doc).ok()?.as_array().ok()?;
    let numbers: Vec<usize> = array
        .iter()
        .map(|n| doc.dereference(n).ok()?.1.as_i64().ok()?.try_into().ok())
        .collect::<Option<_>>()?;
    numbers.try_into().ok()
}

/// Sort key: where the signed content's gap starts (file order of signing).
fn range_start(doc: &Document, value: &Dictionary) -> usize {
    byte_range(doc, value).map_or(usize::MAX, |r| r[1])
}

fn check_signature(
    doc: &Document,
    bytes: &[u8],
    value: &Dictionary,
    budget: &mut HashBudget,
) -> SignatureInfo {
    let mut info = SignatureInfo {
        signer: text(doc, value, b"Name").unwrap_or_default(),
        signed_at: text(doc, value, b"M").and_then(|m| pdf_date_to_rfc3339(&m)),
        status: SigStatus::Unknown,
        covers_whole_file: false,
    };
    let Some([a, b, c, d]) = byte_range(doc, value) else {
        return info;
    };
    let (Some(first_end), Some(second_end)) = (a.checked_add(b), c.checked_add(d)) else {
        return info;
    };
    if first_end > c || second_end > bytes.len() {
        info.status = SigStatus::Modified;
        return info;
    }
    // A range that skips the start of the file cannot vouch for the document as a whole.
    if a != 0 {
        return info;
    }
    info.covers_whole_file = bytes[second_end..].iter().all(|&b| is_pdf_space(b));
    let Some(cms) = hex_string(&bytes[first_end..c]) else {
        info.status = SigStatus::Modified;
        return info;
    };
    if !budget.spend(b.saturating_add(d)) {
        return info;
    }
    let mut hasher = Sha256::new();
    hasher.update(&bytes[a..first_end]);
    hasher.update(&bytes[c..second_end]);
    let check = verify_cms(&cms, hasher.finalize().into());
    if !check.signer.is_empty() {
        info.signer = check.signer;
    }
    if info.signed_at.is_none() {
        info.signed_at = check.signed_at;
    }
    info.status = status_for(check.outcome, info.covers_whole_file);
    info
}

/// How a CMS outcome maps onto a signature status.
pub(crate) fn status_for(outcome: CmsOutcome, covers_whole_file: bool) -> SigStatus {
    match outcome {
        CmsOutcome::Valid if covers_whole_file => SigStatus::Valid,
        CmsOutcome::Valid => SigStatus::ValidButChanged,
        CmsOutcome::Unsupported => SigStatus::Unknown,
        CmsOutcome::Malformed | CmsOutcome::DigestMismatch | CmsOutcome::BadSignature => {
            SigStatus::Modified
        }
    }
}

fn is_pdf_space(b: u8) -> bool {
    matches!(b, 0 | b'\t' | b'\n' | 0x0c | b'\r' | b' ')
}

/// Decodes `<hex>` (whitespace allowed inside; an odd final digit counts as `X0`).
fn hex_string(gap: &[u8]) -> Option<Vec<u8>> {
    let inner = gap.strip_prefix(b"<")?.strip_suffix(b">")?;
    let digits: Vec<u8> = inner
        .iter()
        .filter(|b| !is_pdf_space(**b))
        .map(|&b| (b as char).to_digit(16).map(|d| d as u8))
        .collect::<Option<_>>()?;
    Some(
        digits
            .chunks(2)
            .map(|pair| pair[0] << 4 | pair.get(1).copied().unwrap_or(0))
            .collect(),
    )
}

/// A PDF text string: UTF-16BE with a byte-order mark, UTF-8 with one, else
/// treated as Latin-1 (close enough to PDFDocEncoding for names and dates).
fn text(doc: &Document, dict: &Dictionary, key: &[u8]) -> Option<String> {
    let Object::String(raw, _) = dict.get_deref(key, doc).ok()? else {
        return None;
    };
    if let Some(utf16) = raw.strip_prefix(&[0xFE, 0xFF]) {
        let units: Vec<u16> = utf16
            .as_chunks::<2>()
            .0
            .iter()
            .map(|p| u16::from_be_bytes(*p))
            .collect();
        return Some(String::from_utf16_lossy(&units));
    }
    if let Some(utf8) = raw.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return Some(String::from_utf8_lossy(utf8).into_owned());
    }
    Some(raw.iter().map(|&b| b as char).collect())
}

/// `D:YYYYMMDDHHmmSSOHH'mm'` (every part after the year optional) as RFC 3339,
/// e.g. `2026-11-20T10:15:00+01:00`. A date without an offset has no offset.
pub(crate) fn pdf_date_to_rfc3339(date: &str) -> Option<String> {
    let s = date.trim();
    let s = s.strip_prefix("D:").unwrap_or(s);
    let digits = s.bytes().take_while(u8::is_ascii_digit).count();
    if !(4..=14).contains(&digits) || digits % 2 != 0 {
        return None;
    }
    let part = |at: usize, default: u32| -> u32 {
        s.get(at..at + 2)
            .filter(|_| at + 2 <= digits)
            .and_then(|p| p.parse().ok())
            .unwrap_or(default)
    };
    let year: u32 = s[..4].parse().ok()?;
    let (month, day, hour, minute, second) =
        (part(4, 1), part(6, 1), part(8, 0), part(10, 0), part(12, 0));
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }
    let mut out = format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}");
    let rest = &s[digits..];
    match rest.as_bytes().first() {
        None => {}
        Some(b'Z') => out.push('Z'),
        Some(&sign @ (b'+' | b'-')) => {
            let zone: Vec<u32> = rest[1..]
                .split('\'')
                .filter(|p| !p.is_empty())
                .map(|p| p.parse().ok())
                .collect::<Option<_>>()?;
            let (h, m) = match zone.as_slice() {
                [h] => (*h, 0),
                [h, m] => (*h, *m),
                _ => return None,
            };
            if h > 23 || m > 59 {
                return None;
            }
            out.push_str(&format!("{}{h:02}:{m:02}", sign as char));
        }
        Some(_) => return None,
    }
    Some(out)
}

/// Clears fields and permissions tied to a prior signature before a full PDF rewrite.
pub fn clear_signatures(doc: &mut Document) -> Result<bool, crate::SignError> {
    let found = find_signatures(doc).ok_or(crate::SignError::InvalidPdf)?;
    if found.overflow {
        return Err(crate::SignError::InvalidPdf);
    }
    let values = found.values;
    if values.is_empty() {
        return Ok(false);
    }
    let ids: HashSet<ObjectId> = doc
        .objects
        .iter()
        .filter_map(|(&id, object)| {
            let dict = object.as_dict().ok()?;
            values
                .iter()
                .any(|value| std::ptr::eq(*value, dict))
                .then_some(id)
        })
        .collect();
    let direct_values: Vec<Dictionary> = values.into_iter().cloned().collect();
    let catalog = doc
        .catalog_mut()
        .map_err(|_| crate::SignError::InvalidPdf)?;
    catalog.remove(b"Perms");
    let flags = catalog.get(b"AcroForm").and_then(Object::as_reference).ok();
    if let Ok(Object::Dictionary(form)) = catalog.get_mut(b"AcroForm") {
        form.remove(b"SigFlags");
    }
    if let Some(form) = flags {
        doc.get_dictionary_mut(form)
            .map_err(|_| crate::SignError::InvalidPdf)?
            .remove(b"SigFlags");
    }
    doc.traverse_objects(|object| {
        let Ok(dict) = object.as_dict_mut() else {
            return;
        };
        let signed_value = match dict.get(b"V") {
            Ok(Object::Reference(id)) => ids.contains(id),
            Ok(Object::Dictionary(value)) => direct_values.contains(value),
            _ => false,
        };
        let populated_field = dict.get(b"FT").and_then(Object::as_name).ok() == Some(b"Sig")
            && dict
                .get(b"V")
                .is_ok_and(|value| !matches!(value, Object::Null));
        if signed_value || populated_field {
            dict.remove(b"V");
            dict.remove(b"AP");
        }
    });
    if !find_signatures(doc)
        .is_some_and(|found| found.values.is_empty() && (!found.flagged || found.has_field))
    {
        return Err(crate::SignError::InvalidPdf);
    }
    for id in ids {
        doc.objects.remove(&id);
    }
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hash_budget_refuses_what_does_not_fit_and_keeps_the_rest() {
        let mut budget = HashBudget(100);
        assert!(budget.spend(60));
        assert!(!budget.spend(41));
        assert!(budget.spend(40));
        assert!(!budget.spend(1));
    }

    #[test]
    fn pdf_dates_become_rfc3339() {
        let cases = [
            ("D:20261120101500+01'00'", Some("2026-11-20T10:15:00+01:00")),
            ("D:20261120101500-05'30", Some("2026-11-20T10:15:00-05:30")),
            ("D:20261120101500Z", Some("2026-11-20T10:15:00Z")),
            ("D:20261120101500Z00'00'", Some("2026-11-20T10:15:00Z")),
            ("D:2026", Some("2026-01-01T00:00:00")),
            ("20261120", Some("2026-11-20T00:00:00")),
            ("D:20261320", None),
            ("D:202611201", None),
            ("yesterday", None),
            ("D:20261120101500+1x", None),
        ];
        for (input, expected) in cases {
            assert_eq!(pdf_date_to_rfc3339(input).as_deref(), expected, "{input}");
        }
    }

    #[test]
    fn cms_outcomes_map_to_statuses() {
        use CmsOutcome::*;
        assert_eq!(status_for(Valid, true), SigStatus::Valid);
        assert_eq!(status_for(Valid, false), SigStatus::ValidButChanged);
        assert_eq!(status_for(Unsupported, true), SigStatus::Unknown);
        for outcome in [Malformed, DigestMismatch, BadSignature] {
            assert_eq!(status_for(outcome, true), SigStatus::Modified);
        }
    }

    #[test]
    fn hex_contents_are_decoded_from_the_gap() {
        assert_eq!(hex_string(b"<0aFF 1>"), Some(vec![0x0a, 0xff, 0x10]));
        assert_eq!(hex_string(b"<>"), Some(vec![]));
        assert_eq!(hex_string(b"(abc)"), None);
        assert_eq!(hex_string(b"<0g>"), None);
        assert_eq!(hex_string(b" <00>"), None);
    }
}
