//! Reading an AcroForm from the document snapshot with `lopdf`: the field tree with inherited
//! attributes, its widgets, and per-page listings.

use std::collections::HashSet;

use lopdf::{Dictionary, Document, Object, ObjectId};
use pdfium_render::prelude::*;

use super::{ChoiceOption, FieldKind, FieldValue, FormFieldInfo, FormInfo};
use crate::document::OpenDoc;
use crate::error::{CoreError, CoreResult};
use crate::geometry::PageFrame;
use crate::markup::{decode_text, displayed_rect};
use crate::text::commit::check_revision_page;

pub const MAX_FIELDS: usize = 5_000;
pub const MAX_DEPTH: usize = 32;
pub const MAX_WIDGETS_PER_PAGE: usize = 1_000;
pub const MAX_OPTIONS: usize = 500;

// `/Ff` bits (the spec numbers them from 1).
pub(super) const FF_READ_ONLY: u32 = 1 << 0;
pub(super) const FF_REQUIRED: u32 = 1 << 1;
pub(super) const FF_MULTILINE: u32 = 1 << 12;
pub(super) const FF_PASSWORD: u32 = 1 << 13;
pub(super) const FF_NO_TOGGLE_TO_OFF: u32 = 1 << 14;
pub(super) const FF_RADIO: u32 = 1 << 15;
pub(super) const FF_PUSH_BUTTON: u32 = 1 << 16;
pub(super) const FF_COMBO: u32 = 1 << 17;
pub(super) const FF_EDIT: u32 = 1 << 18;
pub(super) const FF_MULTI_SELECT: u32 = 1 << 21;
pub(super) const FF_COMB: u32 = 1 << 24;

/// A terminal field with its widgets, attributes already inherited.
pub(super) struct RawField {
    pub id: ObjectId,
    pub name: String,
    pub kind: FieldKind,
    pub flags: u32,
    pub value: Option<Object>,
    pub da: Option<Vec<u8>>,
    pub q: u8,
    pub max_len: Option<u32>,
    pub options: Vec<ChoiceOption>,
    /// How many entries `/Opt` really has (the listing keeps the first 500).
    pub option_count: usize,
    pub widgets: Vec<ObjectId>,
}

#[derive(Clone, Default)]
struct Inherited {
    name: String,
    ft: Option<Vec<u8>>,
    ff: Option<u32>,
    v: Option<Object>,
    da: Option<Vec<u8>>,
    q: Option<i64>,
    max_len: Option<u32>,
    opt: Option<Object>,
}

pub(super) struct Walked {
    pub fields: Vec<RawField>,
    pub xfa: bool,
}

fn name_of(dict: &Dictionary, key: &[u8]) -> Option<Vec<u8>> {
    dict.get(key).ok()?.as_name().ok().map(<[u8]>::to_vec)
}

fn is_widget(dict: &Dictionary) -> bool {
    dict.get(b"Subtype").ok().and_then(|s| s.as_name().ok()) == Some(b"Widget")
}

fn resolved(doc: &Document, dict: &Dictionary, key: &[u8]) -> Option<Object> {
    dict.get_deref(key, doc)
        .ok()
        .filter(|o| !matches!(o, Object::Null))
        .cloned()
}

fn merge(doc: &Document, parent: &Inherited, dict: &Dictionary) -> Inherited {
    let mut next = parent.clone();
    if let Some(t) = dict.get_deref(b"T", doc).ok().and_then(|t| t.as_str().ok()) {
        let part = decode_text(t);
        next.name = if parent.name.is_empty() {
            part
        } else {
            format!("{}.{part}", parent.name)
        };
    }
    if let Some(ft) = name_of(dict, b"FT") {
        next.ft = Some(ft);
    }
    if let Some(ff) = dict
        .get_deref(b"Ff", doc)
        .ok()
        .and_then(|n| n.as_i64().ok())
    {
        next.ff = Some(ff as u32);
    }
    if let Some(v) = resolved(doc, dict, b"V") {
        next.v = Some(v);
    }
    if let Some(da) = dict
        .get_deref(b"DA", doc)
        .ok()
        .and_then(|d| d.as_str().ok())
    {
        next.da = Some(da.to_vec());
    }
    if let Some(q) = dict.get_deref(b"Q", doc).ok().and_then(|n| n.as_i64().ok()) {
        next.q = Some(q);
    }
    if let Some(m) = dict
        .get_deref(b"MaxLen", doc)
        .ok()
        .and_then(|n| n.as_i64().ok())
    {
        next.max_len = u32::try_from(m).ok().filter(|m| *m > 0);
    }
    if let Some(opt) = resolved(doc, dict, b"Opt") {
        next.opt = Some(opt);
    }
    next
}

