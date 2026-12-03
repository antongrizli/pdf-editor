//! Signature stamps (signing spec, stage 1): a PNG drawn onto a page as an image XObject, as one
//! undoable edit through the text box's commit path. The image is upright in the displayed page
//! and fills the requested rectangle; its alpha becomes an `/SMask`.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::ops::Range;

use image::{ImageFormat, ImageReader, RgbaImage};
use lopdf::{dictionary, Document, Object, ObjectId, Stream};
use pdfium_render::prelude::*;

use crate::document::OpenDoc;
use crate::edit::record_edit;
use crate::geometry::PageFrame;
use crate::signature_lib::{MAX_INPUT_BYTES, MAX_MEGAPIXELS, MAX_WIDTH_PX};
use crate::text::commit::{check_integrity, check_revision_page, commit_drawing};
use crate::text::content_stream::{apply_patches, page_streams, StreamPatch};
use crate::text::replace::verify_drawing_appearance;
use crate::text::source_index::index_page;
use crate::text::ResourceSlot;
use crate::{CoreError, CoreResult, RectPt};

/// The longest side an image keeps in the PDF; larger ones are downscaled first. Library
/// signatures are at most this wide already, so they go in unchanged.
const MAX_SIDE_PX: u32 = MAX_WIDTH_PX;

fn refused(message: &str) -> CoreError {
    CoreError::InvalidRequest(message.into())
}

/// Draws `png` on `page` filling `rect` (displayed points, top-left origin). A revision other
/// than the document's is [`CoreError::Stale`]; an empty, corrupt, non-PNG or oversized image or
/// a rectangle not on the page is refused. Every refusal leaves the document as it was.
pub(crate) fn place_signature(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    rect: RectPt,
    revision: u64,
    png: &[u8],
) -> CoreResult<()> {
    check_revision_page(open, page, revision)?;
    let image = decode_png(png)?;
    let frame = {
        let original = open
            .doc
            .pages()
            .get(page as PdfPageIndex)
            .map_err(|error| CoreError::Pdfium(format!("{error:?}")))?;
        PageFrame::of(&original)?
    };
    check_rect(frame, rect)?;
    let marker = stamp_marker(
        &open.stamp_session,
        revision.checked_add(1).ok_or(CoreError::Stale)?,
    );
    commit_drawing(pdfium, open, page, revision, rect, |doc, page_id| {
        let slot = ResourceSlot::plan(doc, page_id, "XObject", "Sig")?;
        if doc.max_id > u32::MAX - 2 {
            return Err(refused("Cannot allocate PDF image objects"));
        }
        let (mut xobject, smask) = image_streams(&image)?;
        if let Some(smask) = smask {
            let smask = doc.add_object(smask);
            xobject.dict.set("SMask", smask);
        }
        let xobject = doc.add_object(xobject);
        let name = slot.register(doc, xobject);
        Ok(stamp_content(&marker, frame.rect_matrix(rect), &name))
    })
}

fn stamp_marker(session: &str, stamp: u64) -> String {
    format!("/PdfEditorSignature <</Session /S{session} /id {stamp}>> BDC\n")
}

#[derive(serde::Serialize)]
pub struct StampPosition {
    pub id: u64,
    pub page: u32,
    pub rect: RectPt,
    pub rotation: i32,
}

struct Section {
    stream: usize,
    span: Range<usize>,
    rect: RectPt,
    name: String,
    matrix: [f32; 6],
    rotation: i32,
}

