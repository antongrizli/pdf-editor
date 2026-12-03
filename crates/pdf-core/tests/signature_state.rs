//! Task 2: `DocWorker::signature_state` and Smaller copy's refusal of signed files.
//! Fixtures come from the sign crate's test helper (a minimal incremental writer).

mod common;

#[path = "../../sign/tests/common/mod.rs"]
mod sign_fixtures;

use std::sync::atomic::AtomicBool;

use pdf_core::{CoreError, DocId, DocWorker, SigStatus, SignatureState};
use sign_fixtures::*;

fn open_bytes(w: &DocWorker, bytes: &[u8]) -> (tempfile::TempDir, DocId) {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("fixture.pdf");
    std::fs::write(&path, bytes).unwrap();
    let id = w.open(path, None).unwrap().id;
    (dir, id)
}

fn state_of(bytes: &[u8]) -> SignatureState {
    let w = common::worker();
    let (_dir, id) = open_bytes(&w, bytes);
    let state = w.signature_state(id).unwrap();
    w.close(id).unwrap();
    state
}

fn statuses(state: SignatureState) -> Vec<SigStatus> {
    match state {
        SignatureState::Signed(list) => list.into_iter().map(|s| s.status).collect(),
        other => panic!("expected signatures, got {other:?}"),
    }
}

#[test]
fn worker_reports_each_signature_state() {
    assert_eq!(state_of(&unsigned_pdf()), SignatureState::None);
    assert_eq!(state_of(&empty_field_pdf()), SignatureState::EmptyField);
    assert_eq!(statuses(state_of(&signed_pdf())), [SigStatus::Valid]);
    assert_eq!(
        statuses(state_of(&append_unrelated_update(signed_pdf()))),
        [SigStatus::ValidButChanged]
    );
    let mut tampered = signed_pdf();
    tampered[10] ^= 0x01;
    assert_eq!(statuses(state_of(&tampered)), [SigStatus::Modified]);
}

#[test]
fn new_document_has_no_signature_state() {
    let w = common::worker();
    let doc = w.new_document(612.0, 792.0, 1).unwrap();
    assert_eq!(w.signature_state(doc.id).unwrap(), SignatureState::None);
    w.close(doc.id).unwrap();
}

#[test]
fn unknown_document_is_an_error() {
    assert!(matches!(
        common::worker().signature_state(DocId(u64::MAX)),
        Err(CoreError::UnknownDoc(_))
    ));
}

#[test]
fn smaller_copy_refuses_every_signed_fixture() {
    let w = common::worker();
    for bytes in [
        empty_field_pdf(),
        signed_pdf(),
        append_unrelated_update(signed_pdf()),
        garbage_contents(signed_pdf()),
    ] {
        let (_dir, id) = open_bytes(&w, &bytes);
        let result = w.compress_smaller_copy(
            id,
            pdf_core::Target::MaxBytes(1),
            &AtomicBool::new(false),
            &|_| {},
        );
        match result {
            Err(CoreError::InvalidRequest(message)) => {
                assert!(message.contains("digital signature"), "{message}")
            }
            other => panic!("expected a refusal, got {:?}", other.map(|r| r.target_met)),
        }
        w.close(id).unwrap();
    }
}

#[test]
fn certificate_signing_includes_unsaved_edits_and_preserves_original() {
    let w = common::worker();
    let pdf = unsigned_pdf();
    let (dir, id) = open_bytes(&w, &pdf);
    let (p12, password) = test_p12();
    let certificate = dir.path().join("identity.p12");
    let dest = dir.path().join("signed.pdf");
    std::fs::write(&certificate, p12).unwrap();
    w.insert_blank_page(id, 1, 400.0, 600.0).unwrap();
    let changed = w.rotate_pages(id, vec![1], 1).unwrap();
    let error = w
        .sign_with_certificate(
            id,
            changed.revision,
            certificate.clone(),
            zeroize::Zeroizing::new("private wrong password".into()),
            None,
            dest.clone(),
        )
        .unwrap_err();
    assert!(!error.to_string().contains("private wrong password"));
    assert!(!dest.exists());

    w.sign_with_certificate(
        id,
        changed.revision,
        certificate,
        zeroize::Zeroizing::new(password.clone()),
        Some(pdf_core::CertificateAppearance {
            page: 1,
            rect: pdf_core::RectPt {
                x: 30.0,
                y: 310.0,
                w: 180.0,
                h: 50.0,
            },
            png: None,
        }),
        dest.clone(),
    )
    .unwrap();
    assert_eq!(std::fs::read(dir.path().join("fixture.pdf")).unwrap(), pdf);
    assert!(w.info(id).unwrap().dirty);
    let signed = w.open(dest.clone(), None).unwrap();
    assert_eq!(signed.pages.len(), 2);
    assert_eq!(signed.pages[1].rotation_deg, 90);
    let parsed = lopdf::Document::load(&dest).unwrap();
    let target_page = parsed.get_pages()[&2];
    let fields = parsed.get_page_annotations(target_page).unwrap();
    assert_eq!(fields.len(), 1);
    assert!(fields[0].has(b"AP"));
    let rect: Vec<f32> = fields[0]
        .get(b"Rect")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_float().unwrap())
        .collect();
    assert_eq!(rect, [310.0, 30.0, 360.0, 210.0]);
    let pixels = w
        .render_tile(pdf_core::TileRequest {
            doc: signed.id,
            page: 1,
            scale: 1.0,
            x: 0,
            y: 0,
            w: 600,
            h: 400,
        })
        .unwrap();
    let image = image::load_from_memory(&pixels).unwrap().to_rgb8();
    let ink: Vec<_> = image
        .enumerate_pixels()
        .filter(|(_, _, pixel)| pixel.0.iter().any(|&channel| channel < 200))
        .collect();
    assert!(!ink.is_empty(), "the visible signature should render");
    assert!(ink
        .iter()
        .all(|&(x, y, _)| (30..210).contains(&x) && (310..360).contains(&y)));

    assert!(!signed.dirty && !signed.can_undo);
    assert_eq!(
        statuses(w.signature_state(signed.id).unwrap()),
        [SigStatus::Valid]
    );

    let bytes = std::fs::read(&dest).unwrap();
    let copied = dir.path().join("copy.pdf");
    w.save_as(signed.id, copied.clone()).unwrap();
    assert_eq!(std::fs::read(&copied).unwrap(), bytes);
    w.rotate_pages(signed.id, vec![0], 1).unwrap();
    assert!(w.save(signed.id).is_err());
    assert_eq!(std::fs::read(copied).unwrap(), bytes);
    let edited = dir.path().join("edited.pdf");
    w.save_as(signed.id, edited.clone()).unwrap();
    assert!(matches!(
        sign::signature_state(&std::fs::read(edited).unwrap(), None),
        SignatureState::None | SignatureState::EmptyField
    ));
}

