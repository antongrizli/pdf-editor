//! Task 1: `.p12` loading and detached CMS sign/verify round trips.
//!
//! Every `.p12` is generated here (self-signed test certificates, test-only
//! passwords); nothing is read from disk. The OpenSSL cross-checks skip when
//! `openssl` is not on PATH.

use std::path::PathBuf;
use std::process::Command;
use std::str::FromStr;
use std::sync::OnceLock;
use std::time::Duration;

use p12_keystore::{KeyStore, KeyStoreEntry, PrivateKeyChain};
use p256::pkcs8::EncodePrivateKey;
use rsa::signature::Keypair;
use rsa::Generate;
use sha2::{Digest, Sha256};
use sign::{load_identity, sign_digest, verify_cms, CmsOutcome, SignError};
use x509_cert::builder::{profile::cabf::Root, Builder, CertificateBuilder};
use x509_cert::der::Encode;
use x509_cert::name::Name;
use x509_cert::serial_number::SerialNumber;
use x509_cert::spki::SubjectPublicKeyInfo;
use x509_cert::time::Validity;

const PASSWORD: &str = "correct horse battery staple 42";
const DATA: &[u8] = b"%PDF-1.7 the two byte ranges a PDF signature covers";

fn digest(data: &[u8]) -> [u8; 32] {
    Sha256::digest(data).into()
}

fn name(cn: &str) -> Name {
    Name::from_str(&format!("CN={cn},O=PDF Editor Tests,C=US")).unwrap()
}

fn validity() -> Validity {
    Validity::from_now(Duration::from_secs(3600 * 24 * 365)).unwrap()
}

/// (PKCS#8 key DER, certificate DER) for a self-signed RSA-2048 test identity.
fn rsa_material() -> &'static (Vec<u8>, Vec<u8>) {
    static CELL: OnceLock<(Vec<u8>, Vec<u8>)> = OnceLock::new();
    CELL.get_or_init(|| {
        let key = rsa::pkcs1v15::SigningKey::<Sha256>::generate();
        let spki = SubjectPublicKeyInfo::from_key(&key.verifying_key()).unwrap();
        let builder = CertificateBuilder::new(
            Root::new(false, name("Test Signer RSA")).unwrap(),
            SerialNumber::from(1001u32),
            validity(),
            spki,
        )
        .unwrap();
        let cert = builder.build::<_, rsa::pkcs1v15::Signature>(&key).unwrap();
        let pkcs8 = key.to_pkcs8_der().unwrap().as_bytes().to_vec();
        (pkcs8, cert.to_der().unwrap())
    })
}

/// (PKCS#8 key DER, certificate DER) for a self-signed P-256 test identity.
fn p256_material() -> &'static (Vec<u8>, Vec<u8>) {
    static CELL: OnceLock<(Vec<u8>, Vec<u8>)> = OnceLock::new();
    CELL.get_or_init(|| {
        let key = p256::ecdsa::SigningKey::generate();
        let spki = SubjectPublicKeyInfo::from_key(key.verifying_key()).unwrap();
        let builder = CertificateBuilder::new(
            Root::new(false, name("Test Signer P256")).unwrap(),
            SerialNumber::from(2002u32),
            validity(),
            spki,
        )
        .unwrap();
        let cert = builder.build::<_, p256::ecdsa::DerSignature>(&key).unwrap();
        let pkcs8 = key.to_pkcs8_der().unwrap().as_bytes().to_vec();
        (pkcs8, cert.to_der().unwrap())
    })
}

fn p12_with_key(material: &(Vec<u8>, Vec<u8>), password: &str) -> Vec<u8> {
    let (key, cert) = material;
    let chain = PrivateKeyChain::new(
        vec![1u8, 2, 3, 4],
        p12_keystore::PrivateKey::from_der(key).unwrap(),
        [p12_keystore::Certificate::from_der(cert).unwrap()],
    );
    let mut store = KeyStore::new();
    store.add_entry("signer", KeyStoreEntry::PrivateKeyChain(chain));
    store.writer(password).write().unwrap()
}

fn rsa_p12() -> Vec<u8> {
    p12_with_key(rsa_material(), PASSWORD)
}

