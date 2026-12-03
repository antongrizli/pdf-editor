//! A read-only index of page painting and the exact groups eligible for byte splicing.

use std::ops::Range;

use lopdf::{content::Content, Dictionary, Document, Object, ObjectId};
use serde::Serialize;

use super::page::{sections, Section};
use crate::geometry::PageFrame;
use crate::text::content_stream::{decode_page_streams, operation_spans, page_streams};
use crate::{CoreError, CoreResult, RectPt};

const MAX_OBJECTS: usize = 5_000;
const MAX_STACK: usize = 64;
const MAX_FORM_DEPTH: usize = 8;
const MAX_FORM_BYTES: usize = 16 * 1024 * 1024;
const MAX_FORM_VISITS: usize = 256;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PageObjectKind {
    Image,
    Path,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PageObjectInfo {
    pub id: String,
    pub kind: PageObjectKind,
    pub rect: RectPt,
    pub ours: bool,
    pub editable: bool,
    pub reason: Option<String>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Matrix(pub [f64; 6]);

impl Matrix {
    const IDENTITY: Self = Self([1., 0., 0., 1., 0., 0.]);

    fn parse(values: &[Object]) -> Option<Self> {
        Some(Self(numbers(values)?))
    }

    pub fn point(self, (x, y): (f64, f64)) -> (f64, f64) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }

    /// Composition in drawing order. First map through rhs, then through self.
    pub fn compose(self, rhs: Self) -> Self {
        let [a, b, c, d, e, f] = rhs.0;
        let [p, q, r, s, _, _] = self.0;
        let (x, y) = self.point((e, f));
        Self([
            p * a + r * b,
            q * a + s * b,
            p * c + r * d,
            q * c + s * d,
            x,
            y,
        ])
    }

    pub fn inverse(self) -> Option<Self> {
        let [a, b, c, d, e, f] = self.0;
        let det = a * d - b * c;
        if !det.is_finite() || det == 0.0 {
            return None;
        }
        let result = Self([
            d / det,
            -b / det,
            -c / det,
            a / det,
            (c * f - d * e) / det,
            (b * e - a * f) / det,
        ]);
        result
            .0
            .iter()
            .all(|v| v.is_finite() && v.abs() <= 1.0e12)
            .then_some(result)
    }

    fn scale_bound(self) -> f64 {
        let [a, b, c, d, _, _] = self.0;
        // Largest singular value of the linear part, including shear.
        let (x, y, z) = (a * a + b * b, c * c + d * d, a * c + b * d);
        ((x + y + (x - y).hypot(2.0 * z)) / 2.0).sqrt()
    }

    pub fn image_rect(self, frame: PageFrame) -> Option<RectPt> {
        Bounds::rect(self, [0., 0., 1., 1.]).displayed(frame, 0.0)
    }
}

fn numbers<const N: usize>(values: &[Object]) -> Option<[f64; N]> {
    if values.len() != N {
        return None;
    }
    let mut result = [0.0; N];
    for (out, value) in result.iter_mut().zip(values) {
        *out = match value {
            Object::Integer(value) => *value as f64,
            Object::Real(value) => f64::from(*value),
            _ => return None,
        };
        if !out.is_finite() {
            return None;
        }
    }
    Some(result)
}

#[derive(Clone, Copy)]
struct Bounds([f64; 4]);

impl Bounds {
    fn rect(matrix: Matrix, [x0, y0, x1, y1]: [f64; 4]) -> Self {
        let mut bounds = None;
        for p in [(x0, y0), (x0, y1), (x1, y0), (x1, y1)] {
            Self::add(&mut bounds, matrix.point(p));
        }
        bounds.expect("four points")
    }

    fn add(bounds: &mut Option<Self>, (x, y): (f64, f64)) {
        let [left, bottom, right, top] = bounds.unwrap_or(Self([x, y, x, y])).0;
        *bounds = Some(Self([left.min(x), bottom.min(y), right.max(x), top.max(y)]));
    }

    fn displayed(self, frame: PageFrame, pad: f64) -> Option<RectPt> {
        let [x0, y0, x1, y1] = self.0;
        if !self
            .0
            .iter()
            .all(|value| value.is_finite() && value.abs() < 1.0e8)
            || !(0.0..1.0e8).contains(&pad)
        {
            return None;
        }
        let (ax, ay) = frame.to_displayed_point((x0 - pad) as f32, (y0 - pad) as f32);
        let (bx, by) = frame.to_displayed_point((x1 + pad) as f32, (y1 + pad) as f32);
        let rect = RectPt {
            x: ax.min(bx),
            y: ay.min(by),
            w: (ax - bx).abs().max(0.5),
            h: (ay - by).abs().max(0.5),
        };
        [rect.x, rect.y, rect.w, rect.h]
            .into_iter()
            .all(f32::is_finite)
            .then_some(rect)
    }
}

#[derive(Clone, Copy)]
struct State {
    matrix: Matrix,
    clipped: bool,
    visible: Option<RectPt>,
    opaque: bool,
    stroke_pattern: bool,
    fill_pattern: bool,
    width: f64,
    miter: f64,
    text_mode: i64,
    form: bool,
}

impl Default for State {
    fn default() -> Self {
        Self {
            matrix: Matrix::IDENTITY,
            clipped: false,
            visible: None,
            opaque: false,
            stroke_pattern: false,
            fill_pattern: false,
            width: 1.0,
            miter: 10.0,
            text_mode: 0,
            form: false,
        }
    }
}

#[derive(Default)]
struct Path {
    bounds: Option<Bounds>,
    started: bool,
    valid: bool,
    clip: bool,
}

struct Group {
    state: State,
    start: usize,
    item: Option<usize>,
    pure: bool,
}

pub(super) struct Rewrite {
    pub stream: usize,
    pub group: Range<usize>,
    pub insert_cm: usize,
    pub paint: Range<usize>,
    pub parent: Matrix,
}

pub(super) struct SceneObject {
    pub info: PageObjectInfo,
    pub rewrite: Option<Rewrite>,
    pub matrix: Matrix,
    op: usize,
}

pub(super) struct Scene {
    pub page: ObjectId,
    pub streams: Vec<ObjectId>,
    pub objects: Vec<SceneObject>,
    pub at_capacity: bool,
}

fn refusal(message: &str) -> CoreError {
    CoreError::InvalidRequest(message.into())
}

fn resource_dict(doc: &Document, page: ObjectId) -> Option<&Dictionary> {
    let mut node = doc.get_dictionary(page).ok()?;
    for _ in 0..MAX_STACK {
        if node.has(b"Resources") {
            return node.get_deref(b"Resources", doc).ok()?.as_dict().ok();
        }
        let parent = node.get(b"Parent").ok()?.as_reference().ok()?;
        node = doc.get_dictionary(parent).ok()?;
    }
    None
}

pub(super) fn index(
    doc: &Document,
    page_index: u32,
    revision: u64,
    session: &str,
    frame: PageFrame,
) -> CoreResult<Scene> {
    let page = doc
        .page_iter()
        .nth(page_index as usize)
        .ok_or_else(|| refusal("The snapshot has no matching page"))?;
    let (streams, _) = page_streams(doc, page)?;
    let (bytes, ranges) = decode_page_streams(doc, &streams)?;
    let ours = sections(doc, &streams, frame);
    let mut scan = Scan::new(doc, frame, &ours);
    scan.walk(
        &bytes,
        &ranges,
        resource_dict(doc, page),
        State::default(),
        0,
    )?;
    let mut objects = scan.objects;
    let at_capacity = objects.len() == MAX_OBJECTS;
    let mut seen = std::collections::HashSet::new();
    objects.retain(|item| !item.info.ours || seen.insert(item.info.id.clone()));
    // Keep exact editor-written sections available even when the span lexer stopped on inline data.
    for section in &ours {
        if objects.len() == MAX_OBJECTS {
            break;
        }
        if seen.insert(section.id.clone()) {
            objects.push(SceneObject {
                info: PageObjectInfo {
                    id: section.id.clone(),
                    kind: PageObjectKind::Image,
                    rect: section.rect,
                    ours: true,
                    editable: true,
                    reason: None,
                },
                rewrite: None,
                matrix: Matrix::IDENTITY,
                op: 0,
            });
        }
    }
    for (ordinal, item) in objects
        .iter_mut()
        .enumerate()
        .filter(|(_, item)| !item.info.ours)
    {
        item.info.id = format!("foreign:{session}:{page_index}:{revision}:{ordinal}");
    }
    Ok(Scene {
        page,
        streams,
        at_capacity: at_capacity || objects.len() == MAX_OBJECTS,
        objects,
    })
}

struct Scan<'a> {
    doc: &'a Document,
    frame: PageFrame,
    ours: &'a [Section],
    owned_ids: std::collections::HashMap<&'a [u8], &'a Section>,
    objects: Vec<SceneObject>,
    form_bytes: usize,
    form_visits: usize,
}

