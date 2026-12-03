mod common;

use common::{empty_field_pdf, identity, unsigned_pdf, update, SIGNER};
use sign::{sign_pdf, signature_state, SigStatus, SignError, SignatureState};

fn check(bytes: &[u8], status: SigStatus) {
    let SignatureState::Signed(infos) = signature_state(bytes, None) else {
        panic!("signature could not be read");
    };
    assert_eq!(infos.len(), 1);
    assert_eq!(infos[0].signer, SIGNER);
    assert_eq!(infos[0].status, status);
}

#[test]
fn signs_an_incremental_revision_and_detects_changes() {
    for original in [unsigned_pdf(), empty_field_pdf()] {
        let identity = identity();
        let mut signed = sign_pdf(&original, &identity, None).unwrap();
        assert!(signed.starts_with(&original));
        check(&signed, SigStatus::Valid);
        assert_eq!(
            sign_pdf(&signed, &identity, None),
            Err(SignError::AlreadySigned)
        );
        check(
            &update(
                signed.clone(),
                &[(50, "<< /Producer (later edit) >>".into())],
                51,
            ),
            SigStatus::ValidButChanged,
        );
        // Change a byte in the header's version without changing the structure.
        signed[7] = b'6';
        check(&signed, SigStatus::Modified);
    }
}

#[test]
fn openssl_verifies_the_pdf_covered_bytes() {
    use std::fs;
    use std::process::Command;

    if Command::new("openssl").arg("version").output().is_err() {
        return;
    }
    let signed = sign_pdf(&unsigned_pdf(), &identity(), None).unwrap();
    let contents = common::find_last(&signed, b"/Contents<").unwrap() + b"/Contents".len();
    let end = contents + 2 * 16_384 + 2;
    let encoded = std::str::from_utf8(&signed[contents + 1..end - 1]).unwrap();
    let cms: Vec<u8> = (0..encoded.len())
        .step_by(2)
        .map(|index| u8::from_str_radix(&encoded[index..index + 2], 16).unwrap())
        .collect();
    let dir = tempfile::tempdir().unwrap();
    let signature = dir.path().join("signature.der");
    let content = dir.path().join("covered.bin");
    fs::write(&signature, cms).unwrap();
    fs::write(&content, [&signed[..contents], &signed[end..]].concat()).unwrap();
    let verification = Command::new("openssl")
        .args(["cms", "-verify", "-inform", "DER", "-binary", "-noverify"])
        .arg("-in")
        .arg(signature)
        .arg("-content")
        .arg(content)
        .stdout(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(
        verification.status.success(),
        "{}",
        String::from_utf8_lossy(&verification.stderr)
    );
}

#[test]
fn signs_a_file_with_a_cross_reference_stream_and_compressed_objects() {
    let mut doc = lopdf::Document::load_mem(&unsigned_pdf()).unwrap();
    let mut original = Vec::new();
    doc.save_modern(&mut original).unwrap();
    let signed = sign_pdf(&original, &identity(), None).unwrap();
    assert!(signed.starts_with(&original));
    check(&signed, SigStatus::Valid);
    assert_eq!(
        lopdf::Document::load_mem(&signed)
            .unwrap()
            .get_pages()
            .len(),
        1
    );
}