fn p256_p12() -> Vec<u8> {
    p12_with_key(p256_material(), PASSWORD)
}

#[test]
fn rsa_signature_verifies_for_same_digest_only() {
    let identity = load_identity(&rsa_p12(), PASSWORD).unwrap();
    let cms = sign_digest(&identity, digest(DATA)).unwrap();

    let check = verify_cms(&cms, digest(DATA));
    assert!(check.ok, "same digest must verify: {check:?}");
    assert_eq!(check.signer, "Test Signer RSA");

    assert_eq!(check.outcome, CmsOutcome::Valid);

    let changed = verify_cms(&cms, digest(b"a different document"));
    assert!(!changed.ok, "changed digest must not verify");
    assert_eq!(changed.outcome, CmsOutcome::DigestMismatch);
    assert_eq!(changed.signer, "Test Signer RSA");
}

#[test]
fn p256_signature_verifies_for_same_digest_only() {
    let identity = load_identity(&p256_p12(), PASSWORD).unwrap();
    let cms = sign_digest(&identity, digest(DATA)).unwrap();

    let check = verify_cms(&cms, digest(DATA));
    assert!(check.ok, "same digest must verify: {check:?}");
    assert_eq!(check.signer, "Test Signer P256");

    let changed = verify_cms(&cms, digest(b"tampered"));
    assert!(!changed.ok);
    assert_eq!(changed.outcome, CmsOutcome::DigestMismatch);
}

/// The raw signature value of the first SignerInfo, read with the cms crate.
fn signature_value(cms: &[u8]) -> Vec<u8> {
    use x509_cert::der::Decode;
    let info = cms::content_info::ContentInfo::from_der(cms).unwrap();
    let data = info
        .content
        .decode_as::<cms::signed_data::SignedData>()
        .unwrap();
    let signer = data.signer_infos.0.iter().next().unwrap();
    signer.signature.as_bytes().to_vec()
}

#[test]
fn tampered_signature_bytes_are_bad_signature() {
    for p12 in [rsa_p12(), p256_p12()] {
        let identity = load_identity(&p12, PASSWORD).unwrap();
        let mut cms = sign_digest(&identity, digest(DATA)).unwrap();
        assert_eq!(verify_cms(&cms, digest(DATA)).outcome, CmsOutcome::Valid);

        let sig = signature_value(&cms);
        let at = cms
            .windows(sig.len())
            .position(|w| w == sig.as_slice())
            .expect("signature bytes present in the DER");
        // Flip a byte in the middle of the value (for ECDSA: inside an INTEGER, so
        // the DER stays parseable and it is the maths that fails).
        cms[at + sig.len() / 2 + 3] ^= 0x01;
        let check = verify_cms(&cms, digest(DATA));
        assert!(!check.ok);
        assert_eq!(
            check.outcome,
            CmsOutcome::BadSignature,
            "{}",
            identity.signer_name()
        );
    }
}

#[test]
fn zero_padding_after_the_cms_is_ignored() {
    // A PDF /Contents placeholder is larger than the CMS and zero-filled.
    let identity = load_identity(&p256_p12(), PASSWORD).unwrap();
    let mut cms = sign_digest(&identity, digest(DATA)).unwrap();
    cms.resize(cms.len() + 4096, 0);
    assert!(verify_cms(&cms, digest(DATA)).ok);
    // Non-zero trailing bytes are not padding.
    let last = cms.len() - 1;
    cms[last] = 0x41;
    assert!(!verify_cms(&cms, digest(DATA)).ok);
}

#[test]
fn garbage_cms_is_not_ok() {
    let check = verify_cms(b"definitely not DER", digest(DATA));
    assert!(!check.ok);
    assert_eq!(check.outcome, CmsOutcome::Malformed);
    let empty = verify_cms(&[], digest(DATA));
    assert!(!empty.ok);
    assert_eq!(empty.outcome, CmsOutcome::Malformed);
}

