//! Chooses the font new text is written in (spec §7.5.4): the page's own font when it can
//! encode and draw every character, else the same family from the system, else a bundled metric-compatible twin (Carlito for
//! Calibri, Liberation for Arial, ...), else bundled Noto.
//! The resolved widths drive layout, so measured and written text agree.

use std::collections::{BTreeSet, HashMap};

use fonts::{FontClass, FontFace, FontQuery, SystemFontSource};
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

use super::layout::Measure;
use super::model::FontNotice;
use super::source_index::{PageSource, SourceFont, SourceFontKind};

/// The gap a font without an encodable space leaves between words; the writer emits it as a
/// `TJ` offset.
const DEFAULT_SPACE_EM: f32 = 0.25;
/// Underline position below the baseline and thickness when a font does not say.
const DEFAULT_UNDERLINE_EM: (f32, f32) = (0.1, 0.05);

pub(crate) struct FontRequest {
    pub family: String,
    pub bold: bool,
    pub italic: bool,
    pub class: FontClass,
    /// Every character the font must place: NFC, whitespace removed. Callers add '•' for
    /// bullets, and the digits and '.' for ordered lists.
    pub chars: BTreeSet<char>,
}

impl FontRequest {
    pub fn new(family: &str, bold: bool, italic: bool, class: FontClass, text: &str) -> Self {
        Self {
            family: family.into(),
            bold,
            italic,
            class,
            chars: text.nfc().filter(|ch| !ch.is_whitespace()).collect(),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) enum Tier {
    /// Index into `PageSource::fonts`.
    Original(usize),
    System(FontFace),
    Bundled(FontFace),
}

#[derive(Clone, Debug)]
pub(crate) struct ResolvedFont {
    pub tier: Tier,
    /// The family the text is set in.
    pub family: String,
    /// The advance of every requested character.
    pub widths_em: HashMap<char, f32>,
    /// The gap a space leaves, in em.
    pub space_em: f32,
    /// Whether spaces are written with the font's own space character. When false, the font
    /// has no usable space (no code, a zero width, or no glyph in a subset), so the writer
    /// leaves each gap as a `TJ` offset of `-space_em × 1000` instead. Layout measures with the
    /// same `space_em` either way.
    pub space_code: bool,
    pub ascent_em: f32,
    /// A positive distance below the baseline.
    pub descent_em: f32,
    /// Position below the baseline, and thickness.
    pub underline_em: (f32, f32),
    pub notice: Option<FontNotice>,
}

/// The fonts of one layout; `Measure`'s font index points into it.
pub(crate) struct FontSet(pub Vec<ResolvedFont>);

impl Measure for FontSet {
    fn advance(&self, font: usize, text: &str, size: f32) -> f32 {
        let Some(font) = self.0.get(font) else {
            return 0.0;
        };
        let ems: f32 = text
            .chars()
            .map(|ch| match ch {
                ch if ch.is_whitespace() => font.space_em,
                // A request lists every character its caller places.
                ch => font.widths_em.get(&ch).copied().unwrap_or(0.0),
            })
            .sum();
        ems * size
    }

    fn ascent(&self, font: usize, size: f32) -> f32 {
        self.0.get(font).map_or(0.0, |font| font.ascent_em * size)
    }

    fn descent(&self, font: usize, size: f32) -> f32 {
        self.0.get(font).map_or(0.0, |font| font.descent_em * size)
    }

    fn underline_em(&self, font: usize) -> (f32, f32) {
        self.0
            .get(font)
            .map_or(DEFAULT_UNDERLINE_EM, |font| font.underline_em)
    }
}

pub(crate) fn notice(requested: &str, substitute: &str) -> FontNotice {
    FontNotice {
        requested: requested.into(),
        substitute: substitute.into(),
        message: format!("Font {requested} unavailable — substituted with {substitute}"),
    }
}

/// `styles` pairs each source font with the (family, bold, italic) of the runs that use it on
/// this page. `exclude_original` skips tier 1, for a retry after the page font read back wrong.
pub(crate) fn resolve(
    req: &FontRequest,
    page: &PageSource,
    styles: &[(usize, String, bool, bool)],
    system: &dyn SystemFontSource,
    exclude_original: bool,
) -> ResolvedFont {
    let original = styles
        .iter()
        .filter(|_| !exclude_original)
        .filter(|(_, family, bold, italic)| {
            same_family(family, &req.family) && *bold == req.bold && *italic == req.italic
        })
        .find_map(|&(index, ..)| reuse(req, index, page.fonts.get(index)?));
    if let Some(original) = original {
        return original;
    }

    let query = FontQuery {
        postscript_name: None,
        family: req.family.clone(),
        bold: req.bold,
        italic: req.italic,
    };
    let mut needed = req.chars.clone();
    needed.insert(' ');
    let installed = system
        .find(&query)
        .filter(|face| face.embeddable() && face.has_truetype_outlines() && face.covers(&needed));
    match installed {
        Some(face) => {
            let family = face.family.clone();
            from_face(req, face, family, Tier::System)
        }
        None => {
            // A metric-compatible twin lays the text out exactly as the original font would, so
            // it is used without a notice. It must be able to draw every character; otherwise
            // the class fallback below is used and says so.
            let twin = fonts::bundled_twin(&req.family, req.bold, req.italic).filter(|face| {
                face.embeddable() && face.has_truetype_outlines() && face.covers(&needed)
            });
            if let Some(face) = twin {
                let family = face.family.clone();
                let mut font = from_face(req, face, family, Tier::Bundled);
                font.notice = None;
                return font;
            }
            let face = fonts::bundled(req.class, req.bold, req.italic);
            let family = fonts::bundled_family(req.class).into();
            from_face(req, face, family, Tier::Bundled)
        }
    }
}

/// Case-insensitive, ignoring spaces: "TimesNewRoman" is "Times New Roman".
fn same_family(a: &str, b: &str) -> bool {
    let key = |name: &str| -> String {
        name.chars()
            .filter(|ch| !ch.is_whitespace())
            .flat_map(char::to_lowercase)
            .collect()
    };
    key(a) == key(b)
}

/// The width of the code the writer would use for `ch`, if the font can encode it.
fn encoded_width(kind: &SourceFontKind, ch: char) -> Option<f32> {
    match kind {
        SourceFontKind::Simple { codes, widths_em } => widths_em.get(codes.get(&ch)?).copied(),
        SourceFontKind::Identity {
            codes,
            widths_em,
            default_width_em,
        } => Some(*widths_em.get(codes.get(&ch)?).unwrap_or(default_width_em)),
        SourceFontKind::Type3 | SourceFontKind::Unsupported(_) => None,
    }
}

/// An `ABCDEF+` prefix marks an embedded subset, which may lack glyphs it can encode.
fn is_subset(base_font: &str) -> bool {
    base_font.split_once('+').is_some_and(|(prefix, _)| {
        prefix.len() == 6 && prefix.bytes().all(|byte| byte.is_ascii_uppercase())
    })
}

fn reuse(req: &FontRequest, index: usize, font: &SourceFont) -> Option<ResolvedFont> {
    if !matches!(
        font.kind,
        SourceFontKind::Simple { .. } | SourceFontKind::Identity { .. }
    ) {
        return None;
    }
    let widths_em = req
        .chars
        .iter()
        .map(|&ch| {
            // A zero width usually means a /Widths gap or MissingWidth 0, not a real glyph.
            let width = encoded_width(&font.kind, ch)
                .filter(|&width| width > 0.0 || is_combining_mark(ch))?;
            Some((ch, width))
        })
        .collect::<Option<HashMap<_, _>>>()?;
    let subset = is_subset(&font.base_font);
    // A subset only keeps the glyphs its shows drew, plus any its program still maps.
    let drawable = |chars: &BTreeSet<char>| {
        let unseen: BTreeSet<char> = chars.difference(&font.seen).copied().collect();
        !subset
            || unseen.is_empty()
            || font
                .program
                .as_deref()
                .is_some_and(|program| fonts::sfnt_covers(program, &unseen))
    };
    if !drawable(&req.chars) {
        return None;
    }
    let space = encoded_width(&font.kind, ' ')
        .filter(|&width| width > 0.0 && drawable(&BTreeSet::from([' '])));
    let program = font
        .program
        .as_ref()
        .and_then(|program| FontFace::from_bytes(program.as_slice().into(), 0).ok());
    Some(ResolvedFont {
        tier: Tier::Original(index),
        family: req.family.clone(),
        widths_em,
        space_em: space.unwrap_or(DEFAULT_SPACE_EM),
        space_code: space.is_some(),
        ascent_em: font.ascent_em,
        descent_em: font.descent_em,
        underline_em: program.map_or(DEFAULT_UNDERLINE_EM, |face| underline_em(&face)),
        notice: None,
    })
}

fn from_face(
    req: &FontRequest,
    face: FontFace,
    family: String,
    tier: fn(FontFace) -> Tier,
) -> ResolvedFont {
    let metrics = face.metrics();
    let units = f32::from(metrics.units_per_em.max(1));
    let space = face.advance_em(' ').filter(|&width| width > 0.0);
    ResolvedFont {
        widths_em: req
            .chars
            .iter()
            .filter_map(|&ch| Some((ch, face.advance_em(ch)?)))
            .collect(),
        space_em: space.unwrap_or(DEFAULT_SPACE_EM),
        space_code: space.is_some(),
        ascent_em: f32::from(metrics.ascender) / units,
        descent_em: f32::from(metrics.descender).abs() / units,
        underline_em: underline_em(&face),
        notice: (req.family.to_lowercase() != family.to_lowercase())
            .then(|| notice(&req.family, &family)),
        family,
        tier: tier(face),
    }
}

fn underline_em(face: &FontFace) -> (f32, f32) {
    let metrics = face.metrics();
    let units = f32::from(metrics.units_per_em.max(1));
    if metrics.underline_thickness <= 0 {
        return DEFAULT_UNDERLINE_EM;
    }
    (
        -f32::from(metrics.underline_position) / units,
        f32::from(metrics.underline_thickness) / units,
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::source_index::{PageSource, SourceFont, SourceFontKind};
    use fonts::{bundled, FontFace, NoSystemFonts, StaticFontSource};
    use std::collections::{BTreeSet, HashMap};

    fn chars(text: &str) -> BTreeSet<char> {
        text.chars().collect()
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    /// A simple font with one code and one width per character of `encodes`.
    fn simple(base_font: &str, encodes: &str, seen: &str, program: Option<Vec<u8>>) -> SourceFont {
        let mut codes = HashMap::new();
        let mut widths_em = HashMap::new();
        for (index, ch) in encodes.chars().enumerate() {
            let code = 32 + index as u8;
            codes.insert(ch, code);
            widths_em.insert(code, 0.5 + index as f32 / 100.0);
        }
        source_font(
            base_font,
            SourceFontKind::Simple { codes, widths_em },
            seen,
            program,
        )
    }

    fn source_font(
        base_font: &str,
        kind: SourceFontKind,
        seen: &str,
        program: Option<Vec<u8>>,
    ) -> SourceFont {
        SourceFont {
            resource: b"F1".to_vec(),
            base_font: base_font.into(),
            kind,
            program,
            flags: 32,
            ascent_em: 0.9,
            descent_em: 0.25,
            seen: chars(seen),
        }
    }

    fn page(fonts: Vec<SourceFont>) -> PageSource {
        PageSource {
            page_id: (1, 0),
            streams: Vec::new(),
            fonts,
            shows: Vec::new(),
            balanced: true,
        }
    }

    fn style(family: &str, bold: bool, italic: bool) -> Vec<(usize, String, bool, bool)> {
        vec![(0, family.into(), bold, italic)]
    }

    fn request(family: &str, class: FontClass, text: &str) -> FontRequest {
        FontRequest::new(family, false, false, class, text)
    }

    fn relabelled(mut face: FontFace, family: &str) -> FontFace {
        face.family = family.into();
        face
    }

    fn noto_sans() -> FontFace {
        bundled(FontClass::Sans, false, false)
    }

    const LATIN_AND_CYRILLIC: &str = "Hello WordПривет";

    #[test]
    fn request_chars_are_nfc_without_whitespace() {
        let req = request("Arial", FontClass::Sans, "e\u{0301} a\u{00a0}b\n");
        assert_eq!(req.chars, chars("éab"));
    }

    #[test]
    fn original_font_reused_when_chars_were_seen() {
        let page = page(vec![simple(
            "ABCDEF+TimesNewRomanPSMT",
            "Helo ",
            "Helo",
            None,
        )]);
        let req = request("times newroman", FontClass::Serif, "Hello");
        let font = resolve(
            &req,
            &page,
            &style("Times New Roman", false, false),
            &NoSystemFonts,
            false,
        );
        assert!(matches!(font.tier, Tier::Original(0)), "{:?}", font.tier);
        assert_eq!(font.notice, None);
        assert_eq!(font.family, "times newroman");
        assert!(close(font.ascent_em, 0.9) && close(font.descent_em, 0.25));
        // ' ' is encodable, but this subset never drew it and has no program to check.
        assert!(close(font.space_em, 0.25) && !font.space_code);
        assert!(close(font.widths_em[&'H'], 0.5) && close(font.widths_em[&'o'], 0.53));
    }

    #[test]
    fn subset_without_cyrillic_is_not_reused() {
        let program = noto_sans().subset(&chars("Hello World")).unwrap();
        let font = simple(
            "ABCDEF+NotoSans-Regular",
            LATIN_AND_CYRILLIC,
            "Hello World",
            Some(program),
        );
        let req = request("Noto Sans", FontClass::Sans, "Привет");
        let font = resolve(
            &req,
            &page(vec![font]),
            &style("Noto Sans", false, false),
            &NoSystemFonts,
            false,
        );
        assert!(matches!(font.tier, Tier::Bundled(_)), "{:?}", font.tier);
        assert_eq!(font.family, "Noto Sans");
        assert_eq!(font.notice, None);
    }

    #[test]
    fn subset_without_program_needs_every_char_seen() {
        let font = simple("ABCDEF+Arial", LATIN_AND_CYRILLIC, "Hello World", None);
        let req = request("Arial", FontClass::Sans, "Hello Привет");
        let font = resolve(
            &req,
            &page(vec![font]),
            &style("Arial", false, false),
            &NoSystemFonts,
            false,
        );
        assert!(matches!(font.tier, Tier::Bundled(_)), "{:?}", font.tier);
    }

    #[test]
    fn embedded_cmap_extends_seen() {
        let program = noto_sans().bytes().to_vec();
        let font = simple(
            "ABCDEF+NotoSans-Regular",
            LATIN_AND_CYRILLIC,
            "H",
            Some(program),
        );
        let req = request("Noto Sans", FontClass::Sans, "Привет");
        let font = resolve(
            &req,
            &page(vec![font]),
            &style("Noto Sans", false, false),
            &NoSystemFonts,
            false,
        );
        assert!(matches!(font.tier, Tier::Original(0)), "{:?}", font.tier);
        assert_eq!(font.notice, None);
    }

    fn identity_hi() -> SourceFont {
        let kind = SourceFontKind::Identity {
            codes: HashMap::from([('H', 1), ('i', 2), ('?', 3)]),
            widths_em: HashMap::from([(1, 0.7), (2, 0.3)]),
            default_width_em: 1.0,
        };
        source_font("Arial", kind, "Hi?", None)
    }

    #[test]
    fn identity_font_reused_only_for_mapped_chars() {
        let page = page(vec![identity_hi()]);
        let styles = style("Arial", false, false);
        let hi = resolve(
            &request("Arial", FontClass::Sans, "Hi?"),
            &page,
            &styles,
            &NoSystemFonts,
            false,
        );
        assert!(matches!(hi.tier, Tier::Original(0)), "{:?}", hi.tier);
        // An unlisted code takes the default width; no space code means the default gap.
        assert!(close(hi.widths_em[&'?'], 1.0));
        assert!(close(hi.space_em, 0.25) && !hi.space_code);
        let more = resolve(
            &request("Arial", FontClass::Sans, "Hii!"),
            &page,
            &styles,
            &NoSystemFonts,
            false,
        );
        assert!(matches!(more.tier, Tier::Bundled(_)), "{:?}", more.tier);
        // Arial has a metric-compatible twin: no notice.
        assert_eq!(more.family, "Liberation Sans");
        assert_eq!(more.notice, None);
    }

    #[test]
    fn system_font_used_without_notice() {
        let system = StaticFontSource(vec![relabelled(noto_sans(), "Helvetica")]);
        let req = request("Helvetica", FontClass::Sans, "Привет");
        let font = resolve(&req, &page(Vec::new()), &[], &system, false);
        assert!(
            matches!(&font.tier, Tier::System(face) if face.family == "Helvetica"),
            "{:?}",
            font.tier
        );
        assert_eq!(font.family, "Helvetica");
        assert_eq!(font.notice, None);
    }

    #[test]
    fn system_font_missing_a_glyph_falls_through() {
        let system = StaticFontSource(vec![relabelled(noto_sans(), "Helvetica")]);
        let req = request("Helvetica", FontClass::Sans, "中");
        let font = resolve(&req, &page(Vec::new()), &[], &system, false);
        assert!(matches!(font.tier, Tier::Bundled(_)), "{:?}", font.tier);
    }

    #[test]
    fn bundled_substitute_with_exact_notice() {
        let req = request("Futura", FontClass::Sans, "Привет");
        let font = resolve(&req, &page(Vec::new()), &[], &NoSystemFonts, false);
        assert!(matches!(&font.tier, Tier::Bundled(face) if face.family == "Noto Sans"));
        let expected = FontNotice {
            requested: "Futura".into(),
            substitute: "Noto Sans".into(),
            message: "Font Futura unavailable — substituted with Noto Sans".into(),
        };
        assert_eq!(font.notice, Some(expected.clone()));
        assert_eq!(notice("Futura", "Noto Sans"), expected);
    }

    #[test]
    fn style_mismatch_is_not_original() {
        let page = page(vec![simple("TimesNewRomanPS-BoldMT", "Helo", "Helo", None)]);
        let req = request("Times New Roman", FontClass::Serif, "Hello");
        let font = resolve(
            &req,
            &page,
            &style("Times New Roman", true, false),
            &NoSystemFonts,
            false,
        );
        assert!(matches!(&font.tier, Tier::Bundled(face) if face.family == "Liberation Serif"));
        let italic = resolve(
            &req,
            &page,
            &style("Times New Roman", false, true),
            &NoSystemFonts,
            false,
        );
        assert!(matches!(italic.tier, Tier::Bundled(_)));
        let other = resolve(
            &req,
            &page,
            &style("Georgia", false, false),
            &NoSystemFonts,
            false,
        );
        assert!(matches!(other.tier, Tier::Bundled(_)));
    }

    #[test]
    fn type3_never_original() {
        let page = page(vec![
            source_font("Glyphs", SourceFontKind::Type3, "Hi", None),
            source_font(
                "Glyphs",
                SourceFontKind::Unsupported("encoding"),
                "Hi",
                None,
            ),
        ]);
        let req = request("Glyphs", FontClass::Sans, "Hi");
        for index in [0, 1] {
            let styles = [(index, "Glyphs".to_owned(), false, false)];
            let font = resolve(&req, &page, &styles, &NoSystemFonts, false);
            assert!(matches!(font.tier, Tier::Bundled(_)), "{:?}", font.tier);
        }
        // Empty content still never reuses a font the writer cannot encode with.
        let empty = request("Glyphs", FontClass::Sans, "");
        let font = resolve(
            &empty,
            &page,
            &style("Glyphs", false, false),
            &NoSystemFonts,
            false,
        );
        assert!(matches!(font.tier, Tier::Bundled(_)));
    }

    /// Sets the OS/2 `fsType` of a font with a plain table directory.
    fn with_fs_type(bytes: &[u8], fs_type: u16) -> Vec<u8> {
        let mut bytes = bytes.to_vec();
        let tables = usize::from(u16::from_be_bytes([bytes[4], bytes[5]]));
        let os2 = (0..tables)
            .map(|index| 12 + 16 * index)
            .find(|&record| &bytes[record..record + 4] == b"OS/2")
            .unwrap();
        let offset = u32::from_be_bytes(bytes[os2 + 8..os2 + 12].try_into().unwrap()) as usize;
        bytes[offset + 8..offset + 10].copy_from_slice(&fs_type.to_be_bytes());
        bytes
    }

    #[test]
    fn non_embeddable_system_font_falls_through() {
        let restricted =
            FontFace::from_bytes(with_fs_type(noto_sans().bytes(), 0x0002).into(), 0).unwrap();
        assert!(!restricted.embeddable());
        let system = StaticFontSource(vec![relabelled(restricted, "Helvetica")]);
        let req = request("Helvetica", FontClass::Sans, "Hello");
        let font = resolve(&req, &page(Vec::new()), &[], &system, false);
        assert!(matches!(font.tier, Tier::Bundled(_)), "{:?}", font.tier);
        // The twin of Helvetica takes over silently.
        assert_eq!(font.family, "Liberation Sans");
        assert_eq!(font.notice, None);
    }

    #[test]
    fn exclude_original_skips_tier1() {
        let page = page(vec![simple(
            "ABCDEF+TimesNewRomanPSMT",
            "Helo ",
            "Helo",
            None,
        )]);
        let req = request("Times New Roman", FontClass::Serif, "Hello");
        let styles = style("Times New Roman", false, false);
        let font = resolve(&req, &page, &styles, &NoSystemFonts, true);
        assert!(matches!(&font.tier, Tier::Bundled(face) if face.family == "Liberation Serif"));
        assert_eq!(font.notice, None);
        let system = StaticFontSource(vec![relabelled(noto_sans(), "Times New Roman")]);
        let font = resolve(&req, &page, &styles, &system, true);
        assert!(matches!(font.tier, Tier::System(_)), "{:?}", font.tier);
        assert_eq!(font.notice, None);
    }

    #[test]
    fn measure_uses_pdf_widths_for_original_and_hmtx_for_embedded() {
        let mut codes = HashMap::from([('H', 72), ('i', 105)]);
        codes.insert(' ', 32);
        let widths_em = HashMap::from([(72, 0.722), (105, 0.278), (32, 0.25)]);
        let kind = SourceFontKind::Simple { codes, widths_em };
        let page = page(vec![source_font("Helvetica", kind, "Hi", None)]);
        let req = request("Helvetica", FontClass::Sans, "Hi");
        let original = resolve(
            &req,
            &page,
            &style("Helvetica", false, false),
            &NoSystemFonts,
            false,
        );
        assert!(matches!(original.tier, Tier::Original(0)));
        let bundled = resolve(
            &req,
            &page,
            &style("Helvetica", false, false),
            &NoSystemFonts,
            true,
        );
        assert!(matches!(bundled.tier, Tier::Bundled(_)));
        let face = fonts::bundled_twin("Helvetica", false, false).unwrap();
        let (w_h, w_i, w_space) = (
            face.advance_em('H').unwrap(),
            face.advance_em('i').unwrap(),
            face.advance_em(' ').unwrap(),
        );
        let metrics = face.metrics();
        let upem = f32::from(metrics.units_per_em);
        let set = FontSet(vec![original, bundled]);

        assert!(close(set.advance(0, "Hi", 10.0), (0.722 + 0.278) * 10.0));
        assert!(close(
            set.advance(0, "H i", 10.0),
            (0.722 + 0.25 + 0.278) * 10.0
        ));
        assert!(close(set.ascent(0, 10.0), 9.0) && close(set.descent(0, 10.0), 2.5));
        assert!(close(set.advance(1, "Hi", 10.0), (w_h + w_i) * 10.0));
        assert!(close(
            set.advance(1, "H i", 10.0),
            (w_h + w_space + w_i) * 10.0
        ));
        assert!(close(
            set.ascent(1, 10.0),
            f32::from(metrics.ascender) / upem * 10.0
        ));
        assert!(close(
            set.descent(1, 10.0),
            -f32::from(metrics.descender) / upem * 10.0
        ));
        let (position, thickness) = set.0[1].underline_em;
        assert!(close(
            position,
            -f32::from(metrics.underline_position) / upem
        ));
        assert!(close(
            thickness,
            f32::from(metrics.underline_thickness) / upem
        ));
        assert!(position > 0.0 && thickness > 0.0);
    }

    /// A simple font whose codes 32.. map `encodes`, with the given widths.
    fn simple_with_widths(
        base_font: &str,
        encodes: &[(char, f32)],
        seen: &str,
        program: Option<Vec<u8>>,
    ) -> SourceFont {
        let mut codes = HashMap::new();
        let mut widths_em = HashMap::new();
        for (&(ch, width), code) in encodes.iter().zip(32u8..) {
            codes.insert(ch, code);
            widths_em.insert(code, width);
        }
        source_font(
            base_font,
            SourceFontKind::Simple { codes, widths_em },
            seen,
            program,
        )
    }

    #[test]
    fn subset_space_of_zero_width_uses_the_default_gap() {
        // Code 32 is ' ' at width 0 (a /Widths zero or MissingWidth 0), and no show drew it.
        let font = simple_with_widths(
            "ABCDEF+Arial",
            &[(' ', 0.0), ('H', 0.7), ('i', 0.3)],
            "Hi",
            None,
        );
        let req = request("Arial", FontClass::Sans, "Hi Hi");
        let font = resolve(
            &req,
            &page(vec![font]),
            &style("Arial", false, false),
            &NoSystemFonts,
            false,
        );
        assert!(matches!(font.tier, Tier::Original(0)), "{:?}", font.tier);
        assert!(close(font.space_em, DEFAULT_SPACE_EM) && !font.space_code);
        let set = FontSet(vec![font]);
        assert!(close(
            set.advance(0, "H i", 10.0),
            (0.7 + 0.25 + 0.3) * 10.0
        ));
    }

    #[test]
    fn subset_space_is_written_only_when_seen_or_in_the_program() {
        let encodes = [(' ', 0.26), ('H', 0.7), ('i', 0.3)];
        let styles = style("Noto Sans", false, false);
        let req = request("Noto Sans", FontClass::Sans, "Hi");
        for (seen, program, expected) in [
            ("Hi", None, false),
            ("H i", None, true),
            ("Hi", Some(noto_sans().bytes().to_vec()), true),
            ("Hi", Some(noto_sans().subset(&chars("Hi")).unwrap()), false),
        ] {
            let font = simple_with_widths("ABCDEF+NotoSans-Regular", &encodes, seen, program);
            let font = resolve(&req, &page(vec![font]), &styles, &NoSystemFonts, false);
            assert!(matches!(font.tier, Tier::Original(0)), "{:?}", font.tier);
            assert_eq!(font.space_code, expected, "seen {seen:?}");
            let gap = if expected { 0.26 } else { DEFAULT_SPACE_EM };
            assert!(close(font.space_em, gap), "seen {seen:?}");
        }
        // A non-subset font needs only a positive width for its space code.
        let font = simple_with_widths("Arial", &encodes, "Hi", None);
        let font = resolve(
            &request("Arial", FontClass::Sans, "Hi"),
            &page(vec![font]),
            &style("Arial", false, false),
            &NoSystemFonts,
            false,
        );
        assert!(font.space_code && close(font.space_em, 0.26));
    }

    #[test]
    fn zero_width_char_is_not_encodable_unless_it_is_a_mark() {
        let encodes = [('H', 0.7), ('i', 0.0), ('q', 0.5), ('\u{0301}', 0.0)];
        let page = page(vec![simple_with_widths("Arial", &encodes, "", None)]);
        let styles = style("Arial", false, false);
        let zero = resolve(
            &request("Arial", FontClass::Sans, "Hi"),
            &page,
            &styles,
            &NoSystemFonts,
            false,
        );
        assert!(matches!(zero.tier, Tier::Bundled(_)), "{:?}", zero.tier);
        let system = StaticFontSource(vec![relabelled(noto_sans(), "Arial")]);
        let zero = resolve(
            &request("Arial", FontClass::Sans, "Hi"),
            &page,
            &styles,
            &system,
            false,
        );
        assert!(matches!(zero.tier, Tier::System(_)), "{:?}", zero.tier);
        assert!(zero.space_code && zero.space_em > 0.0);
        // q + combining acute has no precomposed form, so the mark stays and may be 0 wide.
        let mark = resolve(
            &request("Arial", FontClass::Sans, "Hq\u{0301}"),
            &page,
            &styles,
            &NoSystemFonts,
            false,
        );
        assert!(matches!(mark.tier, Tier::Original(0)), "{:?}", mark.tier);
    }

    #[test]
    fn a_missing_calibri_is_set_in_its_metric_twin_without_a_notice() {
        let req = request("Calibri", FontClass::Sans, "ZUS Centrum Obsługi Świadczeń");
        let font = resolve(
            &req,
            &page(vec![]),
            &style("Calibri", false, false),
            &NoSystemFonts,
            false,
        );
        assert!(matches!(font.tier, Tier::Bundled(_)), "{:?}", font.tier);
        assert_eq!(font.family, "Carlito");
        assert_eq!(font.notice, None, "the twin lays out like the original");
        assert!((font.widths_em[&'a'] - 981.0 / 2048.0).abs() < 0.01);
    }

    #[test]
    fn twins_follow_the_requested_style() {
        let mut req = request("Calibri", FontClass::Sans, "Bold italic");
        req.bold = true;
        req.italic = true;
        let font = resolve(
            &req,
            &page(vec![]),
            &style("Calibri", true, true),
            &NoSystemFonts,
            false,
        );
        let Tier::Bundled(face) = font.tier else {
            panic!("expected a bundled face")
        };
        assert!(face.bold && face.italic, "{}", face.postscript_name);
    }

    #[test]
    fn a_twin_that_cannot_draw_a_character_gives_way_to_noto_with_a_notice() {
        let req = request("Segoe UI", FontClass::Sans, "Привет");
        let font = resolve(
            &req,
            &page(vec![]),
            &style("Segoe UI", false, false),
            &NoSystemFonts,
            false,
        );
        assert_eq!(font.family, "Noto Sans");
        assert!(font.notice.is_some());
    }

    #[test]
    fn fonts_without_a_twin_still_say_they_were_replaced() {
        let req = request("Zapfino", FontClass::Sans, "Hello");
        let font = resolve(
            &req,
            &page(vec![]),
            &style("Zapfino", false, false),
            &NoSystemFonts,
            false,
        );
        assert_eq!(font.family, "Noto Sans");
        assert_eq!(
            font.notice.map(|notice| notice.message),
            Some("Font Zapfino unavailable — substituted with Noto Sans".into())
        );
    }
}
