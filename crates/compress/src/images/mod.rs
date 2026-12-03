//! Image eligibility, bounded decoding, resampling and encoding, and the per-pass
//! image rewrite.

pub(crate) mod classify;
pub(crate) mod decode;
pub(crate) mod encode;
mod pass;

pub(crate) use encode::encode_flate;
pub(crate) use pass::{rewrite_images, ImageCache};