#[test]
fn cms_carries_signing_certificate_v2_attribute() {
    // id-aa-signingCertificateV2 (1.2.840.113549.1.9.16.2.47), DER-encoded OID body.
    const OID: &[u8] = &[
        0x06, 0x0b, 0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x09, 0x10, 0x02, 0x2f,
    ];
    let identity = load_identity(&p256_p12(), PASSWORD).unwrap();
    let cms = sign_digest(&identity, digest(DATA)).unwrap();
    assert!(cms.windows(OID.len()).any(|w| w == OID));
    // ...and the hash of the signer certificate it names.
    let cert_hash = digest(&p256_material().1);
    assert!(cms.windows(32).any(|w| w == cert_hash));
}

#[test]
fn wrong_password_is_bad_password() {
    let err = load_identity(&rsa_p12(), "wrong password").unwrap_err();
    assert!(matches!(err, SignError::BadPassword), "got {err:?}");
}

#[test]
fn p12_without_private_key_is_no_private_key() {
    let mut store = KeyStore::new();
    let cert = p12_keystore::Certificate::from_der(&rsa_material().1).unwrap();
    store.add_entry("only-cert", KeyStoreEntry::Certificate(cert));
    let p12 = store.writer(PASSWORD).write().unwrap();

    let err = load_identity(&p12, PASSWORD).unwrap_err();
    assert!(matches!(err, SignError::NoPrivateKey), "got {err:?}");
}

#[test]
fn unreadable_file_is_invalid_p12() {
    for bytes in [&b"not a p12 file"[..], &[], &[0x30, 0x03, 0x02, 0x01, 0x03]] {
        let err = load_identity(bytes, PASSWORD).unwrap_err();
        assert!(matches!(err, SignError::InvalidP12), "got {err:?}");
    }
}

#[test]
fn key_without_its_certificate_is_no_certificate() {
    // RSA key packaged with the P-256 identity's certificate.
    let mixed = (rsa_material().0.clone(), p256_material().1.clone());
    let err = load_identity(&p12_with_key(&mixed, PASSWORD), PASSWORD).unwrap_err();
    assert!(matches!(err, SignError::NoCertificate), "got {err:?}");
}

#[test]
fn ed25519_key_is_unsupported_key() {
    // PKCS#8 Ed25519 key (RFC 8410 layout) with a fixed test seed.
    let mut pkcs8 = vec![
        0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04,
        0x20,
    ];
    pkcs8.extend_from_slice(&[7u8; 32]);
    let material = (pkcs8, rsa_material().1.clone());
    let err = load_identity(&p12_with_key(&material, PASSWORD), PASSWORD).unwrap_err();
    assert!(matches!(err, SignError::UnsupportedKey), "got {err:?}");
}

#[test]
fn errors_and_identity_never_show_the_password() {
    let secret = "s3cret-Pa55word-do-not-leak";
    let p12 = p12_with_key(p256_material(), secret);
    let mut errors = vec![
        load_identity(&p12, "s3cret-Pa55word-do-not-lea").unwrap_err(),
        load_identity(b"not a p12 file", secret).unwrap_err(),
        load_identity(&[], secret).unwrap_err(),
    ];
    let mut cert_only = KeyStore::new();
    cert_only.add_entry(
        "c",
        KeyStoreEntry::Certificate(
            p12_keystore::Certificate::from_der(&p256_material().1).unwrap(),
        ),
    );
    errors.push(load_identity(&cert_only.writer(secret).write().unwrap(), secret).unwrap_err());

    for err in &errors {
        for text in [format!("{err:?}"), format!("{err}")] {
            assert!(!text.contains(secret), "password leaked: {text}");
            assert!(!text.contains("s3cret"), "password prefix leaked: {text}");
        }
    }

    let identity = load_identity(&p12, secret).unwrap();
    let shown = format!("{identity:?}");
    assert!(!shown.contains(secret) && !shown.contains("s3cret"));
    // The private scalar must not be printed either (as bytes or hex).
    assert!(
        shown.len() < 200,
        "identity debug is suspiciously long: {shown}"
    );
}

// ---- OpenSSL cross-checks (skipped when openssl is unavailable) ----