fn kind_of(ft: &[u8], flags: u32) -> Option<FieldKind> {
    Some(match ft {
        b"Tx" => FieldKind::Text,
        b"Btn" if flags & FF_PUSH_BUTTON != 0 => FieldKind::PushButton,
        b"Btn" if flags & FF_RADIO != 0 => FieldKind::Radio,
        b"Btn" => FieldKind::Checkbox,
        b"Ch" if flags & FF_COMBO != 0 => FieldKind::Combo,
        b"Ch" => FieldKind::List,
        b"Sig" => FieldKind::Signature,
        _ => return None,
    })
}

pub(super) fn options_of(doc: &Document, opt: &Option<Object>) -> Vec<ChoiceOption> {
    let Some(Object::Array(list)) = opt else {
        return Vec::new();
    };
    let text = |o: &Object| doc.dereference(o).ok()?.1.as_str().ok().map(decode_text);
    list.iter()
        .take(MAX_OPTIONS)
        .filter_map(|entry| match doc.dereference(entry).ok()?.1 {
            Object::String(..) => text(entry).map(|s| ChoiceOption {
                export: s.clone(),
                label: s,
            }),
            Object::Array(pair) if pair.len() >= 2 => Some(ChoiceOption {
                export: text(&pair[0])?,
                label: text(&pair[1])?,
            }),
            _ => None,
        })
        .collect()
}

/// Every terminal field of the form, in field-tree order. Cycles, repeated objects, a tree deeper
/// than [`MAX_DEPTH`] and more than [`MAX_FIELDS`] fields end the walk of that branch quietly.
pub(super) fn walk(doc: &Document) -> Walked {
    let mut out = Walked {
        fields: Vec::new(),
        xfa: false,
    };
    let Some(form) = doc
        .catalog()
        .ok()
        .and_then(|c| c.get_deref(b"AcroForm", doc).ok())
        .and_then(|f| f.as_dict().ok())
    else {
        return out;
    };
    out.xfa = form.has(b"XFA");
    let Some(roots) = form
        .get_deref(b"Fields", doc)
        .ok()
        .and_then(|f| f.as_array().ok())
    else {
        return out;
    };
    let base = merge(doc, &Inherited::default(), &Dictionary::new());
    let mut base = base;
    if let Some(da) = form
        .get_deref(b"DA", doc)
        .ok()
        .and_then(|d| d.as_str().ok())
    {
        base.da = Some(da.to_vec());
    }
    let mut visited: HashSet<ObjectId> = HashSet::new();
    // Depth-first in tree order: push in reverse so the first kid is handled first.
    let mut stack: Vec<(ObjectId, Inherited, usize)> = roots
        .iter()
        .rev()
        .take(MAX_FIELDS * 2)
        .filter_map(|r| r.as_reference().ok())
        .map(|id| (id, base.clone(), 0))
        .collect();
    while let Some((id, parent, depth)) = stack.pop() {
        if out.fields.len() >= MAX_FIELDS || depth > MAX_DEPTH || !visited.insert(id) {
            continue;
        }
        let Ok(dict) = doc.get_dictionary(id) else {
            continue;
        };
        let inherited = merge(doc, &parent, dict);
        let kids: Vec<ObjectId> = dict
            .get_deref(b"Kids", doc)
            .ok()
            .and_then(|k| k.as_array().ok())
            .map(|k| {
                k.iter()
                    .take(MAX_FIELDS)
                    .filter_map(|r| r.as_reference().ok())
                    .collect()
            })
            .unwrap_or_default();
        let mut widgets = Vec::new();
        let mut children = Vec::new();
        for kid in &kids {
            let Ok(kid_dict) = doc.get_dictionary(*kid) else {
                continue;
            };
            if kid_dict.has(b"T") || kid_dict.has(b"Kids") {
                children.push(*kid);
            } else {
                widgets.push(*kid);
            }
        }
        if kids.is_empty() && is_widget(dict) {
            widgets.push(id);
        }
        // A node is terminal when it holds widgets, or has no kids at all.
        if !widgets.is_empty() || kids.is_empty() {
            let flags = inherited.ff.unwrap_or(0);
            if let Some(kind) = inherited.ft.as_deref().and_then(|ft| kind_of(ft, flags)) {
                out.fields.push(RawField {
                    id,
                    name: inherited.name.clone(),
                    kind,
                    flags,
                    value: inherited.v.clone(),
                    da: inherited.da.clone(),
                    q: inherited.q.filter(|q| (0..=2).contains(q)).unwrap_or(0) as u8,
                    max_len: inherited.max_len,
                    options: options_of(doc, &inherited.opt),
                    option_count: match &inherited.opt {
                        Some(Object::Array(list)) => list.len(),
                        _ => 0,
                    },
                    widgets,
                });
            }
        }
        for child in children.into_iter().rev() {
            stack.push((child, inherited.clone(), depth + 1));
        }
    }
    out
}

