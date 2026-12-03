//! Detached CMS (PKCS#7) SignedData over a caller-supplied SHA-256 digest.
//!
//! Signing follows PAdES baseline B-B: SHA-256, signed attributes `content-type`,
//! `message-digest` and ESS `signing-certificate-v2`, no `signing-time` (PAdES
//! puts the claimed signing time in the signature dictionary's `/M` instead).
//! Verification checks the message digest and the signature against the signer
//! certificate's public key; there is no chain, trust or revocation check.

use cms::builder::{SignedDataBuilder, SignerInfoBuilder};
use cms::cert::{CertificateChoices, IssuerAndSerialNumber};
use cms::content_info::ContentInfo;
use cms::signed_data::{EncapsulatedContentInfo, SignedData, SignerIdentifier, SignerInfo};
use const_oid::db::{rfc4519, rfc5911, rfc5912};
use der::asn1::{OctetString, SetOfVec};
use der::{Any, Decode, Encode, Reader, Sequence, SliceReader};
use sha2::{Digest, Sha256};
use spki::{AlgorithmIdentifierOwned, DecodePublicKey};
use x509_cert::attr::Attribute;
use x509_cert::ext::pkix::name::{GeneralName, GeneralNames};
use x509_cert::ext::pkix::SubjectKeyIdentifier;
use x509_cert::serial_number::SerialNumber;
use x509_cert::time::Time;
use x509_cert::Certificate;

use crate::p12::{Identity, SigningKey};
use crate::SignError;

/// Why a detached CMS signature did or did not verify.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmsOutcome {
    /// The signed message digest equals the expected digest and the signature
    /// verifies with the signer certificate's key.
    Valid,
    /// Readable and supported, but it signs a different digest (the covered
    /// bytes changed).
    DigestMismatch,
    /// Readable and supported, but the signature value does not verify (the
    /// signature or its signed attributes were altered).
    BadSignature,
    /// Well-formed, but uses something this verifier cannot check: a digest
    /// other than SHA-256, RSA-PSS, a key other than RSA or P-256, encapsulated
    /// content, or no signer certificate in the CMS. Not evidence of tampering.
    Unsupported,
    /// Not a readable detached CMS SignedData (bad DER, no signer info, missing
    /// or malformed required attributes).
    Malformed,
}

/// Result of checking a detached CMS signature against a digest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CmsCheck {
    /// Signer certificate's common name (or full subject); empty when no signer
    /// certificate could be found.
    pub signer: String,
    /// The CMS `signing-time` attribute (RFC 3339, UTC) when present.
    pub signed_at: Option<String>,
    /// What the check found; see [`CmsOutcome`].
    pub outcome: CmsOutcome,
    /// Shorthand for `outcome == CmsOutcome::Valid`.
    pub ok: bool,
}

/// ESS `SigningCertificateV2` (RFC 5035), with the default SHA-256 hash.
#[derive(Sequence)]
struct SigningCertificateV2 {
    certs: Vec<EssCertIdV2>,
}

/// `ESSCertIDv2`; `hashAlgorithm` is omitted because SHA-256 is its DEFAULT.
#[derive(Sequence)]
struct EssCertIdV2 {
    cert_hash: OctetString,
    issuer_serial: Option<IssuerSerial>,
}

#[derive(Sequence)]
struct IssuerSerial {
    issuer: GeneralNames,
    serial_number: SerialNumber,
}

fn sha256_alg() -> AlgorithmIdentifierOwned {
    AlgorithmIdentifierOwned {
        oid: rfc5912::ID_SHA_256,
        parameters: None,
    }
}

fn signing_certificate_v2(cert: &Certificate) -> Result<Attribute, der::Error> {
    let tbs = cert.tbs_certificate();
    let value = SigningCertificateV2 {
        certs: vec![EssCertIdV2 {
            cert_hash: OctetString::new(Sha256::digest(cert.to_der()?).to_vec())?,
            issuer_serial: Some(IssuerSerial {
                issuer: vec![GeneralName::DirectoryName(tbs.issuer().clone())],
                serial_number: tbs.serial_number().clone(),
            }),
        }],
    };
    let mut values = SetOfVec::new();
    values.insert(Any::encode_from(&value)?)?;
    Ok(Attribute {
        oid: rfc5911::ID_AA_SIGNING_CERTIFICATE_V_2,
        values,
    })
}

