//! The only place that parses font files (TrueType/OpenType, single or collection), on
//! `skrifa`/`read-fonts`. Fonts come from untrusted PDFs and from the system, so every accessor
//! returns `Option`/`Result` and nothing here panics on malformed data.

use skrifa::raw::{FileRef, TableProvider};
use skrifa::{FontRef, GlyphId, MetadataProvider, Tag};

use crate::FontError;

/// Largest glyph id we hand out: callers (CID maps, subsetting) use 16-bit glyph ids.
const MAX_GLYPH: u32 = u16::MAX as u32;

pub struct Sfnt<'a> {
    font: FontRef<'a>,
}

/// Rights bits of the OS/2 `fsType` field, as far as embedding decisions need them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EmbeddingRights {
    pub fs_type: u16,
}

impl EmbeddingRights {
    /// Installable (0) or Editable (8) embedding, and the subsetting and outline bits clear.
    pub fn allow_subset_embedding(self) -> bool {
        let usage = self.fs_type & 0x000f;
        matches!(usage, 0 | 8) && self.fs_type & 0x0100 == 0 && self.fs_type & 0x0200 == 0
    }
}

impl<'a> Sfnt<'a> {
    /// Parses face `index` of `data` (0 for a single font).
    pub fn parse(data: &'a [u8], index: u32) -> Result<Self, FontError> {
        let font =
            FontRef::from_index(data, index).map_err(|err| FontError::Parse(err.to_string()))?;
        // Every table the accessors rely on must be readable up front.
        font.head()
            .map_err(|err| FontError::Parse(err.to_string()))?;
        font.hhea()
            .map_err(|err| FontError::Parse(err.to_string()))?;
        font.maxp()
            .map_err(|err| FontError::Parse(err.to_string()))?;
        Ok(Self { font })
    }

    /// Number of faces in a collection (1 for a single font, 0 when unreadable).
    pub fn faces_in(data: &[u8]) -> u32 {
        match FileRef::new(data) {
            Ok(FileRef::Font(_)) => 1,
            Ok(FileRef::Collection(collection)) => collection.len(),
            Err(_) => 0,
        }
    }

    pub fn units_per_em(&self) -> u16 {
        self.font.head().map_or(0, |head| head.units_per_em())
    }

    pub fn ascender(&self) -> i16 {
        self.font.hhea().map_or(0, |hhea| hhea.ascender().to_i16())
    }

    pub fn descender(&self) -> i16 {
        self.font.hhea().map_or(0, |hhea| hhea.descender().to_i16())
    }

    pub fn capital_height(&self) -> Option<i16> {
        self.font.os2().ok()?.s_cap_height()
    }

    /// The font bounding box `[x_min, y_min, x_max, y_max]` from `head`.
    pub fn global_bounding_box(&self) -> [i16; 4] {
        self.font.head().map_or([0; 4], |head| {
            [head.x_min(), head.y_min(), head.x_max(), head.y_max()]
        })
    }

    pub fn italic_angle(&self) -> f32 {
        self.font
            .post()
            .map_or(0.0, |post| post.italic_angle().to_f32())
    }

    /// `(position, thickness)` of the underline from `post`.
    pub fn underline(&self) -> Option<(i16, i16)> {
        let post = self.font.post().ok()?;
        Some((
            post.underline_position().to_i16(),
            post.underline_thickness().to_i16(),
        ))
    }

    pub fn glyph_index(&self, ch: char) -> Option<u16> {
        let glyph = self.font.charmap().map(ch)?;
        let id = glyph.to_u32();
        (id != 0 && id <= MAX_GLYPH).then_some(id as u16)
    }

    /// Horizontal advance in font units.
    pub fn glyph_hor_advance(&self, glyph: u16) -> Option<u16> {
        self.font
            .hmtx()
            .ok()?
            .advance(GlyphId::new(u32::from(glyph)))
    }

    /// The glyph's bounding box from its `glyf` header, `[x_min, y_min, x_max, y_max]`.
    pub fn glyph_bounding_box(&self, glyph: u16) -> Option<[i16; 4]> {
        let loca = self.font.loca(None).ok()?;
        let glyf = self.font.glyf().ok()?;
        match loca.get_glyf(GlyphId::new(u32::from(glyph)), &glyf).ok()? {
            Some(skrifa::raw::tables::glyf::Glyph::Simple(simple)) => Some([
                simple.x_min(),
                simple.y_min(),
                simple.x_max(),
                simple.y_max(),
            ]),
            Some(skrifa::raw::tables::glyf::Glyph::Composite(composite)) => Some([
                composite.x_min(),
                composite.y_min(),
                composite.x_max(),
                composite.y_max(),
            ]),
            None => Some([0; 4]),
        }
    }

    /// The OS/2 bold bit (false without an OS/2 table).
    pub fn is_bold(&self) -> bool {
        self.font
            .os2()
            .is_ok_and(|os2| os2.fs_selection().bits() & (1 << 5) != 0)
    }

    pub fn weight_class(&self) -> u16 {
        self.font.os2().map_or(400, |os2| os2.us_weight_class())
    }

