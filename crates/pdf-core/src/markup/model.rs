use serde::{Deserialize, Serialize};

use crate::RectPt;

/// Text under a drag and one rectangle per line, in displayed page points (top-left origin).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextSelection {
    pub text: String,
    pub rects: Vec<RectPt>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MarkupKind {
    Highlight,
    Underline,
    Strikeout,
}

/// A text-markup annotation to add: `rects` are displayed page points (top-left origin), one per
/// selected line.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MarkupSpec {
    pub kind: MarkupKind,
    pub color: [u8; 3],
    pub rects: Vec<RectPt>,
}

/// An annotation already on a page (one that can be shown and deleted).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AnnotationInfo {
    /// The annotation's PDF object number: stable across Undo and Redo, which restore the same bytes.
    pub id: u32,
    pub subtype: String,
    /// In displayed page points (top-left origin).
    pub rect: RectPt,
    /// Ordered line endpoints in displayed page points.
    pub from_to: Option<ShapeEndpoints>,
    pub color: Option<[u8; 3]>,
    pub contents: String,
    /// Made by this editor (its `/NM` starts with `pdfeditor:`) and of a type it can regenerate: it may be
    /// moved, resized, recoloured and edited. Other annotations can only be selected and deleted.
    pub editable: bool,
    /// Free text only: its font size in points.
    pub font_size: Option<f32>,
    /// Fill colour for a rectangle or ellipse.
    pub fill: Option<[u8; 3]>,
    /// Ink and shapes: line width in points.
    pub line_width: Option<f32>,
}

/// A change to an annotation this editor made. Every field is optional; at least one must be set.
/// Which fields apply depends on the annotation type (`font_size` only to free text, `width` only
/// to ink and shapes); a field that does not apply is refused.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AnnotationPatch {
    /// The new rectangle in displayed page points (a move when the size is unchanged).
    pub rect: Option<RectPt>,
    /// The new ordered line endpoints in displayed page points, in place of a rectangle edit.
    pub from_to: Option<ShapeEndpoints>,
    pub color: Option<[u8; 3]>,
    pub contents: Option<String>,
    pub font_size: Option<f32>,
    pub width: Option<f32>,
    pub fill: Option<[u8; 3]>,
    pub no_fill: Option<bool>,
}

/// A sticky note to add: its icon's top-left corner at `point` (displayed page points, kept on the
/// page), the note text and the icon colour.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteSpec {
    pub point: (f32, f32),
    pub contents: String,
    pub color: [u8; 3],
}

/// A free-text box to add: displayed page points, the text (up to 10 000 characters), its colour and
/// its font size (6-72 pt).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FreeTextSpec {
    pub rect: RectPt,
    pub contents: String,
    pub color: [u8; 3],
    pub font_size: f32,
}

/// A freehand drawing to add: strokes of displayed page points (at most 64 strokes, 5 000 points
/// per stroke, 50 000 in total), the line colour and its width (0.5-20 pt).
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InkSpec {
    pub strokes: Vec<Vec<(f32, f32)>>,
    pub color: [u8; 3],
    pub width: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShapeKind {
    Line,
    Arrow,
    Rectangle,
    Ellipse,
}

pub type ShapeEndpoints = ((f32, f32), (f32, f32));

/// Geometry in displayed page points. An open shape draws from the first endpoint to the second.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShapeSpec {
    pub kind: ShapeKind,
    pub rect: RectPt,
    pub from_to: Option<ShapeEndpoints>,
    pub stroke: [u8; 3],
    pub width: f32,
    pub fill: Option<[u8; 3]>,
}
