//! The lossless pass: metadata strip, unused-object prune, stream recompression.
//! Savings are the sum of removed or shrunk stream content bytes (R10, R11).

use crate::images::encode_flate;
use crate::{Limits, Settings, Step, StepSaving};
use lopdf::{Dictionary, Document, Object, ObjectId};
use std::collections::BTreeMap;

pub(crate) fn lossless(
    doc: &mut Document,
    settings: &Settings,
    limits: &Limits,
) -> Vec<StepSaving> {
    let metadata = if settings.strip_metadata {
        strip_metadata(doc, limits)
    } else {
        0
    };
    let unused = if settings.remove_unused {
        prune(doc)
    } else {
        0
    };
    let streams = if settings.recompress_streams {
        recompress(doc, limits)
    } else {
        0
    };
    vec![
        StepSaving {
            step: Step::Metadata,
            bytes_saved: metadata,
        },
        StepSaving {
            step: Step::UnusedObjects,
            bytes_saved: unused,
        },
        StepSaving {
            step: Step::Streams,
            bytes_saved: streams,
        },
    ]
}

fn stream_len(doc: &Document, id: ObjectId) -> i64 {
    match doc.objects.get(&id) {
        Some(Object::Stream(s)) => s.content.len() as i64,
        _ => 0,
    }
}

/// Removes the object a dictionary entry points at, returning its stream size.
fn drop_ref(doc: &mut Document, value: &Object) -> i64 {
    match value {
        Object::Reference(id) => {
            let n = stream_len(doc, *id);
            doc.objects.remove(id);
            n
        }
        _ => 0,
    }
}

fn catalog_id(doc: &Document) -> Option<ObjectId> {
    doc.trailer.get(b"Root").ok()?.as_reference().ok()
}

fn is_pdfa(doc: &Document, meta: &Object, limits: &Limits) -> bool {
    let stream = match meta {
        Object::Reference(id) => doc.objects.get(id).and_then(|o| o.as_stream().ok()),
        Object::Stream(s) => Some(s),
        _ => None,
    };
    let Some(stream) = stream else {
        return false;
    };
    // If the packet cannot be decoded within the limit we cannot tell, so keep it.
    match stream.get_plain_content_with_limit(limits.max_stream_bytes) {
        Ok(bytes) => bytes.windows(10).any(|w| w == b"pdfaid:par"),
        Err(_) => true,
    }
}

fn strip_metadata(doc: &mut Document, limits: &Limits) -> i64 {
    let mut saved = 0;
    if let Some(root) = catalog_id(doc) {
        let meta = doc
            .objects
            .get(&root)
            .and_then(|o| o.as_dict().ok())
            .and_then(|d| d.get(b"Metadata").ok())
            .cloned();
        if let Some(meta) = meta {
            if !is_pdfa(doc, &meta, limits) {
                if let Some(Object::Dictionary(d)) = doc.objects.get_mut(&root) {
                    d.remove(b"Metadata");
                }
                saved += drop_ref(doc, &meta);
            }
        }
        let piece = take_key(doc, root, b"PieceInfo");
        if let Some(p) = piece {
            saved += drop_ref(doc, &p);
        }
    }
    let page_ids: Vec<ObjectId> = doc.get_pages().values().copied().collect();
    for page in page_ids {
        for key in [&b"Thumb"[..], &b"PieceInfo"[..]] {
            if let Some(v) = take_key(doc, page, key) {
                saved += drop_ref(doc, &v);
            }
        }
    }
    saved
}

fn take_key(doc: &mut Document, id: ObjectId, key: &[u8]) -> Option<Object> {
    match doc.objects.get_mut(&id) {
        Some(Object::Dictionary(d)) => d.remove(key),
        Some(Object::Stream(s)) => s.dict.remove(key),
        _ => None,
    }
}

pub(crate) fn prune(doc: &mut Document) -> i64 {
    let sizes: BTreeMap<ObjectId, i64> = doc
        .objects
        .iter()
        .filter_map(|(id, o)| o.as_stream().ok().map(|s| (*id, s.content.len() as i64)))
        .collect();
    let removed = doc.prune_objects();
    removed
        .iter()
        .map(|id| sizes.get(id).copied().unwrap_or(0))
        .sum()
}

/// Only unfiltered streams and a single FlateDecode with no predictor and only
/// direct parameters are eligible; anything else keeps its original bytes.
pub(crate) fn eligible(dict: &Dictionary) -> bool {
    match dict.get(b"Filter") {
        Err(_) => !has_any_params(dict),
        Ok(Object::Name(n)) => n == b"FlateDecode" && params_ok(dict),
        Ok(Object::Array(a)) => {
            a.len() == 1
                && matches!(&a[0], Object::Name(n) if n == b"FlateDecode")
                && params_ok(dict)
        }
        Ok(_) => false,
    }
}

fn has_any_params(dict: &Dictionary) -> bool {
    dict.get(b"DecodeParms").is_ok() || dict.get(b"DP").is_ok()
}

fn params_ok(dict: &Dictionary) -> bool {
    let direct = |o: &Object| match o {
        Object::Null => true,
        Object::Dictionary(d) => d.get(b"Predictor").is_err(),
        _ => false,
    };
    [&b"DecodeParms"[..], &b"DP"[..]]
        .iter()
        .all(|k| match dict.get(k) {
            Err(_) => true,
            Ok(Object::Array(a)) => a.iter().all(direct),
            Ok(o) => direct(o),
        })
}

fn is_skipped_type(dict: &Dictionary) -> bool {
    let name = |k: &[u8]| dict.get(k).ok().and_then(|o| o.as_name().ok());
    matches!(name(b"Subtype"), Some(b"Image"))
        || matches!(name(b"Type"), Some(b"XRef" | b"ObjStm" | b"Metadata"))
        || dict.get(b"F").is_ok()
}

/// Strict zlib decode: must be well formed to the end (checksum included) and
/// within `limit`. No raw-deflate fallback, no partial output.
pub(crate) fn strict_inflate(data: &[u8], limit: usize) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut out = Vec::new();
    flate2::read::ZlibDecoder::new(data)
        .take(limit as u64 + 1)
        .read_to_end(&mut out)
        .ok()?;
    (out.len() <= limit).then_some(out)
}

fn recompress(doc: &mut Document, limits: &Limits) -> i64 {
    let mut saved = 0i64;
    for obj in doc.objects.values_mut() {
        let Object::Stream(s) = obj else { continue };
        if is_skipped_type(&s.dict) || !eligible(&s.dict) {
            continue;
        }
        let plain = if s.dict.get(b"Filter").is_ok() {
            match strict_inflate(&s.content, limits.max_stream_bytes) {
                Some(p) => p,
                None => continue,
            }
        } else if s.content.len() <= limits.max_stream_bytes {
            s.content.clone()
        } else {
            continue;
        };
        let Some(packed) = encode_flate(&plain) else {
            continue;
        };
        if packed.len() < s.content.len() {
            saved += (s.content.len() - packed.len()) as i64;
            s.dict.remove(b"DecodeParms");
            s.dict.set("Filter", Object::Name(b"FlateDecode".to_vec()));
            s.set_content(packed);
        }
    }
    saved
}
