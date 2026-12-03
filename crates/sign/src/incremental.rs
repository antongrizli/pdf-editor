use std::fmt::Write as _;
use std::io::Write as _;
use std::time::SystemTime;

use lopdf::{
    dictionary, text_string, Dictionary, Document, IncrementalDocument, LoadOptions, Object,
    Stream, StringFormat, Writer,
};
use sha2::{Digest, Sha256};

use crate::appearance_font::AppearanceFont;
use crate::{sign_digest, signature_state_of, Identity, SignError, SignatureState};

/// Room for the DER CMS (signature plus the signer's certificate chain), 16 KiB as in the design.
const CONTENTS_BYTES: usize = 16_384;
const RANGE_SENTINEL: i64 = 9_123_456_789;

/// A visible widget on a zero-based page. The matrix maps a unit square into PDF user space,
/// preserving the orientation of the displayed page. Image streams may include an alpha mask.
pub struct Appearance {
    pub page: u32,
    pub matrix: [f32; 6],
    pub width: f32,
    pub height: f32,
    pub image: Option<(Stream, Option<Stream>)>,
}

fn list(doc: &Document, dict: &Dictionary, key: &[u8]) -> Result<Vec<Object>, SignError> {
    if !dict.has(key) {
        return Ok(Vec::new());
    }
    dict.get_deref(key, doc)
        .and_then(Object::as_array)
        .cloned()
        .map_err(|_| SignError::InvalidPdf)
}

fn date() -> Result<(String, String), SignError> {
    let now = der::DateTime::from_system_time(SystemTime::now()).map_err(|_| SignError::Signing)?;
    let (y, m, d) = (now.year(), now.month(), now.day());
    let (h, mm, s) = (now.hour(), now.minutes(), now.seconds());
    Ok((
        format!("D:{y:04}{m:02}{d:02}{h:02}{mm:02}{s:02}Z"),
        format!("{y:04}-{m:02}-{d:02} {h:02}:{mm:02} UTC"),
    ))
}

fn appearance_stream(
    doc: &mut Document,
    appearance: Appearance,
    signer: &str,
    date: &str,
) -> Result<([f32; 4], lopdf::ObjectId), SignError> {
    let Appearance {
        matrix: [a, b, c, d, e, f],
        width,
        height,
        image,
        ..
    } = appearance;
    if ![a, b, c, d, e, f, width, height]
        .into_iter()
        .all(f32::is_finite)
        || width < 1.0
        || height < 1.0
    {
        return Err(SignError::Signing);
    }
    let left = e + a.min(0.0) + c.min(0.0);
    let bottom = f + b.min(0.0) + d.min(0.0);
    let right = e + a.max(0.0) + c.max(0.0);
    let top = f + b.max(0.0) + d.max(0.0);
    let rotation = [
        a / width,
        b / width,
        c / height,
        d / height,
        e - left,
        f - bottom,
    ];
    let signer = signer
        .chars()
        .filter(|ch| !ch.is_control())
        .take(160)
        .collect::<String>();
    let lines = [signer.as_str(), date];
    let font = AppearanceFont::embed(doc, &lines)?;
    let mut resources = dictionary! { "Font" => dictionary! { "F" => font.id } };
    let inset = 4.0_f32.min(width / 8.0).min(height / 8.0);
    let mut content = format!("q 1 g 0 0 {width:.6} {height:.6} re f 0 g\n");
    let text_x = if let Some((mut image, alpha)) = image {
        let dim = |key: &[u8]| {
            image
                .dict
                .get(key)
                .and_then(Object::as_i64)
                .map_err(|_| SignError::Signing)
        };
        let aspect = dim(b"Width")? as f32 / dim(b"Height")? as f32;
        if let Some(alpha) = alpha {
            image.dict.set("SMask", doc.add_object(alpha));
        }
        resources.set("XObject", dictionary! { "Stamp" => doc.add_object(image) });
        let image_w = (width * 0.4).min((height - 2.0 * inset) * aspect);
        let image_h = image_w / aspect;
        let y = (height - image_h) / 2.0;
        writeln!(
            content,
            "q {image_w:.6} 0 0 {image_h:.6} {inset:.6} {y:.6} cm /Stamp Do Q"
        )
        .map_err(|_| SignError::Signing)?;
        image_w + 2.0 * inset
    } else {
        inset
    };
    let mut bytes = content.into_bytes();
    for (i, line) in lines.into_iter().enumerate() {
        let (encoded, advance) = font.encode(line);
        let size = 11.0_f32
            .min(height / 4.0)
            .min((width - text_x - inset) / advance.max(1.0));
        let y = height / 2.0 + (0.3 - i as f32 * 1.4) * size;
        write!(bytes, "BT /F {size:.6} Tf {text_x:.6} {y:.6} Td ")
            .map_err(|_| SignError::Signing)?;
        Writer::write_object(&mut bytes, &encoded).map_err(|_| SignError::Signing)?;
        bytes.extend_from_slice(b" Tj ET\n");
    }
    bytes.extend_from_slice(b"Q\n");
    let form = Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form", "Resources" => resources,
            "BBox" => vec![0.into(), 0.into(), Object::Real(width), Object::Real(height)],
            "Matrix" => rotation.into_iter().map(Object::Real).collect::<Vec<_>>(),
        },
        bytes,
    );
    Ok(([left, bottom, right, top], doc.add_object(form)))
}

