use std::{collections::BTreeSet, sync::Arc};

use crate::sfnt::{Sfnt, NAME_FAMILY, NAME_POSTSCRIPT, NAME_TYPOGRAPHIC_FAMILY};
use allsorts::binary::read::ReadScope;
use allsorts::font_data::FontData;
use allsorts::subset::{subset, CmapTarget, SubsetProfile};

#[derive(Clone, Debug)]
pub struct FontFace {
    pub family: String,
    pub postscript_name: String,
    pub bold: bool,
    pub italic: bool,
    data: Arc<[u8]>,
    index: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Metrics {
    pub units_per_em: u16,
    pub ascender: i16,
    pub descender: i16,
    pub underline_position: i16,
    pub underline_thickness: i16,
}

#[derive(thiserror::Error, Debug)]
pub enum FontError {
    #[error("font parse: {0}")]
    Parse(String),
    #[error("subset: {0}")]
    Subset(String),
    #[error("font does not allow subset embedding")]
    NotEmbeddable,
}

impl FontFace {
    pub fn from_bytes(data: Arc<[u8]>, index: u32) -> Result<Self, FontError> {
        let face = Sfnt::parse(&data, index)?;
        Ok(Self {
            family: face
                .name(NAME_TYPOGRAPHIC_FAMILY)
                .or_else(|| face.name(NAME_FAMILY))
                .ok_or_else(|| FontError::Parse("missing family name".into()))?,
            postscript_name: face
                .name(NAME_POSTSCRIPT)
                .ok_or_else(|| FontError::Parse("missing PostScript name".into()))?,
            bold: face.is_bold() || face.weight_class() >= 600,
            italic: face.is_italic() || face.is_oblique(),
            data,
            index,
        })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.data
    }

    pub fn index(&self) -> u32 {
        self.index
    }

    fn face(&self) -> Sfnt<'_> {
        Sfnt::parse(&self.data, self.index).expect("FontFace keeps validated bytes")
    }

    pub fn missing(&self, chars: &BTreeSet<char>) -> Vec<char> {
        let face = self.face();
        chars
            .iter()
            .copied()
            .filter(|&ch| face.glyph_index(ch).is_none())
            .collect()
    }

    pub fn covers(&self, chars: &BTreeSet<char>) -> bool {
        let face = self.face();
        chars.iter().all(|&ch| face.glyph_index(ch).is_some())
    }

    pub fn advance_em(&self, ch: char) -> Option<f32> {
        let face = self.face();
        let advance = face.glyph_hor_advance(face.glyph_index(ch)?)?;
        Some(f32::from(advance) / f32::from(face.units_per_em()))
    }

    pub fn metrics(&self) -> Metrics {
        let face = self.face();
        let underline = face.underline();
        Metrics {
            units_per_em: face.units_per_em(),
            ascender: face.ascender(),
            descender: face.descender(),
            underline_position: underline.map_or(0, |(position, _)| position),
            underline_thickness: underline.map_or(0, |(_, thickness)| thickness),
        }
    }

    pub fn embeddable(&self) -> bool {
        self.face()
            .embedding_rights()
            .is_some_and(|rights| rights.allow_subset_embedding())
    }

    pub fn has_truetype_outlines(&self) -> bool {
        self.face().has_truetype_outlines()
    }

    pub fn subset(&self, chars: &BTreeSet<char>) -> Result<Vec<u8>, FontError> {
        if !self.embeddable() {
            return Err(FontError::NotEmbeddable);
        }
        let face = self.face();
        if !face.has_truetype_outlines() || face.is_variable() {
            return Err(FontError::Subset(
                "only static TrueType outlines are supported".into(),
            ));
        }
        let mut glyphs = BTreeSet::from([0]);
        for &ch in chars {
            let glyph = face.glyph_index(ch).ok_or_else(|| {
                FontError::Subset(format!("missing glyph U+{:04X}", u32::from(ch)))
            })?;
            glyphs.insert(glyph);
        }
        let error = |err: &dyn std::fmt::Display| FontError::Subset(err.to_string());
        let font = ReadScope::new(&self.data)
            .read::<FontData>()
            .map_err(|err| error(&err))?;
        let provider = font
            .table_provider(self.index as usize)
            .map_err(|err| error(&err))?;
        // Keep the hinting programs used by the copied glyph instructions.
        let profile =
            SubsetProfile::parse_custom("cvt,fpgm,prep".into()).map_err(|err| error(&err))?;
        let bytes = subset(
            &provider,
            &glyphs.into_iter().collect::<Vec<_>>(),
            &profile,
            CmapTarget::Unicode,
        )
        .map_err(|err| error(&err))?;
        let reduced = Sfnt::parse(&bytes, 0)?;
        for &ch in chars {
            let original = face.glyph_index(ch).expect("glyph coverage checked above");
            let preserved = reduced.glyph_index(ch).is_some_and(|glyph| {
                reduced.glyph_hor_advance(glyph) == face.glyph_hor_advance(original)
                    && reduced.glyph_bounding_box(glyph) == face.glyph_bounding_box(original)
            });
            if !preserved {
                return Err(FontError::Subset(format!(
                    "subset changed glyph U+{:04X}",
                    u32::from(ch)
                )));
            }
        }
        Ok(bytes)
    }
}

pub fn sfnt_covers(data: &[u8], chars: &BTreeSet<char>) -> bool {
    Sfnt::parse(data, 0).is_ok_and(|face| chars.iter().all(|&ch| face.glyph_index(ch).is_some()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bundled, FontClass};

    #[test]
    fn editable_subsets_respect_font_embedding_and_subsetting_flags() {
        let font = bundled(FontClass::Sans, false, false);
        let source = font.bytes();
        let start = source
            .windows(4)
            .position(|tag| tag == b"OS/2")
            .map(|record| {
                // The table directory entry: tag, checksum, offset, length.
                let at = record + 8;
                u32::from_be_bytes(source[at..at + 4].try_into().unwrap()) as usize
            })
            .unwrap();
        for (flags, expected) in [
            (0u16, true),
            (2, false),
            (4, false),
            (8, true),
            (10, false),
            (0x0100, false),
            (0x0200, false),
        ] {
            let mut patched = source.to_vec();
            patched[start + 8..start + 10].copy_from_slice(&flags.to_be_bytes());
            let face = FontFace::from_bytes(patched.into(), 0).unwrap();
            assert_eq!(face.embeddable(), expected, "fsType={flags:#06x}");
            if !expected {
                assert!(matches!(
                    face.subset(&BTreeSet::from(['A'])),
                    Err(FontError::NotEmbeddable)
                ));
            }
        }
    }
}
