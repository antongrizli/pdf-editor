//! Task 2: finding signatures in a PDF's bytes and reporting their state.

mod common;

use common::*;
use sign::{signature_state, SigStatus, SignatureInfo, SignatureState};

fn only_signature(state: SignatureState) -> SignatureInfo {
    match state {
        SignatureState::Signed(mut list) if list.len() == 1 => list.remove(0),
        other => panic!("expected one signature, got {other:?}"),
    }
}

#[test]
fn unsigned_document_has_no_signature_state() {
    assert_eq!(signature_state(&unsigned_pdf(), None), SignatureState::None);
}

#[test]
fn empty_signature_field_is_reported_as_such() {
    assert_eq!(
        signature_state(&empty_field_pdf(), None),
        SignatureState::EmptyField
    );
}

#[test]
fn signed_document_is_valid_and_covers_the_whole_file() {
    let info = only_signature(signature_state(&signed_pdf(), None));
    assert_eq!(
        info,
        SignatureInfo {
            signer: SIGNER.into(),
            signed_at: Some(SIGNED_AT.into()),
            status: SigStatus::Valid,
            covers_whole_file: true,
        }
    );
}

#[test]
fn trailing_whitespace_after_the_signed_range_still_covers_the_whole_file() {
    let mut bytes = signed_pdf();
    bytes.extend_from_slice(b"\r\n\n");
    let info = only_signature(signature_state(&bytes, None));
    assert_eq!(info.status, SigStatus::Valid);
    assert!(info.covers_whole_file);
}

#[test]
fn a_changed_byte_inside_the_signed_range_is_modified() {
    let mut bytes = signed_pdf();
    // The binary-marker comment on line 2 is inside the first covered range.
    bytes[10] ^= 0x01;
    let info = only_signature(signature_state(&bytes, None));
    assert_eq!(info.status, SigStatus::Modified);
    assert_eq!(info.signer, SIGNER);
}

#[test]
fn an_update_appended_after_signing_is_valid_but_changed() {
    let bytes = append_unrelated_update(signed_pdf());
    let info = only_signature(signature_state(&bytes, None));
    assert_eq!(info.status, SigStatus::ValidButChanged);
    assert!(!info.covers_whole_file);
    assert_eq!(info.signed_at.as_deref(), Some(SIGNED_AT));
}

#[test]
fn garbage_contents_is_not_valid() {
    let info = only_signature(signature_state(&garbage_contents(signed_pdf()), None));
    assert!(
        matches!(info.status, SigStatus::Modified | SigStatus::Unknown),
        "{info:?}"
    );
    // The date still comes from the signature dictionary.
    assert_eq!(info.signed_at.as_deref(), Some(SIGNED_AT));
}

#[test]
fn a_signature_value_without_a_byte_range_is_unknown() {
    let bytes = update(
        unsigned_pdf(),
        &[
            (
                1,
                "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] /SigFlags 3 >> >>"
                    .into(),
            ),
            (
                4,
                "<< /FT /Sig /T (S) /V << /Type /Sig /Name (Someone) >> >>".into(),
            ),
        ],
        5,
    );
    let info = only_signature(signature_state(&bytes, None));
    assert_eq!(info.status, SigStatus::Unknown);
    assert_eq!(info.signer, "Someone");
}

#[test]
fn truncated_file_is_unreadable() {
    let bytes = signed_pdf();
    assert_eq!(
        signature_state(&bytes[..bytes.len() / 2], None),
        SignatureState::Unreadable
    );
    assert_eq!(
        signature_state(b"not a pdf", None),
        SignatureState::Unreadable
    );
}

#[test]
fn ambiguous_signature_markers_are_unreadable() {
    // Permissions with nothing readable behind them, and signature flags without
    // any signature field: the state cannot be verified.
    for catalog in [
        "<< /Type /Catalog /Pages 2 0 R /Perms << /DocMDP 9 0 R >> >>",
        "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [] /SigFlags 1 >> >>",
        "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] >> >>",
        "<< /Type /Catalog /Pages 2 0 R /AcroForm 7 >>",
    ] {
        let bytes = update(
            unsigned_pdf(),
            &[(1, catalog.into()), (4, "<< /FT /Foo /T (x) >>".into())],
            5,
        );
        assert_eq!(
            signature_state(&bytes, None),
            SignatureState::Unreadable,
            "{catalog}"
        );
    }
}

