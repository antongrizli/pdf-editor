use std::sync::{Arc, OnceLock};

use crate::{FontClass, FontFace};

pub fn bundled_family(class: FontClass) -> &'static str {
    match class {
        FontClass::Sans => "Noto Sans",
        FontClass::Serif => "Noto Serif",
        FontClass::Mono => "Noto Sans Mono",
    }
}

pub fn bundled(class: FontClass, bold: bool, italic: bool) -> FontFace {
    macro_rules! face {
        ($filename:literal) => {{
            static FACE: OnceLock<FontFace> = OnceLock::new();
            FACE.get_or_init(|| {
                let bytes = Arc::from(&include_bytes!(concat!("../assets/noto/", $filename))[..]);
                FontFace::from_bytes(bytes, 0).expect("bundled font is validated by the font suite")
            })
            .clone()
        }};
    }
    match (class, bold, italic) {
        (FontClass::Sans, false, false) => face!("NotoSans-Regular.ttf"),
        (FontClass::Sans, true, false) => face!("NotoSans-Bold.ttf"),
        (FontClass::Sans, false, true) => face!("NotoSans-Italic.ttf"),
        (FontClass::Sans, true, true) => face!("NotoSans-BoldItalic.ttf"),
        (FontClass::Serif, false, false) => face!("NotoSerif-Regular.ttf"),
        (FontClass::Serif, true, false) => face!("NotoSerif-Bold.ttf"),
        (FontClass::Serif, false, true) => face!("NotoSerif-Italic.ttf"),
        (FontClass::Serif, true, true) => face!("NotoSerif-BoldItalic.ttf"),
        (FontClass::Mono, false, _) => face!("NotoSansMono-Regular.ttf"),
        (FontClass::Mono, true, _) => face!("NotoSansMono-Bold.ttf"),
    }
}

/// Open fonts that draw with the letter widths of popular proprietary ones, so text set in
/// them lays out as it did in the original: Carlito for Calibri, Caladea for Cambria, Liberation
/// for Arial, Times New Roman and Courier New, Selawik for Segoe UI. Each is licensed for
/// redistribution (SIL OFL 1.1); the originals are not.
#[derive(Clone, Copy)]
enum Twin {
    Carlito,
    Caladea,
    LiberationSans,
    LiberationSerif,
    LiberationMono,
    Selawik,
}

impl Twin {
    fn family(self) -> &'static str {
        match self {
            Twin::Carlito => "Carlito",
            Twin::Caladea => "Caladea",
            Twin::LiberationSans => "Liberation Sans",
            Twin::LiberationSerif => "Liberation Serif",
            Twin::LiberationMono => "Liberation Mono",
            Twin::Selawik => "Selawik",
        }
    }
}

/// The bundled twin of a font family name, matched ignoring case, spaces and punctuation.
fn twin_of(family: &str) -> Option<Twin> {
    let key: String = family
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect();
    Some(match key.as_str() {
        "calibri" | "carlito" => Twin::Carlito,
        "cambria" | "caladea" => Twin::Caladea,
        "arial" | "arialmt" | "helvetica" | "liberationsans" | "arimo" => Twin::LiberationSans,
        "timesnewroman" | "timesnewromanps" | "timesnewromanpsmt" | "times" | "liberationserif"
        | "tinos" => Twin::LiberationSerif,
        "couriernew" | "couriernewps" | "couriernewpsmt" | "courier" | "liberationmono"
        | "cousine" => Twin::LiberationMono,
        "segoeui" | "selawik" => Twin::Selawik,
        _ => return None,
    })
}

/// The name of the bundled family that stands in for `family`, if there is one.
pub fn twin_family(family: &str) -> Option<&'static str> {
    twin_of(family).map(Twin::family)
}

/// Every family the app carries, for font pickers.
pub fn bundled_family_names() -> Vec<&'static str> {
    let mut names = vec!["Noto Sans", "Noto Serif", "Noto Sans Mono"];
    names.extend(
        [
            Twin::Carlito,
            Twin::Caladea,
            Twin::LiberationSans,
            Twin::LiberationSerif,
            Twin::LiberationMono,
            Twin::Selawik,
        ]
        .map(Twin::family),
    );
    names
}

