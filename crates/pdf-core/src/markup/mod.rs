//! Annotations (design: `docs/superpowers/specs/2026-11-21-annotations-and-forms-design.md`).
//! PDFium only reads text geometry here; annotations are written with `lopdf` and their own
//! appearance streams.

mod appearance;
mod font;
mod freetext;
mod ink;
mod model;
mod note;
mod read;
mod select;
mod update;
mod write;

pub use model::{
    AnnotationInfo, AnnotationPatch, FreeTextSpec, InkSpec, MarkupKind, MarkupSpec, NoteSpec,
    ShapeKind, ShapeSpec, TextSelection,
};

/// Colour used when an annotation has no readable `/C`.
pub(crate) const MARKUP_DEFAULT_COLOR: [u8; 3] = [255, 235, 0];
pub(crate) use font::{clean, AnnotationFont};
pub(crate) use freetext::add_free_text;
pub(crate) use freetext::{parse_default_appearance, wrap};
pub(crate) use ink::add_ink;
pub(crate) use note::add_note;
pub(crate) use note::upright_box;
pub(crate) use read::{decode_text, displayed_rect, list_annotations};
pub(crate) use select::select_text;
pub(crate) use update::update_annotation;
pub(crate) use write::{add_markup, delete_annotation, new_name, refused, union};

pub(crate) mod shape;
pub(crate) use shape::add_shape;
