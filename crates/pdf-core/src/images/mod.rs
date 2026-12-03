//! Images added to a page as page content (design: `docs/superpowers/specs/2026-11-21-images-and-graphics-design.md`).

mod page;
mod prepare;
mod scene;

pub use page::PageImage;
pub(crate) use page::{list_images, place_image, replace_image, revise_image};
pub(crate) use prepare::prepare_image;
#[allow(unused_imports)] // used by the page module (task 2)
pub(crate) use prepare::PreparedImage;

/// What preparing an image decided; for tests of the embedding rules.
#[doc(hidden)]
#[derive(Debug)]
pub struct PreparedInfo {
    pub width: u32,
    pub height: u32,
    pub passthrough: bool,
    pub filter: Option<String>,
    pub color_space: String,
    pub has_mask: bool,
    pub content_equals_input: bool,
}

/// Prepares `bytes` as [`prepare_image`] does and reports the result.
#[doc(hidden)]
pub fn prepare_image_info(bytes: &[u8]) -> crate::CoreResult<PreparedInfo> {
    let prepared = prepare_image(bytes)?;
    let name = |key: &[u8]| {
        prepared
            .image
            .dict
            .get(key)
            .ok()
            .and_then(|o| o.as_name().ok())
            .map(|n| String::from_utf8_lossy(n).into_owned())
    };
    Ok(PreparedInfo {
        width: prepared.width,
        height: prepared.height,
        passthrough: prepared.passthrough,
        filter: name(b"Filter"),
        color_space: name(b"ColorSpace").unwrap_or_default(),
        has_mask: prepared.mask.is_some(),
        content_equals_input: prepared.image.content == bytes,
    })
}

mod foreign;
pub use foreign::ForeignObjectChange;
pub(crate) use foreign::{
    list_page_objects, list_page_objects_strict, replace_foreign_image, revise_foreign_object,
};
pub use scene::{PageObjectInfo, PageObjectKind};