/// Every `/AP /N` state name of a widget (empty when it has none).
pub(super) fn ap_states(doc: &Document, widget: &Dictionary) -> Vec<String> {
    widget
        .get_deref(b"AP", doc)
        .ok()
        .and_then(|ap| ap.as_dict().ok())
        .and_then(|ap| ap.get_deref(b"N", doc).ok())
        .and_then(|n| n.as_dict().ok())
        .map(|n| {
            n.iter()
                .map(|(key, _)| String::from_utf8_lossy(key).into_owned())
                .collect()
        })
        .unwrap_or_default()
}

/// `/AP /N` state names of a button widget: the first state that is not `Off`.
pub(super) fn on_state(doc: &Document, widget: &Dictionary) -> Option<String> {
    let ap = widget.get_deref(b"AP", doc).ok()?.as_dict().ok()?;
    let normal = ap.get_deref(b"N", doc).ok()?.as_dict().ok()?;
    normal
        .iter()
        .map(|(key, _)| key)
        .find(|key| key.as_slice() != b"Off")
        .map(|key| String::from_utf8_lossy(key).into_owned())
}

fn value_of(doc: &Document, field: &RawField, on: Option<&str>) -> FieldValue {
    let v = field.value.as_ref();
    let string = |o: &Object| o.as_str().ok().map(decode_text);
    match field.kind {
        FieldKind::Text => match v {
            None => FieldValue::Text {
                text: String::new(),
            },
            Some(o) => string(o).map_or(FieldValue::None, |text| FieldValue::Text { text }),
        },
        FieldKind::Checkbox => match v {
            None => FieldValue::Checked { on: false },
            Some(Object::Name(n)) => {
                let n = String::from_utf8_lossy(n);
                FieldValue::Checked {
                    on: n != "Off" && on.is_none_or(|state| state == n),
                }
            }
            Some(_) => FieldValue::None,
        },
        FieldKind::Radio => match v {
            None => FieldValue::Choice { values: Vec::new() },
            Some(Object::Name(n)) if n.as_slice() == b"Off" => {
                FieldValue::Choice { values: Vec::new() }
            }
            Some(Object::Name(n)) => FieldValue::Choice {
                values: vec![String::from_utf8_lossy(n).into_owned()],
            },
            Some(_) => FieldValue::None,
        },
        FieldKind::Combo | FieldKind::List => match v {
            None => FieldValue::Choice { values: Vec::new() },
            Some(Object::Array(items)) => items
                .iter()
                .take(MAX_OPTIONS)
                .map(|i| doc.dereference(i).ok().and_then(|(_, o)| string(o)))
                .collect::<Option<Vec<_>>>()
                .map_or(FieldValue::None, |values| FieldValue::Choice { values }),
            Some(o) => {
                string(o).map_or(FieldValue::None, |s| FieldValue::Choice { values: vec![s] })
            }
        },
        FieldKind::PushButton | FieldKind::Signature => FieldValue::None,
    }
}

pub(super) fn page_annots(doc: &Document, page: ObjectId) -> HashSet<ObjectId> {
    doc.get_dictionary(page)
        .ok()
        .and_then(|d| d.get_deref(b"Annots", doc).ok())
        .and_then(|a| a.as_array().ok())
        .map(|a| {
            a.iter()
                .take(MAX_FIELDS * 2)
                .filter_map(|r| r.as_reference().ok())
                .collect()
        })
        .unwrap_or_default()
}