impl<'a> Scan<'a> {
    fn new(doc: &'a Document, frame: PageFrame, ours: &'a [Section]) -> Self {
        Self {
            doc,
            frame,
            ours,
            owned_ids: ours
                .iter()
                .map(|section| (section.id.as_bytes(), section))
                .collect(),
            objects: Vec::new(),
            form_bytes: MAX_FORM_BYTES,
            form_visits: MAX_FORM_VISITS,
        }
    }

    fn add(
        &mut self,
        kind: PageObjectKind,
        rect: RectPt,
        state: State,
        op: usize,
        reason: Option<&str>,
    ) {
        if self.objects.len() == MAX_OBJECTS {
            return;
        }
        let rect = match state.visible {
            Some(clip) => match intersect(clip, rect) {
                Some(rect) => rect,
                None => return,
            },
            None => rect,
        };
        let reason = reason.or(if state.form {
            Some("Inside a form")
        } else if state.clipped {
            Some("Clipped")
        } else if state.opaque {
            Some("Uses unsupported graphics state")
        } else {
            None
        });
        self.objects.push(SceneObject {
            info: PageObjectInfo {
                id: String::new(),
                kind,
                rect,
                ours: false,
                editable: false,
                reason: reason.map(str::to_owned),
            },
            rewrite: None,
            matrix: state.matrix,
            op,
        });
    }