    /// The OS/2 italic bit, or a non-zero italic angle (a face can claim a normal style and still
    /// be slanted).
    pub fn is_italic(&self) -> bool {
        self.font
            .os2()
            .is_ok_and(|os2| os2.fs_selection().bits() & 1 != 0)
            || self.italic_angle() != 0.0
    }

    /// The OS/2 oblique bit (only defined from OS/2 version 4).
    pub fn is_oblique(&self) -> bool {
        self.font
            .os2()
            .is_ok_and(|os2| os2.version() >= 4 && os2.fs_selection().bits() & (1 << 9) != 0)
    }

    /// The OS/2 `fsType` field, when the table is present and long enough.
    pub fn fs_type(&self) -> Option<u16> {
        Some(self.font.os2().ok()?.fs_type())
    }

    pub fn embedding_rights(&self) -> Option<EmbeddingRights> {
        self.fs_type().map(|fs_type| EmbeddingRights { fs_type })
    }

    /// True for static TrueType outlines (`glyf` + `loca`).
    pub fn has_truetype_outlines(&self) -> bool {
        self.font.table_data(Tag::new(b"glyf")).is_some()
            && self.font.table_data(Tag::new(b"loca")).is_some()
    }

    pub fn is_variable(&self) -> bool {
        self.font.table_data(Tag::new(b"fvar")).is_some()
    }

    /// First non-empty Unicode-decodable string with `name_id`, or a Macintosh-platform ASCII one.
    pub fn name(&self, name_id: u16) -> Option<String> {
        let id = skrifa::string::StringId::new(name_id);
        let decoded = self
            .font
            .localized_strings(id)
            .map(|entry| entry.chars().collect::<String>())
            .find(|text| !text.is_empty());
        if decoded.is_some() {
            return decoded;
        }
        // Older collections may carry only Macintosh names; ASCII is identical in Mac Roman.
        let name = self.font.name().ok()?;
        name.name_record().iter().find_map(|record| {
            if record.name_id().to_u16() != name_id || record.platform_id() != 1 {
                return None;
            }
            let text: String = record.string(name.string_data()).ok()?.chars().collect();
            (text.is_ascii() && !text.is_empty()).then_some(text)
        })
    }
}

pub const NAME_FAMILY: u16 = 1;
pub const NAME_POSTSCRIPT: u16 = 6;
pub const NAME_TYPOGRAPHIC_FAMILY: u16 = 16;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{bundled, FontClass};

    /// Calls every accessor; none may panic whatever the bytes are.
    fn touch(data: &[u8]) {
        let _ = Sfnt::faces_in(data);
        let Ok(face) = Sfnt::parse(data, 0) else {
            return;
        };
        let _ = (
            face.units_per_em(),
            face.ascender(),
            face.descender(),
            face.capital_height(),
            face.global_bounding_box(),
            face.italic_angle(),
            face.underline(),
            face.fs_type(),
            face.is_bold(),
            face.is_italic(),
            face.is_oblique(),
            face.weight_class(),
            face.has_truetype_outlines(),
            face.is_variable(),
            face.name(NAME_FAMILY),
            face.name(NAME_POSTSCRIPT),
        );
        for ch in ['A', 'z', 'Ж', '中', ' ', '\u{10FFFF}'] {
            if let Some(glyph) = face.glyph_index(ch) {
                let _ = (
                    face.glyph_hor_advance(glyph),
                    face.glyph_bounding_box(glyph),
                );
            }
        }
        let _ = face.glyph_bounding_box(u16::MAX);
        let _ = face.glyph_hor_advance(u16::MAX);
    }

    #[test]
    fn truncated_fonts_never_panic() {
        let font = bundled(FontClass::Sans, false, false);
        let bytes = font.bytes();
        let step = (bytes.len() / 400).max(1);
        for end in (0..bytes.len()).step_by(step).chain([bytes.len() - 1]) {
            touch(&bytes[..end]);
        }
    }

    #[test]
    fn corrupted_fonts_never_panic() {
        let font = bundled(FontClass::Serif, false, true);
        let bytes = font.bytes();
        // Deterministic xorshift so a failure reproduces.
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for round in 0..300 {
            let mut data = bytes.to_vec();
            // Early rounds hit the table directory and headers, later ones the whole file.
            let span = if round < 150 {
                4096.min(data.len())
            } else {
                data.len()
            };
            for _ in 0..1 + round % 8 {
                let at = (next() as usize) % span;
                data[at] = next() as u8;
            }
            touch(&data);
        }
    }

    #[test]
    fn garbage_and_empty_input_are_refused() {
        for data in [
            &b""[..],
            b"\0\0\0\0",
            b"OTTO",
            b"ttcf\0\x01\0\0\xff\xff\xff\xff",
            &[0xff; 64],
        ] {
            assert!(Sfnt::parse(data, 0).is_err());
            touch(data);
        }
        assert_eq!(Sfnt::faces_in(b""), 0);
        assert_eq!(
            Sfnt::faces_in(bundled(FontClass::Mono, false, false).bytes()),
            1
        );
        assert!(Sfnt::parse(bundled(FontClass::Mono, false, false).bytes(), 5).is_err());
    }
}
