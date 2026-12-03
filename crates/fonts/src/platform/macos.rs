use std::{fs, ptr, sync::Arc};

use objc2_core_foundation::{CFArray, CFRetained, CFString, CFURL};
use objc2_core_text::{
    kCTFontURLAttribute, CTFont, CTFontManagerCopyAvailableFontFamilyNames, CTFontSymbolicTraits,
};

use crate::{FontFace, FontQuery, SystemFontSource};

pub(super) struct CoreTextSource;

fn by_name(name: &str) -> CFRetained<CTFont> {
    // SAFETY: the font name is a live CFString. A null matrix requests the default transform.
    unsafe { CTFont::with_name(&CFString::from_str(name), 12.0, ptr::null()) }
}

fn matches(font: &CTFont, query: &FontQuery) -> bool {
    // SAFETY: both methods read properties of a live CTFont.
    let (family, traits) = unsafe { (font.family_name().to_string(), font.symbolic_traits()) };
    query.matches(
        &family,
        traits.contains(CTFontSymbolicTraits::TraitBold),
        traits.contains(CTFontSymbolicTraits::TraitItalic),
    )
}

fn postscript(font: &CTFont) -> String {
    // SAFETY: this method reads a property of a live CTFont.
    unsafe { font.post_script_name().to_string() }
}

fn load_face(font: &CTFont, query: &FontQuery) -> Option<FontFace> {
    // SAFETY: kCTFontURLAttribute is a framework-owned CFString. Check the runtime
    // type of the returned attribute before treating it as a CFURL.
    let url = unsafe { font.attribute(kCTFontURLAttribute)? }
        .downcast::<CFURL>()
        .ok()?;
    let bytes: Arc<[u8]> = fs::read(url.to_file_path()?).ok()?.into();
    let expected = postscript(font);
    let count = crate::Sfnt::faces_in(&bytes);
    (0..count)
        .filter_map(|index| FontFace::from_bytes(bytes.clone(), index).ok())
        .find(|face| {
            face.postscript_name.eq_ignore_ascii_case(&expected)
                && query.matches(&face.family, face.bold, face.italic)
        })
}

impl SystemFontSource for CoreTextSource {
    fn find(&self, query: &FontQuery) -> Option<FontFace> {
        if let Some(name) = &query.postscript_name {
            let font = by_name(name);
            if postscript(&font).eq_ignore_ascii_case(name) && matches(&font, query) {
                if let Some(face) = load_face(&font, query) {
                    return Some(face);
                }
            }
        }
        let font = by_name(&query.family);
        if matches(&font, query) {
            if let Some(face) = load_face(&font, query) {
                return Some(face);
            }
        }
        let mut traits = CTFontSymbolicTraits::empty();
        traits.set(CTFontSymbolicTraits::TraitBold, query.bold);
        traits.set(CTFontSymbolicTraits::TraitItalic, query.italic);
        let mask = CTFontSymbolicTraits::TraitBold | CTFontSymbolicTraits::TraitItalic;
        // SAFETY: the source font is live. A null matrix requests the default transform.
        let styled = unsafe { font.copy_with_symbolic_traits(12.0, ptr::null(), traits, mask) }?;
        matches(&styled, query)
            .then(|| load_face(&styled, query))
            .flatten()
    }

    fn families(&self) -> Vec<String> {
        // SAFETY: Core Text documents the returned array as containing only CFStrings.
        let names = unsafe {
            CFRetained::cast_unchecked::<CFArray<CFString>>(
                CTFontManagerCopyAvailableFontFamilyNames(),
            )
        };
        let mut families: Vec<_> = names
            .iter()
            .map(|value| value.to_string())
            .filter(|name| !name.is_empty() && !name.starts_with('.'))
            .collect();
        families.sort_unstable();
        families.dedup();
        families
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_exact_helvetica_faces_from_the_system() {
        let query = |family: &str, bold, postscript_name: Option<&str>| FontQuery {
            postscript_name: postscript_name.map(str::to_owned),
            family: family.to_owned(),
            bold,
            italic: false,
        };
        for (bold, name) in [(false, "Helvetica"), (true, "Helvetica-Bold")] {
            let face = CoreTextSource
                .find(&query("Helvetica", bold, None))
                .unwrap();
            assert_eq!(face.postscript_name, name);
            assert_eq!(face.bold, bold);
            assert!(face.covers(&"Hello".chars().collect()));
            let exact = CoreTextSource
                .find(&query("Helvetica", bold, Some(name)))
                .unwrap();
            assert_eq!(exact.index(), face.index());
        }
        assert!(CoreTextSource
            .find(&query("No Such Font PDF Editor", false, None))
            .is_none());
        let families = CoreTextSource.families();
        assert!(families.iter().any(|name| name == "Helvetica"));
        assert!(families.windows(2).all(|pair| pair[0] < pair[1]));
    }
}
