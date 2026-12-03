//! Decides whether an image XObject may be recompressed. Fails closed: anything
//! not fully understood is skipped with a typed reason. Every reference the
//! decision depends on (`/Filter`, `/DecodeParms`, `/ColorSpace`, `/Decode`,
//! sizes) is resolved explicitly, because lopdf does not dereference them.

use crate::{Limits, SkipReason};
use lopdf::{Dictionary, Document, Object, Stream};

const MAX_CHAIN: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Codec {
    Dct,
    Flate,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Eligible {
    pub codec: Codec,
    /// 1 (gray) or 3 (RGB).
    pub components: u8,
    /// Packed input sample size for an Indexed colour space.
    pub indexed_bits: Option<u8>,
    pub width: u32,
    pub height: u32,
    /// Flate only: the data carries PNG row predictors (`/Predictor` 10..=15) whose
    /// `/Columns`, `/Colors` and `/BitsPerComponent` were verified against the image.
    pub png_predictor: bool,
}

pub(crate) fn deref<'a>(doc: &'a Document, o: &'a Object) -> Option<&'a Object> {
    let mut cur = o;
    for _ in 0..MAX_CHAIN {
        match cur {
            Object::Reference(id) => cur = doc.objects.get(id)?,
            other => return Some(other),
        }
    }
    None
}

pub(crate) fn get<'a>(doc: &'a Document, d: &'a Dictionary, key: &[u8]) -> Option<&'a Object> {
    d.get(key).ok().and_then(|o| deref(doc, o))
}

fn number(o: &Object) -> Option<f64> {
    match o {
        Object::Integer(i) => Some(*i as f64),
        Object::Real(r) => Some(f64::from(*r)),
        _ => None,
    }
}

/// A positive integer dimension (`None` when missing, non-integer, zero or too big).
fn dimension(doc: &Document, d: &Dictionary, key: &[u8]) -> Option<u32> {
    match get(doc, d, key)? {
        Object::Integer(i) if *i > 0 => u32::try_from(*i).ok(),
        _ => None,
    }
}

fn is_default_decode(doc: &Document, decode: &Object, components: usize) -> bool {
    let Object::Array(items) = decode else {
        return false;
    };
    if items.len() != components * 2 {
        return false;
    }
    items.iter().enumerate().all(|(i, o)| {
        let want = (i % 2) as f64;
        deref(doc, o).and_then(number) == Some(want)
    })
}

enum Space {
    Components(usize),
    Skip(SkipReason),
}

fn name_space(name: &[u8]) -> Space {
    match name {
        b"DeviceGray" | b"CalGray" | b"G" => Space::Components(1),
        b"DeviceRGB" | b"CalRGB" | b"RGB" => Space::Components(3),
        b"DeviceCMYK" | b"CMYK" => Space::Skip(SkipReason::Cmyk),
        b"Indexed" | b"I" => Space::Skip(SkipReason::Indexed),
        _ => Space::Skip(SkipReason::OtherColorSpace),
    }
}

/// Non-palette colour spaces supported by the image encoder.
fn color_space(doc: &Document, dict: &Dictionary) -> Result<usize, SkipReason> {
    let Some(cs) = get(doc, dict, b"ColorSpace") else {
        return Err(SkipReason::Damaged);
    };
    let space = match cs {
        Object::Name(n) => name_space(n),
        Object::Array(a) => match a.first().and_then(|o| deref(doc, o)) {
            Some(Object::Name(n)) if n == b"ICCBased" => {
                let n = a
                    .get(1)
                    .and_then(|o| deref(doc, o))
                    .and_then(|o| match o {
                        Object::Stream(s) => Some(&s.dict),
                        _ => None,
                    })
                    .and_then(|d| get(doc, d, b"N"));
                match n {
                    Some(Object::Integer(1)) => Space::Components(1),
                    Some(Object::Integer(3)) => Space::Components(3),
                    Some(Object::Integer(4)) => Space::Skip(SkipReason::Cmyk),
                    _ => Space::Skip(SkipReason::OtherColorSpace),
                }
            }
            Some(Object::Name(n)) if a.len() == 1 => name_space(n),
            Some(Object::Name(n)) if n == b"CalGray" => Space::Components(1),
            Some(Object::Name(n)) if n == b"CalRGB" => Space::Components(3),
            Some(Object::Name(n)) if n == b"Indexed" || n == b"I" => {
                Space::Skip(SkipReason::Indexed)
            }
            _ => Space::Skip(SkipReason::OtherColorSpace),
        },
        _ => Space::Skip(SkipReason::OtherColorSpace),
    };
    match space {
        Space::Components(n) => Ok(n),
        Space::Skip(r) => Err(r),
    }
}

/// The resolved filter names, in order. `None` when the entry is malformed.
fn filter_chain(doc: &Document, dict: &Dictionary) -> Option<Vec<Vec<u8>>> {
    let Ok(f) = dict.get(b"Filter") else {
        return Some(Vec::new());
    };
    match deref(doc, f)? {
        Object::Name(n) => Some(vec![n.clone()]),
        Object::Array(a) if a.len() <= MAX_CHAIN => a
            .iter()
            .map(|o| match deref(doc, o)? {
                Object::Name(n) => Some(n.clone()),
                _ => None,
            })
            .collect(),
        _ => None,
    }
}

/// The single `/DecodeParms` dictionary matching a one-filter chain, if any.
/// `Err(())` means present but not understood.
fn decode_parms<'a>(doc: &'a Document, dict: &'a Dictionary) -> Result<Option<&'a Dictionary>, ()> {
    let Ok(p) = dict.get(b"DecodeParms") else {
        return Ok(None);
    };
    match deref(doc, p).ok_or(())? {
        Object::Null => Ok(None),
        Object::Dictionary(d) => Ok(Some(d)),
        Object::Array(a) if a.len() == 1 => match deref(doc, &a[0]).ok_or(())? {
            Object::Null => Ok(None),
            Object::Dictionary(d) => Ok(Some(d)),
            _ => Err(()),
        },
        _ => Err(()),
    }
}

/// Flate: `Ok(png_predictor)`. Only no predictor (or 1) and the PNG predictors with
/// matching geometry are accepted.
fn flate_parms(
    doc: &Document,
    stream: &Stream,
    components: usize,
    width: u32,
    bits: u8,
) -> Result<bool, SkipReason> {
    let parms = decode_parms(doc, &stream.dict).map_err(|()| SkipReason::OtherFilter)?;
    let Some(p) = parms else {
        return Ok(false);
    };
    let int = |key: &[u8], default: i64| match get(doc, p, key) {
        None | Some(Object::Null) => Some(default),
        Some(Object::Integer(i)) => Some(*i),
        _ => None,
    };
    match int(b"Predictor", 1).ok_or(SkipReason::OtherFilter)? {
        1 => Ok(false),
        10..=15 => {
            let ok = int(b"Colors", 1) == Some(components as i64)
                && int(b"BitsPerComponent", 8) == Some(i64::from(bits))
                && int(b"Columns", 1) == Some(i64::from(width));
            if ok {
                Ok(true)
            } else {
                Err(SkipReason::Damaged)
            }
        }
        _ => Err(SkipReason::OtherFilter),
    }
}

/// Returns the palette and its output geometry for supported Indexed colour spaces.
pub(crate) fn indexed_palette<'a>(
    doc: &'a Document,
    d: &'a Dictionary,
) -> Result<Option<(u8, usize, &'a Object)>, SkipReason> {
    let Some(Object::Array(array)) = get(doc, d, b"ColorSpace") else {
        return Ok(None);
    };
    let Some(Object::Name(name)) = array.first().and_then(|o| deref(doc, o)) else {
        return Ok(None);
    };
    if !matches!(name.as_slice(), b"Indexed" | b"I") {
        return Ok(None);
    }
    let [_, base, high, lookup] = array.as_slice() else {
        return Err(SkipReason::Indexed);
    };
    let components = match deref(doc, base) {
        Some(Object::Name(name)) if name == b"DeviceGray" => 1,
        Some(Object::Name(name)) if name == b"DeviceRGB" => 3,
        _ => return Err(SkipReason::Indexed),
    };
    let Some(Object::Integer(high @ 0..=255)) = deref(doc, high) else {
        return Err(SkipReason::Indexed);
    };
    let entries = *high as usize + 1;
    let lookup = deref(doc, lookup).ok_or(SkipReason::Indexed)?;
    match lookup {
        Object::String(bytes, _) if bytes.len() >= entries * usize::from(components) => {}
        Object::Stream(_) => {}
        _ => return Err(SkipReason::Indexed),
    }
    Ok(Some((components, entries, lookup)))
}

