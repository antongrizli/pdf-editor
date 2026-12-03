use serde::Serialize;

use crate::{DocInfo, RectPt};

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextBlock {
    pub id: u32,
    pub page: u32,
    pub revision: u64,
    pub rect: RectPt,
    pub confidence: f32,
    pub editable: bool,
    pub reasons: Vec<ComplexReason>,
    pub content: BlockContent,
    pub line_height_pt: f32,
    /// The text box an unmapped or OCR block can be replaced with.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replace_rect: Option<RectPt>,
    /// Scan pixels covered with white when this OCR block is replaced.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scan_patch: Option<RectPt>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BlockContent {
    pub paragraphs: Vec<Paragraph>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Paragraph {
    pub align: Align,
    pub kind: ParaKind,
    /// List nesting level, 0 for the outermost list and for every non-list paragraph.
    pub indent: u8,
    pub runs: Vec<Run>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Align {
    Left,
    Center,
    Right,
    Justify,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum ParaKind {
    Plain,
    Heading { level: u8 },
    Bullet,
    Ordered { number: u32 },
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Run {
    pub text: String,
    pub style: RunStyle,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunStyle {
    pub family: String,
    pub css_family: String,
    pub size_pt: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub color: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ComplexReason {
    Rotated,
    Skewed,
    Type3Font,
    InFormXObject,
    InvisibleText,
    Clipped,
    Covered,
    ColumnGaps,
    TableLike,
    NonFillRender,
    /// Text the source index cannot tie to exactly one supported source instruction.
    SourceUnmapped,
    /// The same text is drawn more than once at this place (overprinted or fake-bold copies),
    /// so replacing one copy would leave the others visible.
    DuplicatedText,
}

/// Says the text was set in another family than the one it asked for (spec §7.5.4).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FontNotice {
    pub requested: String,
    pub substitute: String,
    pub message: String,
}

/// The result of committing a text block edit: the document as it now is, and a notice for
/// each style whose text was set in another family than it asked for.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextEditOutcome {
    pub info: DocInfo,
    pub notices: Vec<FontNotice>,
}

/// The geometry and notices for an uncommitted text edit.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LayoutPreview {
    pub rect: RectPt,
    pub overlaps: Vec<RectPt>,
    pub exceeds_page: bool,
    /// The laid-out text runs below the user's frame (always false without a frame).
    pub overflows_frame: bool,
    pub notices: Vec<FontNotice>,
}

/// A grid of text cells found on a page. Each cell is an ordinary one-line text block.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextTable {
    pub id: u32,
    pub page: u32,
    pub revision: u64,
    pub rect: RectPt,
    pub rows: u32,
    pub cols: u32,
    /// In row-major order.
    pub cells: Vec<TextTableCell>,
    /// Ruled slots with no text block, used for drawing guides.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub empty_cell_rects: Vec<RectPt>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextTableCell {
    pub row: u32,
    pub col: u32,
    /// The cell's text block id on the same page and revision.
    pub block: u32,
    /// The room the cell has: from its own left edge to just before the next column.
    pub rect: RectPt,
}
