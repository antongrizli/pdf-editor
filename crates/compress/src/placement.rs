//! Displayed image sizes, found by walking page content (R3, R4, R9).
//!
//! Every decode here is strict: a content stream that is not plain or
//! well-formed Flate, or that does not parse to its very end, is *unparsed*.
//! lopdf's lenient decoders would silently drop the tail of such a stream, and
//! a missed `Do` would under-estimate an image's displayed size and make us blur
//! it. Instead, every image reachable from an unparsed stream's resources is
//! excluded from `sizes` altogether (it is then left alone as unplaced).
//!
//! Notes: `Content::decode_strict` leaves quirky-but-renderable streams unplaced
//! (their images are simply not resampled). `inline_images` counts per distinct
//! content stream (a shared form or page content is counted once).

use crate::lossless::{eligible, strict_inflate};
use crate::Limits;
use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Object, ObjectId};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

/// Total content operations walked across the document (hostile-input bound).
const MAX_OPS: u64 = 50_000_000;
/// Total form visits across the document.
const MAX_FORM_VISITS: u32 = 100_000;
/// Bound for walking `/Parent` chains and reference chains.
const MAX_CHAIN: usize = 64;
/// Decoded bytes allowed for one content stream (or one page's concatenation).
const MAX_CONTENT_BYTES: usize = 16 << 20;
// `Limits::max_retained_ops` (default 4M; each op costs ~80 bytes) bounds the parsed
// operations retained at once, across cached forms and the pages being walked. A stream
// is parsed only if `len / 2` (a valid upper bound on its operation count: the shortest
// op is one operator byte plus one separator byte) fits in what is left, so nothing is
// allocated before the check.

pub(crate) struct Placements {
    /// Largest displayed (width, height) in inches per axis over all placements.
    pub sizes: HashMap<ObjectId, (f32, f32)>,
    pub inline_images: u32,
    unparsed_streams: u32,
}

impl Placements {
    /// Content streams that could not be parsed (their images are left unplaced).
    #[cfg_attr(
        not(feature = "test-fixtures"),
        expect(dead_code, reason = "read only by the test hooks")
    )]
    pub(crate) fn unparsed_streams(&self) -> u32 {
        self.unparsed_streams
    }
}

#[derive(Clone, Copy)]
struct Matrix([f64; 6]);