/// Signs the complete new PDF revision, keeping every byte of the input as a prefix.
pub fn sign_pdf(
    pdf: &[u8],
    identity: &Identity,
    appearance: Option<Appearance>,
) -> Result<Vec<u8>, SignError> {
    let options = LoadOptions {
        max_decompressed_size: Some(64 * 1024 * 1024),
        ..LoadOptions::default()
    };
    let previous =
        Document::load_mem_with_options(pdf, options).map_err(|_| SignError::InvalidPdf)?;
    if previous.is_encrypted() || previous.encryption_state.is_some() {
        return Err(SignError::Encrypted);
    }
    if previous.xref_start == 0
        || previous.max_id > u32::MAX - 12
        || pdf.len() > u32::MAX as usize / 2
    {
        return Err(SignError::InvalidPdf);
    }
    match signature_state_of(&previous, pdf) {
        SignatureState::Signed(_) => return Err(SignError::AlreadySigned),
        SignatureState::Unreadable => return Err(SignError::InvalidPdf),
        SignatureState::None | SignatureState::EmptyField => {}
    }
    let invalid = |_| SignError::InvalidPdf;
    let page = appearance.as_ref().map_or(0, |appearance| appearance.page);
    let page_id = *previous
        .get_pages()
        .get(&page.checked_add(1).ok_or(SignError::InvalidPdf)?)
        .ok_or(SignError::InvalidPdf)?;
    let mut page = previous.get_dictionary(page_id).map_err(invalid)?.clone();
    let catalog_id = previous
        .trailer
        .get(b"Root")
        .and_then(Object::as_reference)
        .map_err(invalid)?;
    let mut catalog = previous
        .get_dictionary(catalog_id)
        .map_err(invalid)?
        .clone();
    let mut form = if catalog.has(b"AcroForm") {
        catalog
            .get_deref(b"AcroForm", &previous)
            .and_then(Object::as_dict)
            .map_err(invalid)?
            .clone()
    } else {
        Dictionary::new()
    };
    let mut fields = list(&previous, &form, b"Fields")?;
    let mut annotations = list(&previous, &page, b"Annots")?;
    let mut update = IncrementalDocument::create_from(pdf.to_vec(), previous);
    let doc = &mut update.new_document;
    doc.trailer.remove(b"XRefStm");

    let (pdf_date, date_label) = date()?;
    let signer = identity.signer_name();
    let range = Object::Array(vec![
        0.into(),
        RANGE_SENTINEL.into(),
        RANGE_SENTINEL.into(),
        RANGE_SENTINEL.into(),
    ]);
    let contents = Object::String(vec![0; CONTENTS_BYTES], StringFormat::Hexadecimal);
    let signature = Object::Dictionary(dictionary! {
        "Type" => "Sig", "Filter" => "Adobe.PPKLite", "SubFilter" => "ETSI.CAdES.detached",
        "M" => Object::string_literal(pdf_date), "Name" => text_string(&signer),
        "ByteRange" => range.clone(), "Contents" => contents.clone(),
    });
    let signature_id = doc.add_object(signature.clone());
    let mut widget = dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Sig", "F" => 4,
        "T" => text_string(&format!("PDFEditorSignature{}", signature_id.0)),
        "P" => page_id, "V" => signature_id,
        "Rect" => vec![Object::Integer(0); 4],
    };
    if let Some(appearance) = appearance {
        let (rect, normal) = appearance_stream(doc, appearance, &signer, &date_label)?;
        widget.set(
            "Rect",
            rect.into_iter().map(Object::Real).collect::<Vec<_>>(),
        );
        widget.set("AP", dictionary! { "N" => normal });
    }
    let widget = doc.add_object(widget);
    fields.push(widget.into());
    annotations.push(widget.into());
    page.set("Annots", annotations);
    form.set("Fields", fields);
    form.set("SigFlags", 3);
    catalog.set("AcroForm", doc.add_object(form));
    doc.set_object(catalog_id, catalog);
    doc.set_object(page_id, page);

    let mut bytes = Vec::new();
    update.save_to(&mut bytes).map_err(|_| SignError::Signing)?;
    let serialize = |value| {
        let mut out = Vec::new();
        Writer::write_object(&mut out, value).map_err(|_| SignError::Signing)?;
        Ok::<_, SignError>(out)
    };
    let signature = serialize(&signature)?;
    let range = serialize(&range)?;
    let contents = serialize(&contents)?;
    let locate = |haystack: &[u8], needle: &[u8]| {
        let mut matches = haystack
            .windows(needle.len())
            .enumerate()
            .filter(|(_, bytes)| *bytes == needle);
        let offset = matches.next().ok_or(SignError::Signing)?.0;
        if matches.next().is_some() {
            return Err(SignError::Signing);
        }
        Ok(offset)
    };
    let signature_start = pdf.len() + locate(&bytes[pdf.len()..], &signature)?;
    let start = signature_start + locate(&signature, &contents)?;
    let end = start + contents.len();
    let range_start = signature_start + locate(&signature, &range)?;
    let replacement = format!("[0 {:<10} {:<10} {:<10}]", start, end, bytes.len() - end);
    if replacement.len() != range.len() {
        return Err(SignError::Signing);
    }
    bytes[range_start..range_start + range.len()].copy_from_slice(replacement.as_bytes());

    let mut hasher = Sha256::new();
    hasher.update(&bytes[..start]);
    hasher.update(&bytes[end..]);
    let cms = sign_digest(identity, hasher.finalize().into())?;
    if cms.len() > CONTENTS_BYTES {
        return Err(SignError::Signing);
    }
    let hex = b"0123456789ABCDEF";
    for (pair, byte) in bytes[start + 1..end - 1]
        .as_chunks_mut::<2>()
        .0
        .iter_mut()
        .zip(cms)
    {
        pair.copy_from_slice(&[hex[(byte >> 4) as usize], hex[(byte & 15) as usize]]);
    }
    Ok(bytes)
}
