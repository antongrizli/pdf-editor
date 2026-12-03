//! Test-only PDF fixtures for signature reading: a hand-written one-page PDF and a
//! minimal incremental writer that adds an empty signature field, a signature
//! (placeholder `/Contents` and `/ByteRange`, patched after hashing the covered
//! ranges and signing with `sign_digest`), or a later unrelated update.
//!
//! The identity is a self-signed P-256 test certificate generated here, wrapped in
//! a `.p12` with a test-only password; nothing is read from disk.
#![allow(dead_code)]

use std::str::FromStr;
use std::sync::OnceLock;
use std::time::Duration;

use p12_keystore::{KeyStore, KeyStoreEntry, PrivateKeyChain};
use p256::pkcs8::EncodePrivateKey;
use rsa::Generate;
use sha2::{Digest, Sha256};
use sign::{load_identity, sign_digest, Identity};
use x509_cert::builder::{profile::cabf::Root, Builder, CertificateBuilder};
use x509_cert::der::Encode;
use x509_cert::name::Name;
use x509_cert::serial_number::SerialNumber;
use x509_cert::spki::SubjectPublicKeyInfo;
use x509_cert::time::Validity;

pub const SIGNER: &str = "Test Signer State";
/// The `/M` written into every test signature, and its RFC 3339 reading.
pub const SIGNED_M: &str = "D:20261120101500+01'00'";
pub const SIGNED_AT: &str = "2026-11-20T10:15:00+01:00";
const CONTENTS_HEX_LEN: usize = 16384;

/// A `.p12` holding a fresh self-signed P-256 test identity, and its password.
pub fn test_p12() -> &'static (Vec<u8>, String) {
    static CELL: OnceLock<(Vec<u8>, String)> = OnceLock::new();
    CELL.get_or_init(|| {
        let key = p256::ecdsa::SigningKey::generate();
        let spki = SubjectPublicKeyInfo::from_key(key.verifying_key()).unwrap();
        let name = Name::from_str(&format!("CN={SIGNER},O=PDF Editor Tests,C=US")).unwrap();
        let cert = CertificateBuilder::new(
            Root::new(false, name).unwrap(),
            SerialNumber::from(3003u32),
            Validity::from_now(Duration::from_secs(3600 * 24 * 365)).unwrap(),
            spki,
        )
        .unwrap()
        .build::<_, p256::ecdsa::DerSignature>(&key)
        .unwrap();
        let chain = PrivateKeyChain::new(
            vec![7u8, 7, 7, 7],
            p12_keystore::PrivateKey::from_der(key.to_pkcs8_der().unwrap().as_bytes()).unwrap(),
            [p12_keystore::Certificate::from_der(&cert.to_der().unwrap()).unwrap()],
        );
        let mut store = KeyStore::new();
        store.add_entry("signer", KeyStoreEntry::PrivateKeyChain(chain));
        let password = "test-only state password".to_string();
        (store.writer(&password).write().unwrap(), password)
    })
}

pub fn identity() -> Identity {
    let (p12, password) = test_p12();
    load_identity(p12, password).unwrap()
}

/// One empty page; objects 1 (catalog), 2 (pages), 3 (page).
pub fn unsigned_pdf() -> Vec<u8> {
    let mut out = b"%PDF-1.7\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let objects = [
        (1, "<< /Type /Catalog /Pages 2 0 R >>".to_string()),
        (2, "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string()),
        (
            3,
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] >>".to_string(),
        ),
    ];
    write_section(&mut out, &objects, 4, None);
    out
}

/// Appends `objects` as an incremental update whose trailer has `/Size size`.
pub fn update(mut bytes: Vec<u8>, objects: &[(u32, String)], size: u32) -> Vec<u8> {
    let prev = last_startxref(&bytes);
    if !bytes.ends_with(b"\n") {
        bytes.push(b'\n');
    }
    write_section(&mut bytes, objects, size, Some(prev));
    bytes
}