/// Eligibility of an image XObject stream, in the order of the plan (R7, R8).
///
/// Order note: `/ImageMask` and `/Mask` are checked first, but a non-default
/// `/Decode` is judged only after the filter and colour space (it needs the component
/// count). An inverted `/Decode` on a JPX or CMYK image therefore reports `Jpeg2000`
/// or `Cmyk` rather than `Masked`; the image is skipped either way.
pub(crate) fn classify(
    doc: &Document,
    stream: &Stream,
    limits: &Limits,
) -> Result<Eligible, SkipReason> {
    let d = &stream.dict;

    // Masks and /Decode first: exact-match semantics JPEG would break.
    match get(doc, d, b"ImageMask") {
        None | Some(Object::Null) | Some(Object::Boolean(false)) => {}
        Some(_) => return Err(SkipReason::Masked),
    }
    match get(doc, d, b"Mask") {
        None | Some(Object::Null) => {}
        Some(_) => return Err(SkipReason::Masked),
    }
    // A non-default /Decode is only known once the component count is, so resolve
    // the colour space leniently here and judge /Decode below.
    let decode = match d.get(b"Decode") {
        Err(_) => None,
        Ok(o) => match deref(doc, o) {
            Some(Object::Null) => None,
            Some(other) => Some(other),
            None => return Err(SkipReason::Masked),
        },
    };

    let chain = filter_chain(doc, d).ok_or(SkipReason::OtherFilter)?;
    for (name, reason) in [
        (&b"JPXDecode"[..], SkipReason::Jpeg2000),
        (b"JBIG2Decode", SkipReason::Jbig2),
        (b"CCITTFaxDecode", SkipReason::Ccitt),
    ] {
        if chain.iter().any(|f| f == name) {
            return Err(reason);
        }
    }
    let codec = match chain.as_slice() {
        [f] if f == b"DCTDecode" => Codec::Dct,
        [f] if f == b"FlateDecode" => Codec::Flate,
        _ => return Err(SkipReason::OtherFilter),
    };

    let palette = indexed_palette(doc, d)?;
    if palette.is_some()
        && (d.get(b"F").is_ok()
            || d.get(b"DP").is_ok()
            || [b"Mask".as_slice(), b"ImageMask"]
                .iter()
                .any(|key| d.get(key).is_ok() && get(doc, d, key).is_none()))
    {
        return Err(SkipReason::Indexed);
    }
    let components = match palette {
        Some((components, _, _)) if codec == Codec::Flate => usize::from(components),
        Some(_) => return Err(SkipReason::Indexed),
        None => color_space(doc, d)?,
    };

    let bits = match get(doc, d, b"BitsPerComponent") {
        Some(Object::Integer(8)) => 8,
        Some(Object::Integer(bits @ (1 | 2 | 4))) if palette.is_some() => *bits as u8,
        Some(Object::Integer(_)) => return Err(SkipReason::BitDepth),
        _ => return Err(SkipReason::Damaged),
    };
    if let Some(decode) = decode {
        let default = if palette.is_some() {
            matches!(decode, Object::Array(items) if items.len() == 2
                && deref(doc, &items[0]).and_then(number) == Some(0.0)
                && deref(doc, &items[1]).and_then(number) == Some(f64::from((1u16 << bits) - 1)))
        } else {
            is_default_decode(doc, decode, components)
        };
        if !default {
            return Err(SkipReason::Masked);
        }
    }

    let (Some(width), Some(height)) = (dimension(doc, d, b"Width"), dimension(doc, d, b"Height"))
    else {
        return Err(SkipReason::Damaged);
    };
    if u64::from(width) * u64::from(height) > limits.max_image_pixels {
        return Err(SkipReason::TooLarge);
    }

    let png_predictor = match codec {
        Codec::Flate => flate_parms(
            doc,
            stream,
            if palette.is_some() { 1 } else { components },
            width,
            bits,
        )?,
        Codec::Dct => {
            // /ColorTransform changes how the decoder reads the samples; do not guess.
            match decode_parms(doc, d) {
                Ok(None) => {}
                Ok(Some(p)) if p.get(b"ColorTransform").is_err() => {}
                _ => return Err(SkipReason::OtherFilter),
            }
            false
        }
    };

    Ok(Eligible {
        codec,
        components: components as u8,
        indexed_bits: palette.map(|_| bits),
        width,
        height,
        png_predictor,
    })
}
