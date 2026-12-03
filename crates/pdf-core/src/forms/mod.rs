//! AcroForm reading and filling (design: `docs/superpowers/specs/2026-11-21-annotations-and-forms-design.md`).
//! PDFium only renders and verifies here; values and appearances are written with `lopdf`.

mod appearance;
mod model;
mod read;
mod write;

pub use model::{ChoiceOption, FieldKind, FieldPatch, FieldValue, FormFieldInfo, FormInfo};
pub(crate) use read::{form_info, list_form_fields};
pub(crate) use write::set_field_value;