#[test]
fn signature_state_serializes_as_a_tagged_union() {
    let json = |state: &SignatureState| serde_json::to_value(state).unwrap();
    assert_eq!(
        json(&SignatureState::None),
        serde_json::json!({ "kind": "none" })
    );
    assert_eq!(
        json(&SignatureState::EmptyField),
        serde_json::json!({ "kind": "emptyField" })
    );
    assert_eq!(
        json(&SignatureState::Unreadable),
        serde_json::json!({ "kind": "unreadable" })
    );
    let signed = signature_state(&append_unrelated_update(signed_pdf()), None);
    assert_eq!(
        json(&signed),
        serde_json::json!({
            "kind": "signed",
            "signatures": [{
                "signer": SIGNER,
                "signedAt": SIGNED_AT,
                "status": "validButChanged",
                "coversWholeFile": false,
            }]
        })
    );
}

/// A document whose only signature value carries `byte_range` and `contents` (hex).
fn with_range(byte_range: &str, contents: &str) -> Vec<u8> {
    update(
        unsigned_pdf(),
        &[
            (
                1,
                "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [4 0 R] /SigFlags 3 >> >>"
                    .into(),
            ),
            (
                4,
                format!(
                    "<< /FT /Sig /T (S) /V << /Type /Sig /Name (Someone) \
                     /ByteRange {byte_range} /Contents <{contents}> >> >>"
                ),
            ),
        ],
        5,
    )
}

#[test]
fn hostile_byte_ranges_are_never_valid_and_never_panic() {
    let huge = usize::MAX;
    let cases = [
        ("[0 5 3 2]".to_string(), "overlapping ranges"),
        (format!("[0 {huge} {huge} {huge}]"), "overflowing sums"),
        ("[0 10 20]".to_string(), "three numbers"),
        ("[0 10 20 30 40]".to_string(), "five numbers"),
        ("[-1 10 20 30]".to_string(), "negative start"),
        ("[0 10 99999999 5]".to_string(), "past the end of the file"),
        ("[0 10 10 0]".to_string(), "empty gap"),
        ("[(a) 10 20 30]".to_string(), "non-numeric entries"),
        ("[5 10 20 30]".to_string(), "does not start at byte 0"),
    ];
    for (range, what) in cases {
        // A file the reader gives up on is as safe as a bad status: never `Valid`.
        match signature_state(&with_range(&range, "00112233"), None) {
            SignatureState::Unreadable => {}
            state => {
                let info = only_signature(state);
                assert!(
                    matches!(info.status, SigStatus::Modified | SigStatus::Unknown),
                    "{what}: {info:?}"
                );
            }
        }
    }
}

#[test]
fn a_range_that_does_not_start_at_byte_zero_is_unknown_even_with_a_valid_signature() {
    // Re-point a genuine signature's first range at a later start: the covered bytes no longer
    // include the header, so the document cannot be confirmed as signed.
    let signed = signed_pdf();
    let at = find_last(&signed, b"/ByteRange").unwrap();
    let open = at + signed[at..].iter().position(|&b| b == b'[').unwrap() + 1;
    let mut patched = signed.clone();
    patched[open] = b'1'; // "[0 …" becomes "[1 …"
    let info = only_signature(signature_state(&patched, None));
    assert_eq!(info.status, SigStatus::Unknown, "{info:?}");
}

#[test]
fn more_signatures_than_the_reader_handles_make_the_file_unreadable() {
    let fields: Vec<String> = (0..40).map(|i| format!("{} 0 R", 10 + i)).collect();
    let mut objects = vec![(
        1,
        format!(
            "<< /Type /Catalog /Pages 2 0 R /AcroForm << /Fields [{}] /SigFlags 3 >> >>",
            fields.join(" ")
        ),
    )];
    for i in 0..40u32 {
        objects.push((
            10 + i,
            "<< /FT /Sig /T (S) /V << /Type /Sig /Name (X) >> >>".into(),
        ));
    }
    let bytes = update(unsigned_pdf(), &objects, 60);
    // Reporting only the first few would hide the rest; fail closed instead.
    assert_eq!(signature_state(&bytes, None), SignatureState::Unreadable);
}
