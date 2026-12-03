//! `.p12` / `.pfx` identity loading.

use std::fmt;

use der::{Decode, Encode};
use p12_keystore::Pkcs12Archive;
use p256::pkcs8::DecodePrivateKey;
use sha2::Sha256;
use spki::EncodePublicKey;
use x509_cert::Certificate;
use zeroize::Zeroizing;

use crate::SignError;

/// A private key plus its certificate, ready to sign. Holds no password.
pub struct Identity {
    pub(crate) key: SigningKey,
    /// The certificate whose public key matches `key`.
    pub(crate) cert: Certificate,
    /// Every certificate in the file (the signer's first), embedded in the CMS
    /// so verifiers can build a chain.
    pub(crate) certs: Vec<Certificate>,
}

pub(crate) enum SigningKey {
    Rsa(rsa::pkcs1v15::SigningKey<Sha256>),
    P256(p256::ecdsa::SigningKey),
}

impl SigningKey {
    fn kind(&self) -> &'static str {
        match self {
            SigningKey::Rsa(_) => "RSA",
            SigningKey::P256(_) => "ECDSA P-256",
        }
    }

    /// DER `SubjectPublicKeyInfo` of the public half.
    fn public_key_der(&self) -> Result<Vec<u8>, SignError> {
        use rsa::signature::Keypair;
        let doc = match self {
            SigningKey::Rsa(k) => k.verifying_key().to_public_key_der(),
            SigningKey::P256(k) => k.verifying_key().to_public_key_der(),
        };
        doc.map(|d| d.as_bytes().to_vec())
            .map_err(|_| SignError::UnsupportedKey)
    }
}

impl Identity {
    /// The signer's display name: the certificate subject's common name, or the
    /// whole subject when it has none.
    pub fn signer_name(&self) -> String {
        crate::cms::display_name(&self.cert)
    }
}

impl fmt::Debug for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Identity")
            .field("signer", &self.signer_name())
            .field("key", &self.key.kind())
            .field("certs", &self.certs.len())
            .finish()
    }
}

/// Decodes a `.p12`/`.pfx` file. Supports PBES2 (AES, PBKDF2-HMAC-SHA-2; the
/// OpenSSL 3+ default) and the legacy PKCS#12 3DES/RC2 profiles. The first private
/// key with a matching certificate in the file wins.
pub fn load_identity(p12: &[u8], password: &str) -> Result<Identity, SignError> {
    let password = Zeroizing::new(password.to_owned());
    let archive = Pkcs12Archive::from_pkcs12(p12, password.as_str()).map_err(map_p12_error)?;
    drop(password);

    if archive.keys.is_empty() {
        return Err(SignError::NoPrivateKey);
    }
    let certs: Vec<Certificate> = archive
        .certs
        .iter()
        .filter_map(|bag| Certificate::from_der(bag.cert.as_der()).ok())
        .collect();

    let mut saw_supported_key = false;
    for bag in &archive.keys {
        let Ok(key) = parse_key(bag.key.as_der()) else {
            continue;
        };
        saw_supported_key = true;
        let public = key.public_key_der()?;
        let matching = certs.iter().position(|cert| {
            cert.tbs_certificate()
                .subject_public_key_info()
                .to_der()
                .is_ok_and(|der| der == public)
        });
        if let Some(index) = matching {
            let mut ordered = certs.clone();
            let cert = ordered.remove(index);
            ordered.insert(0, cert.clone());
            return Ok(Identity {
                key,
                cert,
                certs: ordered,
            });
        }
    }
    Err(if saw_supported_key {
        SignError::NoCertificate
    } else {
        SignError::UnsupportedKey
    })
}

fn parse_key(pkcs8: &[u8]) -> Result<SigningKey, SignError> {
    // Our own copy of the decrypted key bytes is wiped when this returns.
    let pkcs8 = Zeroizing::new(pkcs8.to_vec());
    let info = p256::pkcs8::PrivateKeyInfoRef::try_from(pkcs8.as_slice())
        .map_err(|_| SignError::UnsupportedKey)?;
    match info.algorithm.oid {
        const_oid::db::rfc5912::RSA_ENCRYPTION => {
            rsa::pkcs1v15::SigningKey::<Sha256>::from_pkcs8_der(&pkcs8)
                .map(SigningKey::Rsa)
                .map_err(|_| SignError::UnsupportedKey)
        }
        // Only P-256 parses here; other curves are refused as unsupported.
        const_oid::db::rfc5912::ID_EC_PUBLIC_KEY => p256::ecdsa::SigningKey::from_pkcs8_der(&pkcs8)
            .map(SigningKey::P256)
            .map_err(|_| SignError::UnsupportedKey),
        _ => Err(SignError::UnsupportedKey),
    }
}

/// Maps decoder errors without keeping any of their text.
fn map_p12_error(err: p12_keystore::error::Error) -> SignError {
    use p12_keystore::error::Error as E;
    match err {
        // A MAC mismatch is the normal wrong-password signal. Files without a MAC
        // fail while decrypting instead (bad padding / PKCS#5 failure); that is a
        // heuristic: a corrupt encrypted bag with the right password would also be
        // reported as BadPassword, which is the more useful message in practice.
        E::MacError(_) | E::UnpadError | E::Pkcs5Error(_) => SignError::BadPassword,
        _ => SignError::InvalidP12,
    }
}