/// Builds a detached CMS SignedData (DER) whose message digest is `sha256`.
pub fn sign_digest(identity: &Identity, sha256: [u8; 32]) -> Result<Vec<u8>, SignError> {
    let fail = |_| SignError::Signing;
    let cert = &identity.cert;
    let content = EncapsulatedContentInfo {
        econtent_type: rfc5911::ID_DATA,
        econtent: None,
    };
    let sid = SignerIdentifier::IssuerAndSerialNumber(IssuerAndSerialNumber {
        issuer: cert.tbs_certificate().issuer().clone(),
        serial_number: cert.tbs_certificate().serial_number().clone(),
    });
    let mut signer_info = SignerInfoBuilder::new(sid, sha256_alg(), &content, Some(&sha256))
        .map_err(|_| SignError::Signing)?;
    signer_info
        .add_signed_attribute(signing_certificate_v2(cert).map_err(fail)?)
        .map_err(|_| SignError::Signing)?;

    let mut builder = SignedDataBuilder::new(&content);
    builder
        .add_digest_algorithm(sha256_alg())
        .map_err(|_| SignError::Signing)?;
    for c in &identity.certs {
        builder
            .add_certificate(CertificateChoices::Certificate(c.clone()))
            .map_err(|_| SignError::Signing)?;
    }
    match &identity.key {
        SigningKey::Rsa(key) => {
            builder.add_signer_info::<_, rsa::pkcs1v15::Signature>(signer_info, key)
        }
        SigningKey::P256(key) => {
            builder.add_signer_info::<_, p256::ecdsa::DerSignature>(signer_info, key)
        }
    }
    .map_err(|_| SignError::Signing)?;

    builder
        .build()
        .map_err(|_| SignError::Signing)?
        .to_der()
        .map_err(fail)
}

/// Checks a detached CMS signature against `sha256`. Never fails: the result's
/// [`CmsOutcome`] says why it is not valid. Zero bytes after the DER (the padding
/// of a PDF `/Contents` placeholder) are ignored. Only the first `SignerInfo` is
/// checked; PDF signatures (and everything `sign_digest` writes) have exactly one.
pub fn verify_cms(cms: &[u8], sha256: [u8; 32]) -> CmsCheck {
    let mut check = CmsCheck {
        signer: String::new(),
        signed_at: None,
        outcome: CmsOutcome::Malformed,
        ok: false,
    };
    let Some(signed_data) = decode_signed_data(cms) else {
        return check;
    };
    let Some(signer_info) = signed_data.signer_infos.0.iter().next() else {
        return check;
    };
    let cert = find_signer_cert(&signed_data, &signer_info.sid);
    if let Some(cert) = cert {
        check.signer = display_name(cert);
    }
    check.signed_at = signing_time(signer_info);
    check.outcome = match cert {
        _ if signed_data.encap_content_info.econtent.is_some() => CmsOutcome::Unsupported,
        None => CmsOutcome::Unsupported,
        Some(cert) => check_signature(signer_info, cert, &sha256),
    };
    check.ok = check.outcome == CmsOutcome::Valid;
    check
}

fn decode_signed_data(cms: &[u8]) -> Option<SignedData> {
    let mut reader = SliceReader::new(cms).ok()?;
    let info = ContentInfo::decode(&mut reader).ok()?;
    let rest = reader.read_slice(reader.remaining_len()).ok()?;
    if rest.iter().any(|&b| b != 0) || info.content_type != rfc5911::ID_SIGNED_DATA {
        return None;
    }
    info.content.decode_as::<SignedData>().ok()
}

fn find_signer_cert<'a>(data: &'a SignedData, sid: &SignerIdentifier) -> Option<&'a Certificate> {
    let certs = data
        .certificates
        .as_ref()?
        .0
        .iter()
        .filter_map(|c| match c {
            CertificateChoices::Certificate(cert) => Some(cert),
            _ => None,
        });
    for cert in certs {
        let tbs = cert.tbs_certificate();
        let matches = match sid {
            SignerIdentifier::IssuerAndSerialNumber(id) => {
                tbs.issuer() == &id.issuer && tbs.serial_number() == &id.serial_number
            }
            SignerIdentifier::SubjectKeyIdentifier(ski) => tbs
                .get_extension::<SubjectKeyIdentifier>()
                .ok()
                .flatten()
                .is_some_and(|(_, own)| own == *ski),
        };
        if matches {
            return Some(cert);
        }
    }
    None
}

