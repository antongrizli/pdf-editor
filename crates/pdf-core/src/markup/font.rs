//! The font of a free-text appearance: a subset of the bundled Noto Sans embedded as an Identity-H
//! CID font, built like the signature widget's font in the `sign` crate.

use std::collections::{BTreeMap, BTreeSet};

use fonts::Sfnt;
use lopdf::{dictionary, Document, Object, ObjectId, Stream, StringFormat};

use super::write::refused;
use crate::error::CoreResult;

pub(crate) struct AnnotationFont {
    pub id: ObjectId,
    /// Glyph id and advance (1000 units per em) for each character.
    glyphs: BTreeMap<char, (u16, i64)>,
}

/// Characters drawn as a plain space, and characters dropped, so every other one has a glyph.
pub(crate) fn clean(text: &str) -> String {
    text.replace("\r\n", "\n")
        .chars()
        .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
        .map(|ch| if ch == '\t' { ' ' } else { ch })
        .collect()
}

impl AnnotationFont {
    /// Embeds a subset covering `text` (and a space). Refuses, naming the characters, when the font
    /// has no glyph for some of them.
    pub(crate) fn embed(doc: &mut Document, text: &str) -> CoreResult<Self> {
        let font = fonts::bundled(fonts::FontClass::Sans, false, false);
        Self::embed_face(doc, text, &font)
    }

    /// Like [`Self::embed`] with a chosen face (a form field's own font family, or its bundled twin).
    pub(crate) fn embed_face(
        doc: &mut Document,
        text: &str,
        font: &fonts::FontFace,
    ) -> CoreResult<Self> {
        let mut chars: BTreeSet<char> = text.chars().filter(|ch| *ch != '\n').collect();
        chars.insert(' ');
        let missing = font.missing(&chars);
        if !missing.is_empty() {
            let shown: String = missing.iter().take(5).collect();
            return Err(refused(&format!(
                "The text uses characters the font cannot draw: {shown}"
            )));
        }
        let bytes = font
            .subset(&chars)
            .map_err(|_| refused("The font could not be embedded for this text"))?;
        let face = Sfnt::parse(&bytes, 0).map_err(|_| refused("The font subset is unreadable"))?;
        let units = f32::from(face.units_per_em()).max(1.0);
        let per_mille = |value: i16| (f32::from(value) * 1000.0 / units).round() as i64;
        let mut glyphs = BTreeMap::new();
        for &ch in &chars {
            let id = face
                .glyph_index(ch)
                .ok_or_else(|| refused("The font subset lost a glyph"))?;
            let advance = face
                .glyph_hor_advance(id)
                .ok_or_else(|| refused("The font subset lost a glyph width"))?;
            glyphs.insert(
                ch,
                (id, (f32::from(advance) * 1000.0 / units).round() as i64),
            );
        }
        let widths: Vec<Object> = glyphs
            .values()
            .copied()
            .collect::<BTreeMap<_, _>>()
            .into_iter()
            .flat_map(|(id, width)| [i64::from(id).into(), vec![width.into()].into()])
            .collect();
        let base_font = format!("PDEDIT+{}", font.postscript_name.replace(' ', ""));
        let [x0, y0, x1, y1] = face.global_bounding_box();
        let descriptor = dictionary! {
            "Type" => "FontDescriptor", "FontName" => base_font.clone(), "Flags" => 32,
            "FontBBox" => [x0, y0, x1, y1].map(|v| per_mille(v).into()).to_vec(),
            "ItalicAngle" => 0, "Ascent" => per_mille(face.ascender()), "Descent" => per_mille(face.descender()),
            "CapHeight" => per_mille(face.capital_height().unwrap_or(face.ascender())), "StemV" => 80,
        };
        let mut stream = Stream::new(dictionary! { "Length1" => bytes.len() as i64 }, bytes);
        stream
            .compress()
            .map_err(|_| refused("The font could not be compressed"))?;
        let mut descriptor = descriptor;
        descriptor.set("FontFile2", doc.add_object(stream));
        let descriptor = doc.add_object(descriptor);
        let descendant = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => base_font.clone(),
            "CIDSystemInfo" => dictionary! { "Registry" => Object::string_literal("Adobe"), "Ordering" => Object::string_literal("Identity"), "Supplement" => 0 },
            "FontDescriptor" => descriptor, "CIDToGIDMap" => "Identity", "W" => widths,
        });
        let id = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type0", "BaseFont" => base_font,
            "Encoding" => "Identity-H", "DescendantFonts" => vec![Object::Reference(descendant)],
        });
        Ok(Self { id, glyphs })
    }

    /// Advance of `ch` as a fraction of the font size.
    pub(crate) fn advance(&self, ch: char) -> f32 {
        self.glyphs
            .get(&ch)
            .map_or(0.0, |(_, width)| *width as f32 / 1000.0)
    }

    /// `text` as a hex string of two-byte glyph ids.
    pub(crate) fn encode(&self, text: &str) -> Object {
        let mut bytes = Vec::with_capacity(text.len() * 2);
        for ch in text.chars() {
            if let Some((id, _)) = self.glyphs.get(&ch) {
                bytes.extend_from_slice(&id.to_be_bytes());
            }
        }
        Object::String(bytes, StringFormat::Hexadecimal)
    }
}
