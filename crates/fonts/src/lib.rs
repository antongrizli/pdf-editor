//! Font inspection and static TrueType subsetting for the PDF editor.

mod bundled;
mod face;
mod names;
mod sfnt;

pub use bundled::{bundled, bundled_family, bundled_family_names, bundled_twin, twin_family};
pub use face::{sfnt_covers, FontError, FontFace, Metrics};
pub use names::{classify, css_stack, parse_base_font, FamilyKey, FontClass};
pub use sfnt::{EmbeddingRights, Sfnt};

mod platform;
mod source;
pub use platform::system_source;
pub use source::{FontQuery, NoSystemFonts, StaticFontSource, SystemFontSource};