impl Matrix {
    const IDENTITY: Matrix = Matrix([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    /// `self × other` in PDF row-vector convention (apply `self` first).
    fn then(self, o: Matrix) -> Matrix {
        let [a1, b1, c1, d1, e1, f1] = self.0;
        let [a2, b2, c2, d2, e2, f2] = o.0;
        Matrix([
            a1 * a2 + b1 * c2,
            a1 * b2 + b1 * d2,
            c1 * a2 + d1 * c2,
            c1 * b2 + d1 * d2,
            e1 * a2 + f1 * c2 + e2,
            e1 * b2 + f1 * d2 + f2,
        ])
    }

    fn finite(&self) -> bool {
        self.0.iter().all(|v| v.is_finite())
    }
}

fn number(o: &Object) -> Option<f64> {
    match o {
        Object::Integer(i) => Some(*i as f64),
        Object::Real(r) => Some(f64::from(*r)),
        _ => None,
    }
}

fn matrix_from(operands: &[Object]) -> Option<Matrix> {
    if operands.len() != 6 {
        return None;
    }
    let mut m = [0.0; 6];
    for (slot, o) in m.iter_mut().zip(operands) {
        *slot = number(o)?;
    }
    let m = Matrix(m);
    m.finite().then_some(m)
}

type Ops = Rc<Vec<Operation>>;

struct Walker<'a> {
    doc: &'a Document,
    limits: &'a Limits,
    sizes: HashMap<ObjectId, (f32, f32)>,
    poisoned: HashSet<ObjectId>,
    inline_images: u32,
    unparsed: u32,
    /// Decoded form streams (`None` = unparsed), so a form is decoded and counted once.
    forms: HashMap<ObjectId, Option<Ops>>,
    /// Parsed page contents keyed by their content-stream ids.
    page_cache: HashMap<Vec<ObjectId>, Option<Ops>>,
    /// How many not-yet-walked pages use each content-stream id list.
    page_refs: HashMap<Vec<ObjectId>, usize>,
    retained_ops: usize,
    /// Forms skipped by the depth cap (their images may be drawn unseen).
    depth_skipped: HashSet<ObjectId>,
    decoded_bytes: usize,
    ops_done: u64,
    visits: u32,
    aborted: bool,
}

pub(crate) fn placements(doc: &Document, limits: &Limits) -> Placements {
    let mut w = Walker {
        doc,
        limits,
        sizes: HashMap::new(),
        poisoned: HashSet::new(),
        inline_images: 0,
        unparsed: 0,
        forms: HashMap::new(),
        page_cache: HashMap::new(),
        page_refs: HashMap::new(),
        retained_ops: 0,
        depth_skipped: HashSet::new(),
        decoded_bytes: 0,
        ops_done: 0,
        visits: 0,
        aborted: false,
    };
    for page_id in doc.page_iter() {
        if let Some(ids) = w.content_ids(page_id) {
            *w.page_refs.entry(ids).or_insert(0) += 1;
        }
    }
    for page_id in doc.page_iter() {
        if w.aborted {
            break;
        }
        w.page(page_id);
    }
    if !w.aborted {
        w.poison_unwalked();
    }
    if w.aborted {
        // A partial walk would under-estimate sizes: claim no placements at all.
        w.sizes.clear();
        w.unparsed += 1;
    }
    let poisoned = w.poisoned;
    let mut sizes = w.sizes;
    sizes.retain(|id, _| !poisoned.contains(id));
    Placements {
        sizes,
        inline_images: w.inline_images,
        unparsed_streams: w.unparsed,
    }
}

impl<'a> Walker<'a> {
    fn deref(&self, o: &'a Object) -> Option<&'a Object> {
        let mut cur = o;
        for _ in 0..MAX_CHAIN {
            match cur {
                Object::Reference(id) => cur = self.doc.objects.get(id)?,
                other => return Some(other),
            }
        }
        None
    }

    fn dict_of(&self, o: &'a Object) -> Option<&'a Dictionary> {
        match self.deref(o)? {
            Object::Dictionary(d) => Some(d),
            Object::Stream(s) => Some(&s.dict),
            _ => None,
        }
    }

    /// The page's `/Resources`, inherited through `/Parent`.
    fn page_resources(&self, page_id: ObjectId) -> Option<&'a Dictionary> {
        let mut id = page_id;
        for _ in 0..MAX_CHAIN {
            let node = self.doc.get_dictionary(id).ok()?;
            if let Ok(r) = node.get(b"Resources") {
                return self.dict_of(r);
            }
            id = node.get(b"Parent").ok()?.as_reference().ok()?;
        }
        None
    }

    /// Strictly decoded plain bytes of a content stream.
    fn stream_bytes(&mut self, id: ObjectId, budget: usize) -> Option<Vec<u8>> {
        let Object::Stream(s) = self.doc.objects.get(&id)? else {
            return None;
        };
        if !eligible(&s.dict) {
            return None;
        }
        let budget = budget.min(MAX_CONTENT_BYTES).min(
            self.limits
                .max_stream_bytes
                .saturating_sub(self.decoded_bytes),
        );
        let data = if s.dict.get(b"Filter").is_ok() {
            strict_inflate(&s.content, budget)?
        } else {
            (s.content.len() <= budget).then(|| s.content.clone())?
        };
        self.decoded_bytes += data.len();
        Some(data)
    }

    fn parse(&mut self, data: &[u8]) -> Option<Ops> {
        let estimate = data.len() / 2 + 1;
        if estimate
            > self
                .limits
                .max_retained_ops
                .saturating_sub(self.retained_ops)
        {
            return None;
        }
        let ops = Content::decode_strict(data).ok()?.operations;
        self.ops_done += ops.len() as u64;
        if self.ops_done > MAX_OPS {
            self.aborted = true;
            return None;
        }
        self.retained_ops += ops.len();
        self.inline_images += ops.iter().filter(|o| o.operator == "BI").count() as u32;
        Some(Rc::new(ops))
    }

    fn page(&mut self, page_id: ObjectId) {
        let res = self.page_resources(page_id);
        let unit = match self
            .doc
            .get_dictionary(page_id)
            .ok()
            .and_then(|p| p.get(b"UserUnit").ok())
        {
            None => Some(1.0),
            Some(o) => self
                .deref(o)
                .and_then(number)
                .filter(|u| u.is_finite() && *u > 0.0),
        };
        let ids = self.content_ids(page_id);
        // A malformed /UserUnit means the scale is unknown.
        let ops = match (&ids, unit) {
            (Some(ids), Some(_)) => self.page_ops(ids),
            _ => None,
        };
        match (ops, unit) {
            (Some(ops), Some(u)) => {
                let base = Matrix([u, 0.0, 0.0, u, 0.0, 0.0]);
                self.run(&ops, base, res, &mut Vec::new(), 0);
            }
            _ => {
                self.unparsed += 1;
                if let Some(res) = res {
                    self.poison_resources(res, &mut HashSet::new());
                }
            }
        }
        if let Some(ids) = ids {
            self.release_page(&ids);
        }
    }

    /// Drops a page's parsed ops once no other page shares its content streams.
    fn release_page(&mut self, ids: &[ObjectId]) {
        let Some(n) = self.page_refs.get_mut(ids) else {
            return;
        };
        *n = n.saturating_sub(1);
        if *n == 0 {
            if let Some(Some(ops)) = self.page_cache.remove(ids) {
                self.retained_ops = self.retained_ops.saturating_sub(ops.len());
            }
        }
    }

    /// The page's content-stream ids (`Some(empty)` when it has none).
    fn content_ids(&self, page_id: ObjectId) -> Option<Vec<ObjectId>> {
        let page = self.doc.get_dictionary(page_id).ok()?;
        let Some(contents) = page.get(b"Contents").ok() else {
            return Some(Vec::new());
        };
        let mut ids = Vec::new();
        match self.deref_keep_id(contents)? {
            Found::Stream(id) => ids.push(id),
            Found::Array(items) => {
                for item in items {
                    match item {
                        Object::Reference(id) => ids.push(*id),
                        _ => return None,
                    }
                }
            }
        }
        Some(ids)
    }

    fn page_ops(&mut self, ids: &[ObjectId]) -> Option<Ops> {
        if ids.is_empty() {
            return Some(Rc::new(Vec::new())); // a page with no content draws nothing
        }
        if let Some(cached) = self.page_cache.get(ids) {
            return cached.clone();
        }
        let ops = self.parse_page_streams(ids);
        self.page_cache.insert(ids.to_vec(), ops.clone());
        ops
    }

    fn parse_page_streams(&mut self, ids: &[ObjectId]) -> Option<Ops> {
        let mut data = Vec::new();
        for id in ids {
            let budget = MAX_CONTENT_BYTES.saturating_sub(data.len());
            data.extend(self.stream_bytes(*id, budget)?);
            data.push(b'\n');
        }
        self.parse(&data)
    }

    fn deref_keep_id(&self, o: &'a Object) -> Option<Found<'a>> {
        let mut cur = o;
        let mut last = None;
        for _ in 0..MAX_CHAIN {
            match cur {
                Object::Reference(id) => {
                    last = Some(*id);
                    cur = self.doc.objects.get(id)?;
                }
                Object::Stream(_) => return last.map(Found::Stream),
                Object::Array(a) => return Some(Found::Array(a)),
                _ => return None,
            }
        }
        None
    }

    /// Excludes every image reachable from `res` (used when a stream is unparsed).
    fn poison_resources(&mut self, res: &Dictionary, seen: &mut HashSet<ObjectId>) {
        let Some(xo) = res.get(b"XObject").ok().and_then(|o| self.dict_of(o)) else {
            return;
        };
        for (_, v) in xo.iter() {
            let Object::Reference(id) = v else { continue };
            if !seen.insert(*id) {
                continue;
            }
            let Some(Object::Stream(s)) = self.doc.objects.get(id) else {
                continue;
            };
            match s.dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) {
                Some(b"Image") => {
                    self.poisoned.insert(*id);
                }
                Some(b"Form") => {
                    if let Some(r) = s.dict.get(b"Resources").ok().and_then(|o| self.dict_of(o)) {
                        self.poison_resources(r, seen);
                    }
                }
                _ => {}
            }
        }
    }

    /// Poisons the images of every scope this walker does not interpret: forms never
    /// walked (annotation appearances, depth-capped), tiling patterns, Type 3 fonts and
    /// soft-mask groups (which render under a different CTM even when also drawn by `Do`).
    fn poison_unwalked(&mut self) {
        let doc = self.doc;
        let mut scan = Scan::default();
        for (id, obj) in &doc.objects {
            if let Object::Stream(s) = obj {
                let is_form =
                    s.dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) == Some(b"Form");
                let walked =
                    matches!(self.forms.get(id), Some(Some(_))) && !self.depth_skipped.contains(id);
                if (is_form && !walked) || s.dict.get(b"PatternType").is_ok() {
                    if let Some(r) = s.dict.get(b"Resources").ok().and_then(|o| self.dict_of(o)) {
                        scan.targets.push(r);
                    }
                }
            }
            self.scan_object(obj, 0, &mut scan);
        }
        let mut seen = HashSet::new();
        if scan.type3_inherits {
            // Glyph procedures without their own /Resources resolve `Do` in the resources of
            // whatever page or form draws the text, so poison them all.
            for obj in doc.objects.values() {
                if let Object::Stream(s) = obj {
                    if s.dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) == Some(b"Form") {
                        if let Some(r) = s.dict.get(b"Resources").ok().and_then(|o| self.dict_of(o))
                        {
                            scan.targets.push(r);
                        }
                    }
                }
            }
            let pages: Vec<ObjectId> = doc.page_iter().collect();
            for page in pages {
                if let Some(r) = self.page_resources(page) {
                    scan.targets.push(r);
                }
            }
        }
        for r in scan.targets {
            self.poison_resources(r, &mut seen);
        }
    }