#[test]
fn certificate_signing_refuses_encrypted_documents() {
    let w = common::worker();
    let (dir, path) = common::copy_to_temp("encrypted.pdf", "encrypted.pdf");
    let doc = w.open(path, Some("secret".into())).unwrap();
    let (p12, password) = test_p12();
    let certificate = dir.path().join("identity.p12");
    let dest = dir.path().join("signed.pdf");
    std::fs::write(&certificate, p12).unwrap();
    let result = w.sign_with_certificate(
        doc.id,
        doc.revision,
        certificate,
        zeroize::Zeroizing::new(password.clone()),
        None,
        dest.clone(),
    );
    assert!(
        matches!(result, Err(CoreError::InvalidRequest(message)) if message.contains("encrypted"))
    );
    assert!(!dest.exists());
}

#[test]
fn a_closed_signed_destination_is_protected_from_overwrite() {
    let w = common::worker();
    let (dir, id) = open_bytes(&w, &unsigned_pdf());
    let dest = dir.path().join("signed.pdf");
    let protected = signed_pdf();
    std::fs::write(&dest, &protected).unwrap();
    assert!(w.save_as(id, dest.clone()).is_err());
    let (p12, password) = test_p12();
    let certificate = dir.path().join("identity.p12");
    std::fs::write(&certificate, p12).unwrap();
    assert!(w
        .sign_with_certificate(
            id,
            0,
            certificate,
            zeroize::Zeroizing::new(password.clone()),
            None,
            dest.clone()
        )
        .is_err());
    assert_eq!(std::fs::read(dest).unwrap(), protected);
}

#[test]
fn normal_compression_clears_signatures_and_smaller_copy_refuses_them_up_front() {
    let w = common::worker();
    let original = signed_pdf();
    let (dir, id) = open_bytes(&w, &original);
    let target = pdf_core::Target::MaxBytes(1_000_000);
    let cancel = AtomicBool::new(false);
    let smaller = w.compress_smaller_copy(id, target, &cancel, &|_| {});
    assert!(
        matches!(smaller, Err(CoreError::InvalidRequest(message)) if message.contains("digital signature"))
    );
    let compressed = w.compress(id, target, &cancel, &|_| {}).unwrap();
    assert!(matches!(
        w.signature_state(compressed.preview.id).unwrap(),
        SignatureState::None | SignatureState::EmptyField
    ));
    assert_eq!(
        std::fs::read(dir.path().join("fixture.pdf")).unwrap(),
        original
    );
}

#[test]
fn a_damaged_signed_destination_is_still_protected_from_overwrite() {
    let w = common::worker();
    let (dir, id) = open_bytes(&w, &unsigned_pdf());
    let dest = dir.path().join("damaged.pdf");
    // Nothing parses here, but the file plainly holds a signature dictionary.
    let damaged = b"%PDF-1.7 garbage << /Type /Sig /ByteRange [0 1 2 3] >> garbage".to_vec();
    std::fs::write(&dest, &damaged).unwrap();
    assert!(w.save_as(id, dest.clone()).is_err());
    assert_eq!(std::fs::read(dest).unwrap(), damaged);
}

#[test]
fn a_document_edited_after_opening_a_signed_file_can_be_signed_again_as_a_copy() {
    let w = common::worker();
    let (dir, id) = open_bytes(&w, &signed_pdf());
    let info = w.rotate_pages(id, vec![0], 1).unwrap();
    let (p12, password) = test_p12();
    let certificate = dir.path().join("identity.p12");
    std::fs::write(&certificate, p12).unwrap();
    let dest = dir.path().join("resigned.pdf");
    w.sign_with_certificate(
        id,
        info.revision,
        certificate,
        zeroize::Zeroizing::new(password.clone()),
        None,
        dest.clone(),
    )
    .unwrap();
    // The new file carries exactly one signature, the new one, and it is intact.
    assert_eq!(
        statuses(state_of(&std::fs::read(dest).unwrap())),
        vec![SigStatus::Valid]
    );
}