/// The widgets of `page`, in field-tree order, with their tab rank.
pub(crate) fn list_form_fields(
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
) -> CoreResult<Vec<FormFieldInfo>> {
    check_revision_page(open, page, revision)?;
    let frame = {
        let current = open
            .doc
            .pages()
            .get(page as PdfPageIndex)
            .map_err(|error| CoreError::Pdfium(format!("{error:?}")))?;
        PageFrame::of(&current)?
    };
    open.source()?;
    let doc = &open
        .source_cache
        .as_ref()
        .expect("source() filled the cache")
        .doc;
    let Some(page_id) = doc.page_iter().nth(page as usize) else {
        return Ok(Vec::new());
    };
    let annots = page_annots(doc, page_id);
    let tabs = doc
        .get_dictionary(page_id)
        .ok()
        .and_then(|d| name_of(d, b"Tabs"))
        .unwrap_or_else(|| b"R".to_vec());
    let walked = walk(doc);
    let mut list = Vec::new();
    'fields: for field in &walked.fields {
        for (position, widget) in field.widgets.iter().enumerate() {
            let Ok(dict) = doc.get_dictionary(*widget) else {
                continue;
            };
            let on_page = annots.contains(widget)
                || dict.get(b"P").ok().and_then(|p| p.as_reference().ok()) == Some(page_id);
            let Some(rect) = on_page.then(|| displayed_rect(doc, dict, frame)).flatten() else {
                continue;
            };
            let on = matches!(field.kind, FieldKind::Checkbox | FieldKind::Radio)
                .then(|| on_state(doc, dict))
                .flatten()
                // A radio widget without appearances is named by `/Opt` or its position, as the writer does.
                .or_else(|| {
                    (field.kind == FieldKind::Radio).then(|| {
                        field
                            .options
                            .get(position)
                            .map_or_else(|| position.to_string(), |o| o.export.clone())
                    })
                });
            list.push(FormFieldInfo {
                field: field.id.0,
                widget: widget.0,
                name: field.name.clone(),
                kind: field.kind,
                rect,
                value: value_of(doc, field, on.as_deref()),
                options: field.options.clone(),
                on_state: on,
                read_only: field.flags & FF_READ_ONLY != 0,
                required: field.flags & FF_REQUIRED != 0,
                multiline: field.flags & FF_MULTILINE != 0,
                password: field.flags & FF_PASSWORD != 0,
                comb: field.flags & FF_COMB != 0,
                max_len: field.max_len,
                align: field.q,
                multi_select: field.flags & FF_MULTI_SELECT != 0,
                editable: field.kind == FieldKind::Combo && field.flags & FF_EDIT != 0,
                tab: 0,
            });
            if list.len() >= MAX_WIDGETS_PER_PAGE {
                break 'fields;
            }
        }
    }
    let mut order: Vec<usize> = (0..list.len()).collect();
    match tabs.as_slice() {
        b"S" => {}
        b"C" => order.sort_by(|a, b| {
            (list[*a].rect.x, list[*a].rect.y)
                .partial_cmp(&(list[*b].rect.x, list[*b].rect.y))
                .unwrap_or(std::cmp::Ordering::Equal)
        }),
        _ => order.sort_by(|a, b| {
            (list[*a].rect.y, list[*a].rect.x)
                .partial_cmp(&(list[*b].rect.y, list[*b].rect.x))
                .unwrap_or(std::cmp::Ordering::Equal)
        }),
    }
    for (rank, index) in order.into_iter().enumerate() {
        list[index].tab = rank as u32;
    }
    Ok(list)
}

/// Field, widget and signature-field counts of the whole form.
pub(crate) fn form_info(open: &mut OpenDoc) -> CoreResult<FormInfo> {
    open.source()?;
    let doc = &open
        .source_cache
        .as_ref()
        .expect("source() filled the cache")
        .doc;
    let walked = walk(doc);
    Ok(FormInfo {
        fields: walked.fields.len() as u32,
        widgets: walked.fields.iter().map(|f| f.widgets.len() as u32).sum(),
        xfa: walked.xfa,
        has_signature_fields: walked.fields.iter().any(|f| f.kind == FieldKind::Signature),
    })
}