    fn walk(
        &mut self,
        bytes: &[u8],
        ranges: &[Range<usize>],
        resources: Option<&Dictionary>,
        mut state: State,
        depth: usize,
    ) -> CoreResult<()> {
        let content = Content::decode_strict(bytes)
            .map_err(|_| refusal("Cannot parse page drawing instructions"))?;
        let spans = if depth == 0 {
            operation_spans(bytes, &content.operations).unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut stack: Vec<Group> = Vec::new();
        let mut path = Path::default();
        let mut text = false;
        let mut text_clip = false;
        let mut marked: Vec<Option<&Section>> = Vec::new();
        let mut invalid = false;

        for (op, instruction) in content.operations.iter().enumerate() {
            let verb = instruction.operator.as_str();
            let args = instruction.operands.as_slice();
            if verb == "q" && args.is_empty() {
                if let Some(group) = stack.last_mut() {
                    group.pure = false;
                }
                if stack.len() == MAX_STACK {
                    invalid = true;
                    break;
                }
                stack.push(Group {
                    state,
                    start: op,
                    item: None,
                    pure: !text && !path.started && !path.clip,
                });
                continue;
            }
            if verb == "Q" && args.is_empty() {
                if let Some(group) = stack.pop() {
                    if group.pure && !path.started && !path.clip && depth == 0 {
                        self.finish_group(
                            group.start,
                            op,
                            group.item,
                            group.state.matrix,
                            &spans,
                            ranges,
                        );
                    }
                    state = group.state;
                } else {
                    invalid = true;
                }
                continue;
            }
            let before = self.objects.len();
            let pure = match verb {
                "cm" => {
                    if let Some(matrix) = Matrix::parse(args) {
                        state.matrix = state.matrix.compose(matrix);
                        true
                    } else {
                        state.opaque = true;
                        false
                    }
                }
                "m" | "l" | "c" | "v" | "y" | "re" | "h" => {
                    path_part(&mut path, state.matrix, verb, args)
                }
                "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" | "n" => {
                    let stroke = matches!(verb, "S" | "s" | "B" | "B*" | "b" | "b*");
                    let fill = !matches!(verb, "S" | "s" | "n");
                    if let Some(bounds) = path.bounds.filter(|_| verb != "n") {
                        let pad = if stroke {
                            (state.width * state.matrix.scale_bound() * state.miter.max(1.42) / 2.0)
                                .max(0.5)
                        } else {
                            0.0
                        };
                        if let Some(rect) = bounds.displayed(self.frame, pad) {
                            let pattern =
                                (stroke && state.stroke_pattern) || (fill && state.fill_pattern);
                            let reason = if path.clip {
                                Some("Defines a clipping path")
                            } else if pattern {
                                Some("Uses a pattern")
                            } else if !path.valid || !args.is_empty() {
                                Some("Unresolved path geometry")
                            } else {
                                None
                            };
                            self.add(
                                PageObjectKind::Path,
                                rect,
                                state,
                                op,
                                reason.or((!marked.is_empty()).then_some("Inside marked content")),
                            );
                        }
                    }
                    if path.clip {
                        state.clipped = true;
                        if let Some(clip) = path
                            .bounds
                            .and_then(|bounds| bounds.displayed(self.frame, 0.0))
                        {
                            state.visible = Some(restrict(state.visible, clip));
                        }
                    }
                    path = Path::default();
                    verb != "n" && args.is_empty() && self.objects.len() == before + 1
                }
                "Do" if !text && !path.started => {
                    self.xobject(
                        resources,
                        State {
                            opaque: state.opaque || !marked.is_empty(),
                            ..state
                        },
                        args,
                        depth,
                        op,
                    );
                    // After inline data the span lexer intentionally stops. Match an exact marker
                    // already recognized by the owned-image reader rather than displaying it twice.
                    match (
                        marked.last().copied().flatten(),
                        args,
                        self.objects.get_mut(before),
                    ) {
                        (Some(section), [Object::Name(name)], Some(object))
                            if depth == 0
                                && spans.get(op).is_none_or(Option::is_none)
                                && section.name.as_bytes() == name
                                && object.info.kind == PageObjectKind::Image
                                && object.info.rect == section.rect =>
                        {
                            object.info.id.clone_from(&section.id);
                            object.info.ours = true;
                            object.info.editable = true;
                            object.info.reason = None;
                        }
                        _ => {}
                    }
                    self.objects.len() == before + 1
                        && self.objects[before].info.reason.as_deref() != Some("Inside a form")
                }
                "BI" => {
                    if let Some(rect) =
                        Bounds::rect(state.matrix, [0., 0., 1., 1.]).displayed(self.frame, 0.0)
                    {
                        self.add(PageObjectKind::Image, rect, state, op, Some("Inline image"));
                    }
                    false
                }
                "W" | "W*" => {
                    path.clip = true;
                    false
                }
                "w" => {
                    state.width = numbers::<1>(args).map_or_else(
                        || {
                            state.opaque = true;
                            1.0
                        },
                        |[n]| n.abs(),
                    );
                    false
                }
                "M" => {
                    state.miter = numbers::<1>(args).map_or_else(
                        || {
                            state.opaque = true;
                            10.0
                        },
                        |[n]| n.abs(),
                    );
                    false
                }
                "J" | "j" | "d" | "ri" | "i" => false,
                "G" | "RG" | "K" => {
                    state.stroke_pattern = false;
                    false
                }
                "g" | "rg" | "k" => {
                    state.fill_pattern = false;
                    false
                }
                "CS" => {
                    state.stroke_pattern = non_device_space(args);
                    false
                }
                "cs" => {
                    state.fill_pattern = non_device_space(args);
                    false
                }
                "SCN" => {
                    state.stroke_pattern |= args.iter().any(|v| v.as_name().is_ok());
                    false
                }
                "scn" => {
                    state.fill_pattern |= args.iter().any(|v| v.as_name().is_ok());
                    false
                }
                "SC" | "sc" => false,
                "BT" => {
                    invalid |= text;
                    text = true;
                    text_clip = false;
                    false
                }
                "ET" => {
                    invalid |= !text;
                    text = false;
                    state.clipped |= text_clip;
                    false
                }
                "Tr" => {
                    state.text_mode = args.first().and_then(|v| v.as_i64().ok()).unwrap_or(7);
                    false
                }
                "Tj" | "TJ" | "'" | "\"" => {
                    text_clip |= state.text_mode >= 4;
                    false
                }
                "Tf" | "Tm" | "Td" | "TD" | "T*" | "TL" | "Ts" | "Tc" | "Tw" | "Tz" => false,
                "BDC" | "BMC" => {
                    if marked.len() == MAX_STACK {
                        invalid = true;
                        break;
                    }
                    let owned = if let [Object::Name(tag), Object::Dictionary(properties)] = args {
                        (tag == b"PdfEditorImage")
                            .then(|| properties.get(b"ID").ok()?.as_str().ok())
                            .flatten()
                            .and_then(|id| self.owned_ids.get(id))
                            .copied()
                    } else {
                        None
                    };
                    marked.push(owned);
                    false
                }
                "EMC" => {
                    invalid |= marked.pop().is_none();
                    false
                }
                "MP" | "DP" | "sh" => false,
                _ => {
                    state.opaque = true;
                    false
                }
            };
            if let Some(group) = stack.last_mut() {
                group.pure &= pure && !text;
                if self.objects.len() > before {
                    group.pure &= self.objects.len() == before + 1 && group.item.is_none();
                    group.item = Some(before);
                } else if self.objects.len() == MAX_OBJECTS
                    && matches!(
                        verb,
                        "Do" | "BI" | "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*"
                    )
                {
                    group.pure = false;
                }
            }
        }
        if depth == 0 {
            let unbalanced =
                invalid || !stack.is_empty() || text || !marked.is_empty() || path.started;
            for object in &mut self.objects {
                if object.info.ours {
                    continue;
                }
                if unbalanced {
                    object.rewrite = None;
                    object.info.editable = false;
                    object.info.reason = Some("Unbalanced page drawing instructions".into());
                } else if object.rewrite.is_none() && object.info.reason.is_none() {
                    object.info.reason =
                        Some("Shares drawing state or has no isolated source span".into());
                }
            }
        }
        Ok(())
    }

    fn finish_group(
        &mut self,
        first: usize,
        last: usize,
        item: Option<usize>,
        parent: Matrix,
        spans: &[Option<Range<usize>>],
        ranges: &[Range<usize>],
    ) {
        let Some(object) = item.and_then(|item| self.objects.get_mut(item)) else {
            return;
        };
        let (Some(start), Some(end), Some(paint)) = (
            spans.get(first).and_then(Option::as_ref),
            spans.get(last).and_then(Option::as_ref),
            spans.get(object.op).and_then(Option::as_ref),
        ) else {
            return;
        };
        let stream = ranges.partition_point(|range| range.end <= start.start);
        let Some(range) = ranges.get(stream).filter(|range| end.end <= range.end) else {
            return;
        };
        let local = |span: &Range<usize>| span.start - range.start..span.end - range.start;
        let group = start.start - range.start..end.end - range.start;
        if object.info.kind == PageObjectKind::Image {
            let insertion = self.ours.partition_point(|section| {
                (section.stream, section.span.start) <= (stream, group.start)
            });
            if let Some(section) = insertion
                .checked_sub(1)
                .and_then(|i| self.ours.get(i))
                .filter(|section| section.stream == stream && group.end <= section.span.end)
            {
                object.info.id.clone_from(&section.id);
                object.info.rect = section.rect;
                object.info.ours = true;
                object.info.editable = true;
                object.info.reason = None;
                return;
            }
        }
        if object.info.reason.is_none()
            && parent.inverse().is_some()
            && object.matrix.inverse().is_some()
        {
            object.info.editable = true;
            object.rewrite = Some(Rewrite {
                stream,
                group,
                insert_cm: start.end - range.start,
                paint: local(paint),
                parent,
            });
        }
    }

    fn xobject(
        &mut self,
        resources: Option<&Dictionary>,
        state: State,
        args: &[Object],
        depth: usize,
        op: usize,
    ) {
        let Some(stream) = resources
            .and_then(|resources| resources.get_deref(b"XObject", self.doc).ok())
            .and_then(|entry| entry.as_dict().ok())
            .and_then(|dict| match args {
                [Object::Name(name)] => dict.get_deref(name, self.doc).ok(),
                _ => None,
            })
            .and_then(|entry| entry.as_stream().ok())
        else {
            return;
        };
        match stream.dict.get(b"Subtype").and_then(Object::as_name) {
            Ok(b"Image") => {
                if let Some(rect) =
                    Bounds::rect(state.matrix, [0., 0., 1., 1.]).displayed(self.frame, 0.0)
                {
                    let stencil = stream.dict.has(b"ImageMask")
                        && !matches!(
                            stream.dict.get_deref(b"ImageMask", self.doc),
                            Ok(Object::Boolean(false))
                        );
                    self.add(
                        PageObjectKind::Image,
                        rect,
                        state,
                        op,
                        stencil.then_some("Uses an image stencil"),
                    );
                }
            }
            Ok(b"Form") => {
                let matrix = stream
                    .dict
                    .get(b"Matrix")
                    .ok()
                    .map(|value| {
                        value
                            .as_array()
                            .ok()
                            .and_then(|values| Matrix::parse(values))
                    })
                    .unwrap_or(Some(Matrix::IDENTITY));
                let Some(matrix) = matrix else { return };
                let mut state = State {
                    matrix: state.matrix.compose(matrix),
                    form: true,
                    ..state
                };
                let fallback = stream
                    .dict
                    .get(b"BBox")
                    .ok()
                    .and_then(|v| v.as_array().ok())
                    .and_then(|v| numbers(v))
                    .and_then(|b| Bounds::rect(state.matrix, b).displayed(self.frame, 0.0));
                if let Some(clip) = fallback {
                    state.visible = Some(restrict(state.visible, clip));
                }
                let before = self.objects.len();
                if depth < MAX_FORM_DEPTH
                    && self.objects.len() < MAX_OBJECTS
                    && self.form_visits > 0
                    && self.form_bytes > 0
                {
                    self.form_visits -= 1;
                    if let Ok(bytes) = stream.get_plain_content_with_limit(self.form_bytes) {
                        self.form_bytes = self.form_bytes.saturating_sub(bytes.len());
                        let resources = stream
                            .dict
                            .get_deref(b"Resources", self.doc)
                            .ok()
                            .and_then(|value| value.as_dict().ok())
                            .or(resources);
                        if self.walk(&bytes, &[], resources, state, depth + 1).is_err() {
                            self.objects.truncate(before);
                        }
                    }
                }
                if before == self.objects.len() {
                    if let Some(rect) = fallback {
                        self.add(PageObjectKind::Path, rect, state, op, Some("Inside a form"));
                    }
                }
            }
            _ => {}
        }
    }
}

fn intersect(a: RectPt, b: RectPt) -> Option<RectPt> {
    let (x, y) = (a.x.max(b.x), a.y.max(b.y));
    let w = (a.x + a.w).min(b.x + b.w) - x;
    let h = (a.y + a.h).min(b.y + b.h) - y;
    (w > 0.0 && h > 0.0).then_some(RectPt { x, y, w, h })
}

fn restrict(previous: Option<RectPt>, clip: RectPt) -> RectPt {
    match previous {
        None => clip,
        Some(previous) => intersect(previous, clip).unwrap_or(RectPt {
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
        }),
    }
}

fn non_device_space(args: &[Object]) -> bool {
    !matches!(args, [Object::Name(name)] if matches!(name.as_slice(), b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK"))
}

fn path_part(path: &mut Path, matrix: Matrix, verb: &str, values: &[Object]) -> bool {
    if !path.started {
        path.valid = matches!(verb, "m" | "re");
        path.started = true;
    }
    let point_count = match verb {
        "h" => 0,
        "m" | "l" => 1,
        "v" | "y" | "re" => 2,
        _ => 3,
    };
    if values.len() != point_count * 2 {
        path.valid = false;
        return false;
    }
    if verb == "re" {
        if let Some([x, y, w, h]) = numbers(values) {
            for p in [(x, y), (x + w, y), (x, y + h), (x + w, y + h)] {
                Bounds::add(&mut path.bounds, matrix.point(p));
            }
        } else {
            path.valid = false;
        }
    } else {
        for pair in values.as_chunks::<2>().0 {
            if let Some([x, y]) = numbers(pair) {
                Bounds::add(&mut path.bounds, matrix.point((x, y)));
            } else {
                path.valid = false;
            }
        }
    }
    path.valid
}
#[cfg(test)]
mod tests {
    use super::*;
    use pdfium_render::prelude::PdfPageRenderRotation;

    fn scan_bytes(doc: &Document, bytes: &[u8]) -> Vec<SceneObject> {
        let frame = PageFrame::for_test(0.0, 0.0, 200.0, 200.0, PdfPageRenderRotation::None);
        let mut scan = Scan::new(doc, frame, &[]);
        let range = 0..bytes.len();
        scan.walk(
            bytes,
            std::slice::from_ref(&range),
            None,
            State::default(),
            0,
        )
        .unwrap();
        scan.objects
    }

    #[test]
    fn index_tracks_nested_transforms_and_keeps_cross_group_paths_read_only() {
        let doc = Document::new();
        let scene = scan_bytes(
            &doc,
            b"q 2 0 0 3 10 20 cm q 4 5 20 10 re f Q Q 0 0 m q 10 10 l S Q",
        );
        assert_eq!(scene.len(), 2);
        assert!(scene[0].info.editable);
        assert_eq!(
            scene[0].info.rect,
            RectPt {
                x: 18.0,
                y: 135.0,
                w: 40.0,
                h: 30.0
            }
        );
        assert!(!scene[1].info.editable);
    }

    #[test]
    fn index_bounds_large_vector_pages() {
        let doc = Document::new();
        let bytes = b"q 10 10 20 20 re f Q\n".repeat(50_000);
        assert_eq!(scan_bytes(&doc, &bytes).len(), MAX_OBJECTS);
    }

    #[test]
    fn unbalanced_content_disables_previously_indexed_edits() {
        let doc = Document::new();
        let scene = scan_bytes(&doc, b"q 20 20 20 20 re f Q q q");
        assert_eq!(scene.len(), 1);
        assert!(!scene[0].info.editable);
        assert!(scene[0].rewrite.is_none());
    }
}
