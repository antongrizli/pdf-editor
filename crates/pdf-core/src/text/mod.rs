//! Read-only extraction and grouping of text runs in displayed page coordinates.

mod background;
pub(crate) mod commit;
pub(crate) mod content_stream;
pub(crate) use content_stream::decimal;
pub(crate) mod embed;
pub(crate) use embed::ResourceSlot;
pub(crate) mod emit;
mod extract;
mod fontres;
mod group;
#[cfg(feature = "test-hooks")]
pub(crate) mod hooks;
mod inpaint;
pub mod layout;
mod model;
pub mod prosemirror;
pub(crate) mod replace;
pub(crate) mod scan_edit;
pub(crate) mod searchable;
pub(crate) mod source_index;
mod source_position;
mod standard_widths;
mod table;
#[cfg(test)]
mod test_support;

pub(crate) use extract::{conversion_blocks, text_blocks, text_tables};
#[cfg(feature = "test-hooks")]
pub use hooks::TextEditFaults;
pub use model::{
    Align, BlockContent, ComplexReason, FontNotice, LayoutPreview, ParaKind, Paragraph, Run,
    RunStyle, TextBlock, TextEditOutcome, TextTable, TextTableCell,
};