fn parse_section(
    lines: &[&[u8]],
    frame: PageFrame,
    stream: usize,
    span: Range<usize>,
) -> Option<Section> {
    let [drawing, b"EMC", ..] = lines else {
        return None;
    };
    let (matrix, name) = std::str::from_utf8(drawing)
        .ok()?
        .strip_prefix("q ")?
        .strip_suffix(" Do Q")?
        .split_once(" cm /")?;
    if !name.starts_with("Sig") || !name.bytes().all(|byte| byte.is_ascii_alphanumeric()) {
        return None;
    }
    let matrix: [f32; 6] = matrix
        .split_ascii_whitespace()
        .map(str::parse)
        .collect::<Result<Vec<_>, _>>()
        .ok()?
        .try_into()
        .ok()?;
    let [a, b, c, d, e, f] = matrix;
    let (x1, y1) = frame.to_displayed_point(e, f);
    let (x2, y2) = frame.to_displayed_point(e + a + c, f + b + d);
    let rect = RectPt {
        x: x1.min(x2),
        y: y1.min(y2),
        w: (x1 - x2).abs(),
        h: (y1 - y2).abs(),
    };
    check_rect(frame, rect).ok()?;
    let (right_x, right_y) = frame.to_displayed_point(e + a, f + b);
    let dx = right_x - x1;
    let dy = right_y - y1;
    let rotation = if dx.abs() > dy.abs() {
        if dx < 0.0 {
            180
        } else {
            0
        }
    } else if dy < 0.0 {
        -90
    } else {
        90
    };
    Some(Section {
        stream,
        span,
        rect,
        name: name.to_owned(),
        matrix,
        rotation,
    })
}

fn sections(
    doc: &Document,
    streams: &[ObjectId],
    frame: PageFrame,
    session: &str,
) -> BTreeMap<u64, Option<Section>> {
    let prefix = format!("/PdfEditorSignature <</Session /S{session} /id ");
    let mut sections = BTreeMap::new();
    for (stream, id) in streams.iter().enumerate() {
        let Ok(bytes) = doc
            .get_object(*id)
            .and_then(Object::as_stream)
            .and_then(|stream| stream.get_plain_content_with_limit(16 * 1024 * 1024))
        else {
            continue;
        };
        let mut start = 0;
        let mut lines = bytes.split(|&byte| byte == b'\n');
        while let Some(line) = lines.next() {
            let line_start = start;
            start += line.len() + 1;
            let Some(stamp) = line
                .strip_prefix(prefix.as_bytes())
                .and_then(|line| line.strip_suffix(b">> BDC"))
                .and_then(|id| std::str::from_utf8(id).ok())
                .and_then(|id| id.parse().ok())
            else {
                continue;
            };
            let trailing: Vec<_> = lines.clone().take(3).collect();
            let [draw, end, _] = trailing.as_slice() else {
                continue;
            };
            let span = line_start..start + draw.len() + end.len() + 2;
            if let Some(section) = parse_section(&trailing, frame, stream, span) {
                sections
                    .entry(stamp)
                    .and_modify(|entry| *entry = None)
                    .or_insert(Some(section));
            }
        }
    }
    sections
}

/// Finds session stamps near the current page, including those restored by Undo or Redo.
pub(crate) fn positions(
    open: &mut OpenDoc,
    revision: u64,
    current: u32,
) -> CoreResult<Vec<StampPosition>> {
    check_revision_page(open, current, revision)?;
    open.source()?;
    let cache = open
        .source_cache
        .as_ref()
        .expect("source() filled the cache");
    let mut positions = Vec::new();
    for page in current.saturating_sub(1)
        ..=current
            .saturating_add(1)
            .min(open.doc.pages().len() as u32 - 1)
    {
        let original = open
            .doc
            .pages()
            .get(page as PdfPageIndex)
            .map_err(|error| CoreError::Pdfium(format!("{error:?}")))?;
        let frame = PageFrame::of(&original)?;
        let Some(page_id) = cache.doc.page_iter().nth(page as usize) else {
            continue;
        };
        let Ok((streams, _)) = page_streams(&cache.doc, page_id) else {
            continue;
        };
        positions.extend(
            sections(&cache.doc, &streams, frame, &open.stamp_session)
                .into_iter()
                .filter_map(|(id, section)| {
                    section.map(|section| StampPosition {
                        id,
                        page,
                        rect: section.rect,
                        rotation: section.rotation,
                    })
                }),
        );
    }
    Ok(positions)
}

fn stamp_content(marker: &str, matrix: [f32; 6], name: &[u8]) -> Vec<u8> {
    let matrix = matrix
        .map(|value| crate::text::decimal(f64::from(value)))
        .join(" ");
    let mut content = format!("{marker}q {matrix} cm /").into_bytes();
    content.extend_from_slice(name);
    content.extend_from_slice(b" Do Q\nEMC\n");
    content
}