/// The face of the twin for `family` in the requested style. A family without that style (Selawik
/// has no italic) gives its nearest upright or regular face, which says what it is.
pub fn bundled_twin(family: &str, bold: bool, italic: bool) -> Option<FontFace> {
    macro_rules! face {
        ($path:literal) => {{
            static FACE: OnceLock<FontFace> = OnceLock::new();
            FACE.get_or_init(|| {
                let bytes = Arc::from(&include_bytes!(concat!("../assets/", $path))[..]);
                FontFace::from_bytes(bytes, 0).expect("bundled font is validated by the font suite")
            })
            .clone()
        }};
    }
    let twin = twin_of(family)?;
    Some(match (twin, bold, italic) {
        (Twin::Carlito, false, false) => face!("carlito/Carlito-Regular.ttf"),
        (Twin::Carlito, true, false) => face!("carlito/Carlito-Bold.ttf"),
        (Twin::Carlito, false, true) => face!("carlito/Carlito-Italic.ttf"),
        (Twin::Carlito, true, true) => face!("carlito/Carlito-BoldItalic.ttf"),
        (Twin::Caladea, false, false) => face!("caladea/Caladea-Regular.ttf"),
        (Twin::Caladea, true, false) => face!("caladea/Caladea-Bold.ttf"),
        (Twin::Caladea, false, true) => face!("caladea/Caladea-Italic.ttf"),
        (Twin::Caladea, true, true) => face!("caladea/Caladea-BoldItalic.ttf"),
        (Twin::LiberationSans, false, false) => face!("liberation/LiberationSans-Regular.ttf"),
        (Twin::LiberationSans, true, false) => face!("liberation/LiberationSans-Bold.ttf"),
        (Twin::LiberationSans, false, true) => face!("liberation/LiberationSans-Italic.ttf"),
        (Twin::LiberationSans, true, true) => face!("liberation/LiberationSans-BoldItalic.ttf"),
        (Twin::LiberationSerif, false, false) => face!("liberation/LiberationSerif-Regular.ttf"),
        (Twin::LiberationSerif, true, false) => face!("liberation/LiberationSerif-Bold.ttf"),
        (Twin::LiberationSerif, false, true) => face!("liberation/LiberationSerif-Italic.ttf"),
        (Twin::LiberationSerif, true, true) => face!("liberation/LiberationSerif-BoldItalic.ttf"),
        (Twin::LiberationMono, false, false) => face!("liberation/LiberationMono-Regular.ttf"),
        (Twin::LiberationMono, true, false) => face!("liberation/LiberationMono-Bold.ttf"),
        (Twin::LiberationMono, false, true) => face!("liberation/LiberationMono-Italic.ttf"),
        (Twin::LiberationMono, true, true) => face!("liberation/LiberationMono-BoldItalic.ttf"),
        (Twin::Selawik, false, _) => face!("selawik/Selawik-Regular.ttf"),
        (Twin::Selawik, true, _) => face!("selawik/Selawik-Bold.ttf"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sfnt_covers;
    use std::collections::BTreeSet;

    fn chars(text: &str) -> BTreeSet<char> {
        text.chars().collect()
    }

    #[test]
    fn bundled_variants_cover_latin_and_cyrillic_and_can_be_embedded() {
        for class in [FontClass::Sans, FontClass::Serif, FontClass::Mono] {
            for (bold, italic) in [(false, false), (true, false), (false, true), (true, true)] {
                let face = bundled(class, bold, italic);
                assert_eq!(face.family, bundled_family(class));
                assert_eq!(face.bold, bold);
                assert_eq!(face.italic, italic && class != FontClass::Mono);
                assert!(face.has_truetype_outlines() && face.embeddable());
                let missing = face.missing(&chars("AaZz ÀÉ ЁёЙйЩщ 09 .,;:!?«»–—•"));
                assert!(missing.is_empty(), "{}: {missing:?}", face.postscript_name);
            }
        }
    }

    #[test]
    fn subset_round_trips_selected_glyphs_and_their_advances() {
        let font = bundled(FontClass::Sans, false, false);
        assert_eq!(font.missing(&chars("A中")), ['中']);
        let selected = chars("Привет");
        let subset = font.subset(&selected).unwrap();
        assert!(subset.len() < 30_000);
        assert!(sfnt_covers(&subset, &selected));
        assert!(!sfnt_covers(&subset, &chars("Q")));
        let subset = FontFace::from_bytes(subset.into(), 0).unwrap();
        let advance = font.advance_em('П').unwrap();
        assert!((0.2..1.0).contains(&advance));
        assert!((subset.advance_em('П').unwrap() - advance).abs() < 1e-4);
    }

    #[test]
    fn office_names_map_to_metric_compatible_twins() {
        for (name, family) in [
            ("Calibri", "Carlito"),
            ("calibri", "Carlito"),
            ("Cambria", "Caladea"),
            ("Arial", "Liberation Sans"),
            ("ArialMT", "Liberation Sans"),
            ("Helvetica", "Liberation Sans"),
            ("Times New Roman", "Liberation Serif"),
            ("TimesNewRoman", "Liberation Serif"),
            ("Courier New", "Liberation Mono"),
            ("Segoe UI", "Selawik"),
            ("Carlito", "Carlito"),
        ] {
            let face =
                bundled_twin(name, false, false).unwrap_or_else(|| panic!("no twin for {name}"));
            assert_eq!(face.family, family, "{name}");
        }
        assert!(bundled_twin("Zapfino", false, false).is_none());
        assert!(bundled_twin("", false, false).is_none());
        assert_eq!(twin_family("Calibri"), Some("Carlito"));
        assert_eq!(twin_family("Noto Sans"), None);
    }

    #[test]
    fn twins_follow_bold_and_italic_where_the_family_has_them() {
        let face = bundled_twin("Calibri", true, true).unwrap();
        assert!(face.bold && face.italic, "{}", face.postscript_name);
        let face = bundled_twin("Times New Roman", true, false).unwrap();
        assert!(face.bold && !face.italic);
        // Selawik has no italic: the upright face is used and says so.
        let face = bundled_twin("Segoe UI", false, true).unwrap();
        assert!(!face.italic);
        assert!(bundled_twin("Segoe UI", true, true).unwrap().bold);
    }

    #[test]
    fn twins_have_the_widths_of_the_fonts_they_stand_in_for() {
        // Advance of 'a' in em, from the original fonts' hmtx tables (units per em 2048).
        for (name, original) in [
            ("Calibri", 981.0 / 2048.0),
            ("Arial", 1139.0 / 2048.0),
            ("Times New Roman", 909.0 / 2048.0),
            ("Courier New", 1229.0 / 2048.0),
        ] {
            let advance = bundled_twin(name, false, false)
                .unwrap()
                .advance_em('a')
                .unwrap();
            assert!(
                (advance - original).abs() < 0.01,
                "{name}: {advance} vs {original}"
            );
        }
    }

    #[test]
    fn twins_draw_polish_and_can_be_embedded() {
        let polish = chars("ąćęłńóśźżĄĆĘŁŃÓŚŹŻ ZUS Centrum Obsługi Świadczeń");
        for name in [
            "Calibri",
            "Cambria",
            "Arial",
            "Times New Roman",
            "Courier New",
            "Segoe UI",
        ] {
            for (bold, italic) in [(false, false), (true, false), (false, true), (true, true)] {
                let face = bundled_twin(name, bold, italic).unwrap();
                assert!(face.has_truetype_outlines() && face.embeddable(), "{name}");
                let missing = face.missing(&polish);
                assert!(
                    missing.is_empty(),
                    "{} lacks {missing:?}",
                    face.postscript_name
                );
            }
        }
    }

    #[test]
    fn most_twins_also_draw_cyrillic() {
        let cyrillic = chars("ЁёЙйЩщ Привет");
        for name in ["Calibri", "Arial", "Times New Roman", "Courier New"] {
            let missing = bundled_twin(name, false, false).unwrap().missing(&cyrillic);
            assert!(missing.is_empty(), "{name}: {missing:?}");
        }
        // Selawik is Latin only: Cyrillic text in Segoe UI is set in Noto, which the resolver
        // chooses when a twin does not cover every character.
        assert!(!bundled_twin("Segoe UI", false, false)
            .unwrap()
            .missing(&cyrillic)
            .is_empty());
    }

    #[test]
    fn every_bundled_family_is_listed() {
        let families = bundled_family_names();
        for family in [
            "Noto Sans",
            "Noto Serif",
            "Noto Sans Mono",
            "Carlito",
            "Caladea",
            "Liberation Sans",
            "Liberation Serif",
            "Liberation Mono",
            "Selawik",
        ] {
            assert!(families.contains(&family), "{family}");
        }
    }
}