fn write_section(out: &mut Vec<u8>, objects: &[(u32, String)], size: u32, prev: Option<usize>) {
    let mut offsets = Vec::new();
    for (num, body) in objects {
        offsets.push((*num, out.len()));
        out.extend_from_slice(format!("{num} 0 obj\n{body}\nendobj\n").as_bytes());
    }
    let xref = out.len();
    out.extend_from_slice(b"xref\n");
    if prev.is_none() {
        out.extend_from_slice(b"0 1\n0000000000 65535 f\r\n");
    }
    for (num, offset) in offsets {
        out.extend_from_slice(format!("{num} 1\n{offset:010} 00000 n\r\n").as_bytes());
    }
    let prev = prev.map(|p| format!(" /Prev {p}")).unwrap_or_default();
    out.extend_from_slice(
        format!("trailer\n<< /Size {size} /Root 1 0 R{prev} >>\nstartxref\n{xref}\n%%EOF\n")
            .as_bytes(),
    );
}

fn last_startxref(bytes: &[u8]) -> usize {
    let at = find_last(bytes, b"startxref").unwrap() + b"startxref".len();
    let digits: String = bytes[at..]
        .iter()
        .map(|&b| b as char)
        .skip_while(|c| c.is_whitespace())
        .take_while(char::is_ascii_digit)
        .collect();
    digits.parse().unwrap()
}

pub fn find_last(bytes: &[u8], needle: &[u8]) -> Option<usize> {
    bytes.windows(needle.len()).rposition(|w| w == needle)
}

fn catalog_with_field() -> (u32, String) {
    (
        1,
        "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] /SigFlags 3 >> >>".into(),
    )
}

/// `unsigned_pdf` plus a signature field (object 4) that has no value.
pub fn empty_field_pdf() -> Vec<u8> {
    let field =
        "<< /FT /Sig /T (Signature1) /Type /Annot /Subtype /Widget /Rect [0 0 0 0] /P 3 0 R >>";
    update(
        unsigned_pdf(),
        &[catalog_with_field(), (4, field.into())],
        5,
    )
}

/// `unsigned_pdf` plus a signature field (4) whose value (5) is a signature over
/// the whole file, made with `identity()`.
pub fn signed_pdf() -> Vec<u8> {
    sign_update(unsigned_pdf(), &identity())
}

/// Adds a signature field and value to `base`, then hashes and signs.
pub fn sign_update(base: Vec<u8>, identity: &Identity) -> Vec<u8> {
    let field = "<< /FT /Sig /T (Signature1) /Type /Annot /Subtype /Widget /Rect [0 0 0 0] /P 3 0 R /V 5 0 R >>";
    let value = format!(
        "<< /Type /Sig /Filter /Adobe.PPKLite /SubFilter /ETSI.CAdES.detached /M ({SIGNED_M}) \
         /ByteRange [0 ********** ********** **********] /Contents <{}> >>",
        "0".repeat(CONTENTS_HEX_LEN)
    );
    let mut bytes = update(
        base,
        &[catalog_with_field(), (4, field.into()), (5, value)],
        6,
    );

    let start = find_last(&bytes, b"/Contents <").unwrap() + b"/Contents ".len();
    let end = start + CONTENTS_HEX_LEN + 2;
    let ranges = [0, start, end, bytes.len() - end];
    let placeholder = find_last(&bytes, b"[0 **********").unwrap() + 3;
    let text = format!("{:<10} {:<10} {:<10}", ranges[1], ranges[2], ranges[3]);
    bytes[placeholder..placeholder + text.len()].copy_from_slice(text.as_bytes());

    let mut hasher = Sha256::new();
    hasher.update(&bytes[..start]);
    hasher.update(&bytes[end..]);
    let cms = sign_digest(identity, hasher.finalize().into()).unwrap();
    let hex: String = cms.iter().map(|b| format!("{b:02X}")).collect();
    assert!(hex.len() <= CONTENTS_HEX_LEN);
    bytes[start + 1..start + 1 + hex.len()].copy_from_slice(hex.as_bytes());
    bytes
}

/// A later incremental update (a new Info dictionary) after `bytes`.
pub fn append_unrelated_update(bytes: Vec<u8>) -> Vec<u8> {
    update(bytes, &[(6, "<< /Producer (later edit) >>".into())], 7)
}

/// The signature's `/Contents` hex replaced by a garbage (but well-formed) value.
pub fn garbage_contents(mut bytes: Vec<u8>) -> Vec<u8> {
    let start = find_last(&bytes, b"/Contents <").unwrap() + b"/Contents <".len();
    bytes[start..start + 8].copy_from_slice(b"DEADBEEF");
    bytes[start + 8..start + CONTENTS_HEX_LEN].fill(b'0');
    bytes
}