/// Replaces only the marked image instruction created by placement in this session.
pub(crate) fn revise_signature(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
    stamp: u64,
    rect: Option<RectPt>,
) -> CoreResult<()> {
    check_revision_page(open, page, revision)?;
    open.source()?;
    let cache = open
        .source_cache
        .as_ref()
        .expect("source() filled the cache");
    let original = open
        .doc
        .pages()
        .get(page as PdfPageIndex)
        .map_err(|error| CoreError::Pdfium(format!("{error:?}")))?;
    let frame = PageFrame::of(&original)?;
    if let Some(rect) = rect {
        check_rect(frame, rect)?;
    }
    let source = index_page(&cache.doc, page)?;
    let missing = || refused("The signature is no longer editable on this page.");
    let marker = stamp_marker(&open.stamp_session, stamp);
    let section = sections(&cache.doc, &source.streams, frame, &open.stamp_session)
        .remove(&stamp)
        .flatten()
        .ok_or_else(missing)?;
    let old = section.rect;
    let patch = StreamPatch {
        stream: section.stream,
        span: section.span,
        bytes: rect.map_or_else(Vec::new, |rect| {
            let transform = |x, y| {
                let (x, y) = frame.to_displayed_point(x, y);
                frame.to_user_point(
                    rect.x + (x - old.x) * rect.w / old.w,
                    rect.y + (y - old.y) * rect.h / old.h,
                )
            };
            let [a, b, c, d, e, f] = section.matrix;
            let (x, y) = transform(e, f);
            let (rx, ry) = transform(e + a, f + b);
            let (ux, uy) = transform(e + c, f + d);
            stamp_content(
                &marker,
                [rx - x, ry - y, ux - x, uy - y, x, y],
                section.name.as_bytes(),
            )
        }),
    };
    let mut doc = cache.doc.clone();
    apply_patches(&mut doc, &source, &[patch], None)?;
    check_integrity(&cache.doc, &doc, page)?;
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes)
        .map_err(|error| CoreError::Io(error.to_string()))?;
    let candidate = open.reload(pdfium, bytes)?;
    {
        let updated = candidate
            .pages()
            .get(page as PdfPageIndex)
            .map_err(|error| CoreError::Pdfium(format!("{error:?}")))?;
        if updated.objects().len() + usize::from(rect.is_none()) != original.objects().len() {
            return Err(missing());
        }
        verify_drawing_appearance(&original, &updated, &[old], rect.as_slice())?;
    }
    drop(original);
    let before = open.source_cache.take().expect("still cached").bytes;
    open.doc = candidate;
    record_edit(open, before);
    Ok(())
}

/// On the page (half a point of tolerance) and at least a point each way.
pub(crate) fn check_rect(frame: PageFrame, rect: RectPt) -> CoreResult<()> {
    let RectPt { x, y, w, h } = rect;
    if ![x, y, w, h].into_iter().all(f32::is_finite)
        || w < 1.0
        || h < 1.0
        || x < -0.5
        || y < -0.5
        || x + w > frame.displayed_width() + 0.5
        || y + h > frame.displayed_height() + 0.5
    {
        return Err(refused("the signature is outside the page"));
    }
    Ok(())
}

