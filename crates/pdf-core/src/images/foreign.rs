//! Editing one safely isolated occurrence of a foreign page object.

use std::fmt::Write;

use lopdf::{Document, ObjectId};
use pdfium_render::prelude::Pdfium;
use serde::Deserialize;

use super::page::{drawing_source, list_images, page_frame, verify_rewrite};
use super::scene::{index, Matrix, PageObjectInfo, PageObjectKind, Rewrite, SceneObject};
use super::{prepare_image, PreparedImage};
use crate::document::OpenDoc;
use crate::geometry::PageFrame;
use crate::text::commit::check_revision_page;
use crate::text::content_stream::{apply_patches, StreamPatch};
use crate::text::ResourceSlot;
use crate::{CoreError, CoreResult, RectPt};

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ForeignObjectChange {
    Move { dx: f32, dy: f32 },
    ResizeImage { rect: RectPt },
    Delete,
}

fn refused(message: &str) -> CoreError {
    CoreError::InvalidRequest(message.into())
}

pub(crate) fn list_page_objects(
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
) -> CoreResult<Vec<PageObjectInfo>> {
    match page_objects(open, page, revision, false) {
        Ok(objects) => Ok(objects),
        Err(_) => Ok(list_images(open, page, revision)?
            .into_iter()
            .map(|image| PageObjectInfo {
                id: image.id,
                kind: PageObjectKind::Image,
                rect: image.rect,
                ours: true,
                editable: true,
                reason: None,
            })
            .collect()),
    }
}

/// Use when the caller must account for every object before changing page pixels.
pub(crate) fn list_page_objects_strict(
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
) -> CoreResult<Vec<PageObjectInfo>> {
    page_objects(open, page, revision, true)
}

fn page_objects(
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
    strict: bool,
) -> CoreResult<Vec<PageObjectInfo>> {
    check_revision_page(open, page, revision)?;
    open.source()?;
    let frame = page_frame(open, page)?;
    let doc = &open
        .source_cache
        .as_ref()
        .expect("source() filled the cache")
        .doc;
    let scene = index(doc, page, revision, &open.stamp_session, frame)?;
    if strict && scene.at_capacity {
        return Err(refused(
            "This page has too many objects to edit its scan safely.",
        ));
    }
    Ok(scene
        .objects
        .into_iter()
        .map(|object| object.info)
        .collect())
}

pub(crate) fn revise_foreign_object(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
    id: &str,
    change: ForeignObjectChange,
) -> CoreResult<()> {
    rewrite(
        pdfium,
        open,
        page,
        revision,
        id,
        |_, _, item, span, frame| {
            let old = item.info.rect;
            if change == ForeignObjectChange::Delete {
                return Ok((
                    vec![StreamPatch {
                        stream: span.stream,
                        span: span.group.clone(),
                        bytes: b"\n".to_vec(),
                    }],
                    None,
                ));
            }
            let rect = match change {
                ForeignObjectChange::Move { dx, dy } => RectPt {
                    x: old.x + dx,
                    y: old.y + dy,
                    ..old
                },
                ForeignObjectChange::ResizeImage { rect }
                    if item.info.kind == PageObjectKind::Image =>
                {
                    rect
                }
                _ => return Err(refused("Only images can be resized")),
            };
            check_target(frame, rect)?;
            Ok((vec![transform_patch(span, frame, old, rect)?], Some(rect)))
        },
    )
}

pub(crate) fn replace_foreign_image(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
    id: &str,
    bytes: &[u8],
) -> CoreResult<()> {
    check_revision_page(open, page, revision)?;
    let prepared = prepare_image(bytes)?;
    rewrite(
        pdfium,
        open,
        page,
        revision,
        id,
        |doc, page_id, item, span, frame| {
            if item.info.kind != PageObjectKind::Image {
                return Err(refused("Only images can be replaced"));
            }
            let old = item.info.rect;
            let (matrix, rect) = replacement_matrix(frame, item.matrix, old, &prepared)?;
            let inverse = item
                .matrix
                .inverse()
                .ok_or_else(|| refused("The image transformation is singular"))?;
            let name = register_image(doc, page_id, prepared)?;
            let paint = StreamPatch {
                stream: span.stream,
                span: span.paint.clone(),
                bytes: format!("/{} Do", String::from_utf8_lossy(&name)).into_bytes(),
            };
            Ok((
                vec![
                    matrix_patch(span, matrix.compose(inverse), frame, old)?,
                    paint,
                ],
                Some(rect),
            ))
        },
    )
}

fn register_image(
    doc: &mut Document,
    page: ObjectId,
    prepared: PreparedImage,
) -> CoreResult<Vec<u8>> {
    let slot = ResourceSlot::plan(doc, page, "XObject", "Img")?;
    if doc.max_id > u32::MAX - 3 {
        return Err(refused("Cannot allocate PDF image objects"));
    }
    let mut image = prepared.image;
    if let Some(mask) = prepared.mask {
        image.dict.set("SMask", doc.add_object(mask));
    }
    let image = doc.add_object(image);
    Ok(slot.register(doc, image))
}

type Patches = (Vec<StreamPatch>, Option<RectPt>);