/// Common name of the certificate subject, or the whole subject.
pub(crate) fn display_name(cert: &Certificate) -> String {
    let subject = cert.tbs_certificate().subject();
    subject
        .iter()
        .filter(|atv| atv.oid == rfc4519::CN)
        .filter_map(|atv| {
            x509_cert::ext::pkix::name::DirectoryString::try_from(&atv.value)
                .ok()
                .map(|s| s.value().into_owned())
        })
        .last()
        .unwrap_or_else(|| subject.to_string())
}

fn attribute_values<'a>(
    info: &'a SignerInfo,
    oid: const_oid::ObjectIdentifier,
) -> impl Iterator<Item = &'a Attribute> + 'a {
    info.signed_attrs
        .iter()
        .flat_map(|attrs| attrs.iter())
        .filter(move |a| a.oid == oid)
}

fn single_value(info: &SignerInfo, oid: const_oid::ObjectIdentifier) -> Option<&Any> {
    let mut attrs = attribute_values(info, oid);
    let attr = attrs.next()?;
    if attrs.next().is_some() || attr.values.len() != 1 {
        return None;
    }
    attr.values.iter().next()
}

fn signing_time(info: &SignerInfo) -> Option<String> {
    let time = single_value(info, rfc5911::ID_SIGNING_TIME)?
        .decode_as::<Time>()
        .ok()?;
    Some(time.to_date_time().to_string())
}

fn check_signature(info: &SignerInfo, cert: &Certificate, sha256: &[u8; 32]) -> CmsOutcome {
    use rsa::signature::hazmat::PrehashVerifier;
    use CmsOutcome::*;
    if info.digest_alg.oid != rfc5912::ID_SHA_256 {
        return Unsupported;
    }
    // With signed attributes the signature covers their DER (as a SET OF) and the
    // message-digest attribute must equal the content digest. Without them it
    // covers the content digest directly.
    let signed: Vec<u8> = match &info.signed_attrs {
        Some(attrs) => {
            let Some(digest) = single_value(info, rfc5911::ID_MESSAGE_DIGEST)
                .and_then(|v| v.decode_as::<OctetString>().ok())
            else {
                return Malformed;
            };
            let type_ok = single_value(info, rfc5911::ID_CONTENT_TYPE)
                .and_then(|v| v.decode_as::<const_oid::ObjectIdentifier>().ok())
                .is_some_and(|oid| oid == rfc5911::ID_DATA);
            if !type_ok {
                return Malformed;
            }
            if digest.as_bytes() != sha256 {
                return DigestMismatch;
            }
            match attrs.to_der() {
                Ok(der) => Sha256::digest(der).to_vec(),
                Err(_) => return Malformed,
            }
        }
        None => sha256.to_vec(),
    };
    let spki_info = cert.tbs_certificate().subject_public_key_info();
    let Ok(spki) = spki_info.to_der() else {
        return Malformed;
    };
    let signature = info.signature.as_bytes();
    let alg = info.signature_algorithm.oid;
    let verified = match spki_info.algorithm.oid {
        rfc5912::RSA_ENCRYPTION => {
            // RSA-PSS and non-SHA-256 RSA variants land here as Unsupported.
            if alg != rfc5912::RSA_ENCRYPTION && alg != rfc5912::SHA_256_WITH_RSA_ENCRYPTION {
                return Unsupported;
            }
            let Ok(key) = rsa::pkcs1v15::VerifyingKey::<Sha256>::from_public_key_der(&spki) else {
                return Unsupported;
            };
            let Ok(sig) = rsa::pkcs1v15::Signature::try_from(signature) else {
                return BadSignature;
            };
            key.verify_prehash(&signed, &sig).is_ok()
        }
        rfc5912::ID_EC_PUBLIC_KEY => {
            if alg != rfc5912::ECDSA_WITH_SHA_256 && alg != rfc5912::ID_EC_PUBLIC_KEY {
                return Unsupported;
            }
            // Fails for curves other than P-256.
            let Ok(key) = p256::ecdsa::VerifyingKey::from_public_key_der(&spki) else {
                return Unsupported;
            };
            let Ok(sig) = p256::ecdsa::Signature::from_der(signature) else {
                return BadSignature;
            };
            key.verify_prehash(&signed, &sig).is_ok()
        }
        _ => return Unsupported,
    };
    if verified {
        Valid
    } else {
        BadSignature
    }
}