    /// Finds Type 3 fonts and soft masks anywhere inside one object (direct nesting only;
    /// referenced objects are scanned on their own).
    fn scan_object(&self, obj: &'a Object, depth: usize, scan: &mut Scan<'a>) {
        if depth > MAX_CHAIN {
            return;
        }
        let dict = match obj {
            Object::Dictionary(d) => d,
            Object::Stream(s) => &s.dict,
            Object::Array(a) => {
                for o in a {
                    self.scan_object(o, depth + 1, scan);
                }
                return;
            }
            _ => return,
        };
        if dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) == Some(b"Type3") {
            match dict.get(b"Resources").ok().and_then(|o| self.dict_of(o)) {
                Some(r) => scan.targets.push(r),
                None => scan.type3_inherits = true,
            }
        }
        let mask = dict
            .get(b"SMask")
            .ok()
            .and_then(|o| self.deref(o))
            .and_then(|o| match o {
                Object::Dictionary(d) => Some(d),
                _ => None,
            });
        if let Some(mask) = mask {
            let group = mask.get(b"G").ok().and_then(|o| self.deref(o));
            if let Some(Object::Stream(form)) = group {
                if let Some(r) = form
                    .dict
                    .get(b"Resources")
                    .ok()
                    .and_then(|o| self.dict_of(o))
                {
                    scan.targets.push(r);
                }
            }
        }
        for (_, v) in dict.iter() {
            self.scan_object(v, depth + 1, scan);
        }
    }

    fn run(
        &mut self,
        ops: &Ops,
        base: Matrix,
        res: Option<&'a Dictionary>,
        stack_ids: &mut Vec<ObjectId>,
        depth: u32,
    ) {
        let mut ctm = base;
        let mut saved: Vec<Matrix> = Vec::new();
        for op in ops.iter() {
            self.ops_done += 1;
            if self.ops_done > MAX_OPS {
                self.aborted = true;
                return;
            }
            match op.operator.as_str() {
                "q" => saved.push(ctm),
                "Q" => {
                    if let Some(m) = saved.pop() {
                        ctm = m;
                    }
                }
                "cm" => {
                    if let Some(m) = matrix_from(&op.operands) {
                        let next = m.then(ctm);
                        if next.finite() {
                            ctm = next;
                        }
                    }
                }
                "Do" => {
                    let Some(Object::Name(name)) = op.operands.first() else {
                        continue;
                    };
                    self.do_xobject(name, ctm, res, stack_ids, depth);
                    if self.aborted {
                        return;
                    }
                }
                _ => {}
            }
        }
    }

    fn do_xobject(
        &mut self,
        name: &[u8],
        ctm: Matrix,
        res: Option<&'a Dictionary>,
        stack_ids: &mut Vec<ObjectId>,
        depth: u32,
    ) {
        let Some(xo) = res
            .and_then(|r| r.get(b"XObject").ok())
            .and_then(|o| self.dict_of(o))
        else {
            return;
        };
        let Ok(Object::Reference(id)) = xo.get(name) else {
            return;
        };
        let id = *id;
        let Some(Object::Stream(s)) = self.doc.objects.get(&id) else {
            return;
        };
        match s.dict.get(b"Subtype").ok().and_then(|o| o.as_name().ok()) {
            Some(b"Image") => self.place(id, ctm),
            Some(b"Form") => self.enter_form(id, &s.dict, ctm, res, stack_ids, depth),
            _ => {}
        }
    }

    fn place(&mut self, id: ObjectId, ctm: Matrix) {
        let [a, b, c, d, ..] = ctm.0;
        let w = (a.hypot(b) / 72.0) as f32;
        let h = (c.hypot(d) / 72.0) as f32;
        if !(w.is_finite() && h.is_finite()) || w <= 0.0 || h <= 0.0 {
            return;
        }
        let e = self.sizes.entry(id).or_insert((0.0, 0.0));
        e.0 = e.0.max(w);
        e.1 = e.1.max(h);
    }

    fn enter_form(
        &mut self,
        id: ObjectId,
        dict: &'a Dictionary,
        ctm: Matrix,
        parent_res: Option<&'a Dictionary>,
        stack_ids: &mut Vec<ObjectId>,
        depth: u32,
    ) {
        if depth >= self.limits.max_form_depth {
            self.depth_skipped.insert(id);
            return;
        }
        if stack_ids.contains(&id) {
            return;
        }
        self.visits += 1;
        if self.visits > MAX_FORM_VISITS {
            self.aborted = true;
            return;
        }
        let matrix = match dict.get(b"Matrix").ok() {
            None => Some(Matrix::IDENTITY),
            Some(o) => match self.deref(o) {
                Some(Object::Array(a)) => {
                    let items: Vec<Object> =
                        a.iter().filter_map(|x| self.deref(x).cloned()).collect();
                    matrix_from(&items)
                }
                _ => None,
            },
        };
        let res = dict
            .get(b"Resources")
            .ok()
            .and_then(|o| self.dict_of(o))
            .or(parent_res);
        let Some(matrix) = matrix else {
            // Malformed /Matrix: the scale is unknown, so nothing inside may be resized.
            if let Some(res) = res {
                self.poison_resources(res, &mut HashSet::new());
            }
            return;
        };
        if !self.forms.contains_key(&id) {
            let ops = self
                .stream_bytes(id, self.limits.max_stream_bytes)
                .and_then(|data| self.parse(&data));
            if ops.is_none() {
                self.unparsed += 1;
            }
            self.forms.insert(id, ops);
        }
        match self.forms.get(&id).cloned().flatten() {
            Some(ops) => {
                stack_ids.push(id);
                self.run(&ops, matrix.then(ctm), res, stack_ids, depth + 1);
                stack_ids.pop();
            }
            None => {
                if let Some(res) = res {
                    self.poison_resources(res, &mut HashSet::new());
                }
            }
        }
    }
}

enum Found<'a> {
    Stream(ObjectId),
    Array(&'a Vec<Object>),
}

#[derive(Default)]
struct Scan<'a> {
    targets: Vec<&'a Dictionary>,
    type3_inherits: bool,
}