fn rewrite(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
    id: &str,
    build: impl FnOnce(
        &mut Document,
        ObjectId,
        &SceneObject,
        &Rewrite,
        PageFrame,
    ) -> CoreResult<Patches>,
) -> CoreResult<()> {
    check_revision_page(open, page, revision)?;
    open.source()?;
    let frame = page_frame(open, page)?;
    let before = &open
        .source_cache
        .as_ref()
        .expect("source() filled the cache")
        .doc;
    let scene = index(before, page, revision, &open.stamp_session, frame)?;
    let item = scene
        .objects
        .iter()
        .find(|item| item.info.id == id)
        .ok_or_else(|| refused("That object is no longer on this page"))?;
    let span = item.rewrite.as_ref().ok_or_else(|| {
        refused(
            item.info
                .reason
                .as_deref()
                .unwrap_or("That object is not a foreign drawing"),
        )
    })?;
    let mut doc = before.clone();
    let (patches, new_rect) = build(&mut doc, scene.page, item, span, frame)?;
    let source = drawing_source(scene.page, scene.streams);
    apply_patches(&mut doc, &source, &patches, None)?;
    verify_rewrite(pdfium, open, page, doc, item.info.rect, new_rect)
}

fn replacement_matrix(
    frame: PageFrame,
    original: Matrix,
    old: RectPt,
    prepared: &PreparedImage,
) -> CoreResult<(Matrix, RectPt)> {
    let [a, b, c, d, _, _] = original.0;
    // Keep both source axes, including reflection and shear. Give their lengths the new aspect.
    let ratio = a.hypot(b) * f64::from(prepared.height) / (c.hypot(d) * f64::from(prepared.width));
    let axes = Matrix([a, b, c * ratio, d * ratio, 0.0, 0.0]);
    let bad = || refused("The new image dimensions cannot fit this transformation");
    let bounds = axes.image_rect(frame).ok_or_else(bad)?;
    let width = frame.displayed_width();
    let height = frame.displayed_height();
    let scale = f64::from(
        (old.w / bounds.w)
            .min(width / bounds.w)
            .min(height / bounds.h),
    );
    let (a, b, c, d) = (a * scale, b * scale, c * ratio * scale, d * ratio * scale);
    let (w, h) = (bounds.w * scale as f32, bounds.h * scale as f32);
    let (cx, cy) = (
        (old.x + old.w / 2.0).clamp(w / 2.0, (width - w / 2.0).max(w / 2.0)),
        (old.y + old.h / 2.0).clamp(h / 2.0, (height - h / 2.0).max(h / 2.0)),
    );
    let (x, y) = frame.to_user_point(cx, cy);
    let matrix = Matrix([
        a,
        b,
        c,
        d,
        f64::from(x) - (a + c) / 2.0,
        f64::from(y) - (b + d) / 2.0,
    ]);
    let rect = matrix.image_rect(frame).ok_or_else(bad)?;
    check_target(frame, rect)?;
    Ok((matrix, rect))
}

fn transform_patch(
    span: &Rewrite,
    frame: PageFrame,
    old: RectPt,
    new: RectPt,
) -> CoreResult<StreamPatch> {
    let (x, y) = frame.to_user_point(0.0, 0.0);
    let (xx, xy) = frame.to_user_point(1.0, 0.0);
    let (yx, yy) = frame.to_user_point(0.0, 1.0);
    let display_to_user = Matrix([
        f64::from(xx - x),
        f64::from(xy - y),
        f64::from(yx - x),
        f64::from(yy - y),
        f64::from(x),
        f64::from(y),
    ]);
    let sx = f64::from(new.w) / f64::from(old.w);
    let sy = f64::from(new.h) / f64::from(old.h);
    let resize = Matrix([
        sx,
        0.,
        0.,
        sy,
        f64::from(new.x) - sx * f64::from(old.x),
        f64::from(new.y) - sy * f64::from(old.y),
    ]);
    let inverse = display_to_user
        .inverse()
        .ok_or_else(|| refused("The page transformation is singular"))?;
    matrix_patch(
        span,
        display_to_user.compose(resize).compose(inverse),
        frame,
        old,
    )
}

fn matrix_patch(
    span: &Rewrite,
    page: Matrix,
    frame: PageFrame,
    old: RectPt,
) -> CoreResult<StreamPatch> {
    let inverse = span
        .parent
        .inverse()
        .ok_or_else(|| refused("The enclosing transformation is singular"))?;
    let local = inverse.compose(page).compose(span.parent);
    if local.inverse().is_none() {
        return Err(refused("The requested transformation is not usable"));
    }
    // PDF readers use single-precision numbers for graphics matrices. Verify that the
    // conjugated transform still maps the old bounds accurately after conversion.
    let rounded = Matrix(local.0.map(|value| f64::from(value as f32)));
    let mapped = span.parent.compose(rounded).compose(inverse);
    for point in [
        (old.x, old.y),
        (old.x + old.w, old.y),
        (old.x, old.y + old.h),
        (old.x + old.w, old.y + old.h),
    ] {
        let (x, y) = frame.to_user_point(point.0, point.1);
        let point = (f64::from(x), f64::from(y));
        let (ax, ay) = page.point(point);
        let (bx, by) = mapped.point(point);
        if !(0.0..=0.02).contains(&(ax - bx).hypot(ay - by)) {
            return Err(refused(
                "The drawing transformation would lose too much precision",
            ));
        }
    }
    let mut bytes = String::new();
    for value in rounded.0 {
        // Display emits plain decimals, including for very small translations.
        write!(bytes, " {}", value as f32).unwrap();
    }
    bytes.push_str(" cm\n");
    Ok(StreamPatch {
        stream: span.stream,
        span: span.insert_cm..span.insert_cm,
        bytes: bytes.into_bytes(),
    })
}

fn check_target(frame: PageFrame, rect: RectPt) -> CoreResult<()> {
    let RectPt { x, y, w, h } = rect;
    if [x, y, w, h].into_iter().all(f32::is_finite)
        && w > 0.0
        && h > 0.0
        && x >= -0.5
        && y >= -0.5
        && x + w <= frame.displayed_width() + 0.5
        && y + h <= frame.displayed_height() + 0.5
    {
        Ok(())
    } else {
        Err(refused("The target drawing bounds are outside the page"))
    }
}