/// The PNG's pixels, refused over 25 MB or (from the header, before decoding) over 40
/// megapixels, and downscaled so neither side is over [`MAX_SIDE_PX`].
pub(crate) fn decode_png(png: &[u8]) -> CoreResult<RgbaImage> {
    // Messages never quote the decoder's error: it could echo bytes of the image.
    if png.is_empty() {
        return Err(refused("the signature image is empty"));
    }
    if png.len() > MAX_INPUT_BYTES {
        return Err(refused("the image is larger than 25 MB"));
    }
    let unreadable = |_| refused("the signature image could not be read");
    let reader = ImageReader::new(Cursor::new(png))
        .with_guessed_format()
        .map_err(unreadable)?;
    if reader.format() != Some(ImageFormat::Png) {
        return Err(refused("the signature image is not a PNG file"));
    }
    let (width, height) = reader
        .into_dimensions()
        .map_err(|_| refused("the signature image could not be read"))?;
    if u64::from(width) * u64::from(height) > MAX_MEGAPIXELS * 1_000_000 {
        return Err(refused("the image is larger than 40 megapixels"));
    }
    let mut reader = ImageReader::new(Cursor::new(png));
    reader.set_format(ImageFormat::Png);
    let decoded = reader
        .decode()
        .map_err(|_| refused("the signature image could not be read"))?;
    let rgba = decoded.to_rgba8();
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 {
        return Err(refused("the signature image is empty"));
    }
    let longest = width.max(height);
    if longest <= MAX_SIDE_PX {
        return Ok(rgba);
    }
    let scale =
        |side: u32| ((u64::from(side) * u64::from(MAX_SIDE_PX)) / u64::from(longest)).max(1) as u32;
    Ok(image::imageops::resize(
        &rgba,
        scale(width),
        scale(height),
        image::imageops::FilterType::Lanczos3,
    ))
}

/// The FlateDecode DeviceRGB image and, when any pixel is not opaque, its DeviceGray soft mask.
pub(crate) fn image_streams(image: &RgbaImage) -> CoreResult<(Stream, Option<Stream>)> {
    let (width, height) = image.dimensions();
    let pixels = image.pixels();
    let mut rgb = Vec::with_capacity(pixels.len() * 3);
    let mut alpha = Vec::with_capacity(pixels.len());
    for pixel in pixels {
        rgb.extend_from_slice(&pixel.0[..3]);
        alpha.push(pixel.0[3]);
    }
    let compress_error = |_| refused("Cannot compress the signature image");
    let dict = |color_space: &str| {
        dictionary! {
            "Type" => "XObject",
            "Subtype" => "Image",
            "Width" => i64::from(width),
            "Height" => i64::from(height),
            "ColorSpace" => color_space.to_owned(),
            "BitsPerComponent" => 8,
        }
    };
    let mut xobject = Stream::new(dict("DeviceRGB"), rgb);
    xobject.compress().map_err(compress_error)?;
    let smask = if alpha.iter().all(|&a| a == u8::MAX) {
        None
    } else {
        let mut smask = Stream::new(dict("DeviceGray"), alpha);
        smask.compress().map_err(compress_error)?;
        Some(smask)
    };
    Ok((xobject, smask))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::new();
        RgbaImage::from_pixel(width, height, image::Rgba([10, 20, 30, 255]))
            .write_to(&mut Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    #[test]
    fn decode_keeps_small_images_and_shrinks_the_longest_side() {
        assert_eq!(decode_png(&png(300, 100)).unwrap().dimensions(), (300, 100));
        assert_eq!(
            decode_png(&png(2400, 600)).unwrap().dimensions(),
            (1200, 300)
        );
        assert_eq!(
            decode_png(&png(100, 2400)).unwrap().dimensions(),
            (50, 1200)
        );
    }

    #[test]
    fn image_streams_add_a_soft_mask_only_for_transparency() {
        let opaque = RgbaImage::from_pixel(4, 2, image::Rgba([1, 2, 3, 255]));
        let (xobject, smask) = image_streams(&opaque).unwrap();
        assert!(smask.is_none());
        assert_eq!(xobject.dict.get(b"Width").unwrap().as_i64().unwrap(), 4);
        assert_eq!(xobject.decompressed_content().unwrap(), [1, 2, 3].repeat(8));
        let mut clear = opaque.clone();
        clear.put_pixel(0, 0, image::Rgba([1, 2, 3, 0]));
        let (_, smask) = image_streams(&clear).unwrap();
        let smask = smask.unwrap();
        assert_eq!(
            smask.dict.get(b"ColorSpace").unwrap().as_name().unwrap(),
            b"DeviceGray"
        );
        let mut expected = vec![255; 8];
        expected[0] = 0;
        assert_eq!(smask.decompressed_content().unwrap(), expected);
    }
}
