#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FontClass {
    Sans,
    Serif,
    Mono,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct FamilyKey {
    pub family: String,
    pub bold: bool,
    pub italic: bool,
}

pub fn parse_base_font(name: &str) -> FamilyKey {
    let name = name
        .trim()
        .split_once('+')
        .filter(|(prefix, _)| prefix.len() == 6 && prefix.bytes().all(|c| c.is_ascii_uppercase()))
        .map_or(name.trim(), |(_, name)| name);
    let name = ["PSMT", "MT", "PS"]
        .into_iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        .unwrap_or(name);
    let (family, style) = name
        .rsplit_once(['-', ','])
        .filter(|(_, style)| {
            let style = style.to_ascii_lowercase();
            matches!(style.as_str(), "regular" | "roman" | "book")
                || ["bold", "black", "italic", "oblique"]
                    .into_iter()
                    .any(|flag| style.contains(flag))
        })
        .unwrap_or((name, ""));
    let family = ["PSMT", "MT", "PS"]
        .into_iter()
        .find_map(|suffix| family.strip_suffix(suffix))
        .unwrap_or(family);
    let style = style.to_ascii_lowercase();
    let mut spaced = String::new();
    let mut previous = None;
    for ch in family.trim().chars() {
        if previous.is_some_and(char::is_lowercase) && ch.is_uppercase() {
            spaced.push(' ');
        }
        spaced.push(ch);
        previous = Some(ch);
    }
    FamilyKey {
        family: spaced,
        bold: style.contains("bold") || style.contains("black"),
        italic: style.contains("italic") || style.contains("oblique"),
    }
}

pub fn classify(family: &str) -> FontClass {
    let name = family.to_ascii_lowercase();
    if ["mono", "courier", "consolas", "menlo"]
        .into_iter()
        .any(|word| name.contains(word))
    {
        FontClass::Mono
    } else if !name.contains("sans serif")
        && [
            "serif", "times", "roman", "georgia", "garamond", "cambria", "book", "minion",
        ]
        .into_iter()
        .any(|word| name.contains(word))
    {
        FontClass::Serif
    } else {
        FontClass::Sans
    }
}

pub fn css_stack(family: &str, class: FontClass) -> String {
    let generic = match class {
        FontClass::Sans => "sans-serif",
        FontClass::Serif => "serif",
        FontClass::Mono => "monospace",
    };
    let fallback = crate::bundled_family(class);
    let safe: String = family.chars().filter(|c| !c.is_control()).collect();
    if safe.is_empty() || safe.eq_ignore_ascii_case(fallback) {
        return format!("\"{fallback}\", {generic}");
    }
    let escaped = safe.replace('\\', "\\\\").replace('"', "\\\"");
    // The preview must draw with the font the saved text will use, so a metric twin comes first.
    match crate::twin_family(&safe).filter(|twin| !twin.eq_ignore_ascii_case(&safe)) {
        Some(twin) => format!("\"{escaped}\", \"{twin}\", \"{fallback}\", {generic}"),
        None => format!("\"{escaped}\", \"{fallback}\", {generic}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_pdf_names_to_font_families_and_variants() {
        for (name, family, bold, italic) in [
            (
                "ABCDEF+TimesNewRomanPS-BoldItalicMT",
                "Times New Roman",
                true,
                true,
            ),
            ("Arial,Bold", "Arial", true, false),
            ("NotoSans-Regular", "Noto Sans", false, false),
            ("Helvetica", "Helvetica", false, false),
            ("Family-Display", "Family-Display", false, false),
        ] {
            assert_eq!(
                parse_base_font(name),
                FamilyKey {
                    family: family.into(),
                    bold,
                    italic
                }
            );
        }
    }

    #[test]
    fn class_and_css_fallbacks_are_safe() {
        assert_eq!(classify("Times New Roman"), FontClass::Serif);
        assert_eq!(classify("Courier New"), FontClass::Mono);
        assert_eq!(classify("Arial"), FontClass::Sans);
        assert_eq!(
            css_stack("Georgia", FontClass::Serif),
            "\"Georgia\", \"Noto Serif\", serif"
        );
        assert_eq!(
            css_stack("Noto Sans", FontClass::Sans),
            "\"Noto Sans\", sans-serif"
        );
    }

    #[test]
    fn css_stacks_put_the_metric_twin_before_the_class_fallback() {
        assert_eq!(
            css_stack("Calibri", FontClass::Sans),
            "\"Calibri\", \"Carlito\", \"Noto Sans\", sans-serif"
        );
        assert_eq!(
            css_stack("Times New Roman", FontClass::Serif),
            "\"Times New Roman\", \"Liberation Serif\", \"Noto Serif\", serif"
        );
        // The twin itself, and fonts without one, are unchanged.
        assert_eq!(
            css_stack("Carlito", FontClass::Sans),
            "\"Carlito\", \"Noto Sans\", sans-serif"
        );
        assert_eq!(
            css_stack("Zapfino", FontClass::Sans),
            "\"Zapfino\", \"Noto Sans\", sans-serif"
        );
    }
}
