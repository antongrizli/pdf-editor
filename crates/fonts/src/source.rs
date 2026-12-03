use crate::FontFace;

#[derive(Clone, Debug)]
pub struct FontQuery {
    pub postscript_name: Option<String>,
    pub family: String,
    pub bold: bool,
    pub italic: bool,
}

impl FontQuery {
    pub(crate) fn matches(&self, family: &str, bold: bool, italic: bool) -> bool {
        self.family.eq_ignore_ascii_case(family) && self.bold == bold && self.italic == italic
    }
}

pub trait SystemFontSource: Send + Sync {
    /// Locates the requested family and style exactly. A fallback family is not a match.
    fn find(&self, query: &FontQuery) -> Option<FontFace>;
    fn families(&self) -> Vec<String>;
}

pub struct NoSystemFonts;

impl SystemFontSource for NoSystemFonts {
    fn find(&self, _: &FontQuery) -> Option<FontFace> {
        None
    }

    fn families(&self) -> Vec<String> {
        Vec::new()
    }
}

pub struct StaticFontSource(pub Vec<FontFace>);

impl SystemFontSource for StaticFontSource {
    fn find(&self, query: &FontQuery) -> Option<FontFace> {
        let matches = |face: &&FontFace| query.matches(&face.family, face.bold, face.italic);
        let exact = query.postscript_name.as_ref().and_then(|name| {
            self.0
                .iter()
                .filter(matches)
                .find(|face| face.postscript_name.eq_ignore_ascii_case(name))
        });
        exact.or_else(|| self.0.iter().find(matches)).cloned()
    }

    fn families(&self) -> Vec<String> {
        let mut families: Vec<_> = self.0.iter().map(|face| face.family.clone()).collect();
        families.sort_unstable();
        families.dedup();
        families
    }
}
