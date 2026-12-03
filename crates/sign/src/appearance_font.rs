//! An embedded TrueType subset for the signer and date on the optional widget.
use std::collections::{BTreeMap, BTreeSet};

use fonts::Sfnt;
use lopdf::{dictionary, Document, Object, ObjectId, Stream, StringFormat};

use crate::SignError;

pub(crate) struct AppearanceFont {
    pub id: ObjectId,
    glyphs: BTreeMap<char, (u16, i64)>,
}

impl AppearanceFont {
    pub(crate) fn embed(doc: &mut Document, lines: &[&str]) -> Result<Self, SignError> {
        let chars: BTreeSet<char> = lines.iter().flat_map(|line| line.chars()).collect();
        let font = fonts::bundled(fonts::FontClass::Sans, false, false);
        let bytes = font.subset(&chars).map_err(|_| SignError::AppearanceFont)?;
        let face = Sfnt::parse(&bytes, 0).map_err(|_| SignError::AppearanceFont)?;
        let units = f32::from(face.units_per_em());
        let scale = |unit: i16| (f32::from(unit) * 1000.0 / units).round() as i64;
        let glyphs = chars
            .into_iter()
            .map(|ch| {
                let id = face.glyph_index(ch).ok_or(SignError::AppearanceFont)?;
                let advance = face
                    .glyph_hor_advance(id)
                    .ok_or(SignError::AppearanceFont)?;
                Ok((
                    ch,
                    (id, (f32::from(advance) * 1000.0 / units).round() as i64),
                ))
            })
            .collect::<Result<BTreeMap<_, _>, SignError>>()?;
        let widths: Vec<Object> = glyphs
            .values()
            .copied()
            .collect::<BTreeMap<_, _>>()
            .into_iter()
            .flat_map(|(id, width)| [i64::from(id).into(), vec![width.into()].into()])
            .collect();
        let [x_min, y_min, x_max, y_max] = face.global_bounding_box();
        let mut descriptor = dictionary! {
            "Type" => "FontDescriptor", "FontName" => "PDSIGN+NotoSans-Regular", "Flags" => 32,
            "FontBBox" => [x_min, y_min, x_max, y_max].map(|value| scale(value).into()).to_vec(),
            "ItalicAngle" => 0, "Ascent" => scale(face.ascender()), "Descent" => scale(face.descender()),
            "CapHeight" => scale(face.capital_height().unwrap_or(face.ascender())), "StemV" => 80,
        };
        let mut stream = Stream::new(dictionary! { "Length1" => bytes.len() as i64 }, bytes);
        stream.compress().map_err(|_| SignError::Signing)?;
        descriptor.set("FontFile2", doc.add_object(stream));
        let descriptor = doc.add_object(descriptor);
        let descendant = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => "PDSIGN+NotoSans-Regular",
            "CIDSystemInfo" => dictionary! { "Registry" => Object::string_literal("Adobe"), "Ordering" => Object::string_literal("Identity"), "Supplement" => 0 },
            "FontDescriptor" => descriptor, "CIDToGIDMap" => "Identity", "W" => widths,
        });
        let id = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "PDSIGN+NotoSans-Regular",
            "Encoding" => "Identity-H", "DescendantFonts" => vec![Object::Reference(descendant)],
        });
        Ok(Self { id, glyphs })
    }

    pub(crate) fn encode(&self, text: &str) -> (Object, f32) {
        let mut width = 0;
        let mut encoded = Vec::new();
        for ch in text.chars() {
            let (id, advance) = self.glyphs[&ch];
            encoded.extend_from_slice(&id.to_be_bytes());
            width += advance;
        }
        (
            Object::String(encoded, StringFormat::Hexadecimal),
            width as f32 / 1000.0,
        )
    }
}