fn openssl_available() -> bool {
    Command::new("openssl")
        .arg("version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn scratch_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sign-cms-test-{}-{tag}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn openssl_verifies(cms: &[u8], content: &[u8], tag: &str) -> (bool, String) {
    let dir = scratch_dir(tag);
    let sig = dir.join("sig.der");
    let data = dir.join("data.bin");
    std::fs::write(&sig, cms).unwrap();
    std::fs::write(&data, content).unwrap();
    let out = Command::new("openssl")
        .args([
            "cms",
            "-verify",
            "-noverify",
            "-binary",
            "-inform",
            "DER",
            "-in",
        ])
        .arg(&sig)
        .arg("-content")
        .arg(&data)
        .args(["-out", "/dev/null"])
        .output()
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    let log = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    (out.status.success(), log)
}

#[test]
fn openssl_verifies_rsa_and_p256_signatures() {
    if !openssl_available() {
        eprintln!("skipping: openssl not available");
        return;
    }
    for (tag, p12) in [("rsa", rsa_p12()), ("p256", p256_p12())] {
        let identity = load_identity(&p12, PASSWORD).unwrap();
        let cms = sign_digest(&identity, digest(DATA)).unwrap();
        let (ok, log) = openssl_verifies(&cms, DATA, tag);
        assert!(ok, "openssl rejected the {tag} signature: {log}");
        let (bad, _) = openssl_verifies(&cms, b"other content", &format!("{tag}-bad"));
        assert!(
            !bad,
            "openssl accepted the {tag} signature for other content"
        );
    }
}

/// `.p12` files made by OpenSSL itself: the modern default (PBES2 / AES-256 /
/// HMAC-SHA256) and the legacy 3DES / SHA-1 profile still common in the wild.
#[test]
fn loads_p12_files_written_by_openssl() {
    if !openssl_available() {
        eprintln!("skipping: openssl not available");
        return;
    }
    let dir = scratch_dir("openssl-p12");
    let (key_der, cert_der) = rsa_material();
    let key = dir.join("key.der");
    let cert = dir.join("cert.der");
    std::fs::write(&key, key_der).unwrap();
    std::fs::write(&cert, cert_der).unwrap();
    let to_pem = |input: &PathBuf, kind: &str| {
        let out = dir.join(format!("{kind}.pem"));
        let status = Command::new("openssl")
            .arg(kind)
            .args(["-inform", "DER", "-in"])
            .arg(input)
            .arg("-out")
            .arg(&out)
            .status()
            .unwrap();
        assert!(status.success());
        out
    };
    let key_pem = to_pem(&key, "pkey");
    let cert_pem = to_pem(&cert, "x509");

    let profiles: [(&str, &[&str]); 2] = [
        ("modern", &[]),
        (
            "legacy-3des",
            &[
                "-keypbe",
                "PBE-SHA1-3DES",
                "-certpbe",
                "PBE-SHA1-3DES",
                "-macalg",
                "sha1",
            ],
        ),
    ];
    for (label, extra) in profiles {
        let p12_path = dir.join(format!("{label}.p12"));
        let status = Command::new("openssl")
            .args(["pkcs12", "-export", "-inkey"])
            .arg(&key_pem)
            .arg("-in")
            .arg(&cert_pem)
            .args(extra)
            .args(["-passout", &format!("pass:{PASSWORD}"), "-out"])
            .arg(&p12_path)
            .status()
            .unwrap();
        assert!(
            status.success(),
            "openssl pkcs12 -export failed for {label}"
        );
        let p12 = std::fs::read(&p12_path).unwrap();

        let identity = load_identity(&p12, PASSWORD)
            .unwrap_or_else(|e| panic!("{label} .p12 from openssl did not load: {e:?}"));
        let cms = sign_digest(&identity, digest(DATA)).unwrap();
        assert!(verify_cms(&cms, digest(DATA)).ok, "{label}");
        assert!(matches!(
            load_identity(&p12, "nope").unwrap_err(),
            SignError::BadPassword
        ));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The other direction: a detached CMS made by `openssl cms -sign` (which adds a
/// signing-time attribute) verifies with our reader and reports its time.
#[test]
fn verifies_cms_written_by_openssl() {
    if !openssl_available() {
        eprintln!("skipping: openssl not available");
        return;
    }
    let dir = scratch_dir("openssl-sign");
    for (tag, (key_der, cert_der), cn) in [
        ("rsa", rsa_material(), "Test Signer RSA"),
        ("p256", p256_material(), "Test Signer P256"),
    ] {
        let key = dir.join(format!("{tag}-key.der"));
        let cert = dir.join(format!("{tag}-cert.der"));
        let cert_pem = dir.join(format!("{tag}-cert.pem"));
        let data = dir.join("data.bin");
        let sig = dir.join(format!("{tag}.p7s"));
        std::fs::write(&key, key_der).unwrap();
        std::fs::write(&cert, cert_der).unwrap();
        std::fs::write(&data, DATA).unwrap();
        let ok = Command::new("openssl")
            .args(["x509", "-inform", "DER", "-in"])
            .arg(&cert)
            .arg("-out")
            .arg(&cert_pem)
            .status()
            .unwrap()
            .success();
        assert!(ok);
        let ok = Command::new("openssl")
            .args([
                "cms", "-sign", "-binary", "-md", "sha256", "-outform", "DER",
            ])
            .args(["-keyform", "DER", "-inkey"])
            .arg(&key)
            .arg("-signer")
            .arg(&cert_pem)
            .arg("-in")
            .arg(&data)
            .arg("-out")
            .arg(&sig)
            .status()
            .unwrap()
            .success();
        assert!(ok, "openssl cms -sign failed for {tag}");
        let cms = std::fs::read(&sig).unwrap();

        let check = verify_cms(&cms, digest(DATA));
        assert!(check.ok, "{tag}: {check:?}");
        assert_eq!(check.signer, cn);
        let at = check.signed_at.expect("openssl adds signing-time");
        assert!(at.ends_with('Z') && at.len() == 20, "{tag}: {at}");
        assert!(!verify_cms(&cms, digest(b"other")).ok, "{tag}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Valid signatures this verifier cannot check (SHA-384 digest, RSA-PSS) are
/// `Unsupported`, never `BadSignature` or `DigestMismatch`.
#[test]
fn openssl_sha384_and_pss_signatures_are_unsupported() {
    if !openssl_available() {
        eprintln!("skipping: openssl not available");
        return;
    }
    let dir = scratch_dir("openssl-unsupported");
    let (key_der, cert_der) = rsa_material();
    let key = dir.join("key.der");
    let cert = dir.join("cert.der");
    let cert_pem = dir.join("cert.pem");
    let data = dir.join("data.bin");
    std::fs::write(&key, key_der).unwrap();
    std::fs::write(&cert, cert_der).unwrap();
    std::fs::write(&data, DATA).unwrap();
    assert!(Command::new("openssl")
        .args(["x509", "-inform", "DER", "-in"])
        .arg(&cert)
        .arg("-out")
        .arg(&cert_pem)
        .status()
        .unwrap()
        .success());
    let variants: [(&str, &[&str]); 2] = [
        ("sha384", &["-md", "sha384"]),
        ("pss", &["-md", "sha256", "-keyopt", "rsa_padding_mode:pss"]),
    ];
    for (tag, args) in variants {
        let sig = dir.join(format!("{tag}.p7s"));
        let ok = Command::new("openssl")
            .args(["cms", "-sign", "-binary", "-outform", "DER"])
            .args(["-keyform", "DER", "-inkey"])
            .arg(&key)
            .arg("-signer")
            .arg(&cert_pem)
            // After -signer: `-keyopt` applies to the preceding signer.
            .args(args)
            .arg("-in")
            .arg(&data)
            .arg("-out")
            .arg(&sig)
            .status()
            .unwrap()
            .success();
        assert!(ok, "openssl cms -sign failed for {tag}");
        let cms = std::fs::read(&sig).unwrap();
        // Sanity: OpenSSL itself accepts it.
        let (valid, log) = openssl_verifies(&cms, DATA, &format!("unsupported-{tag}"));
        assert!(valid, "{tag}: {log}");

        let check = verify_cms(&cms, digest(DATA));
        assert!(!check.ok, "{tag}");
        assert_eq!(check.outcome, CmsOutcome::Unsupported, "{tag}");
        assert_eq!(check.signer, "Test Signer RSA", "{tag}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
