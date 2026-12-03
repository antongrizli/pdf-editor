//! Filling a field as one undoable edit: the value is written with its proper PDF type and every
//! widget of the field gets a new appearance stream (a new object: appearance streams are often
//! shared between widgets and between `/N` and `/D`, so none is ever changed in place).

use lopdf::{text_string, Dictionary, Document, Object, ObjectId};
use pdfium_render::prelude::*;

use super::appearance::{
    button_appearance, list_appearance, read_mk, text_appearance, Mk, TextStyle,
};
use super::read::{
    ap_states, page_annots, walk, RawField, FF_COMB, FF_EDIT, FF_MULTILINE, FF_MULTI_SELECT,
    FF_NO_TOGGLE_TO_OFF, FF_PASSWORD, FF_READ_ONLY,
};
use super::{FieldKind, FieldPatch, FieldValue};
use crate::document::OpenDoc;
use crate::error::{CoreError, CoreResult};
use crate::geometry::PageFrame;
use crate::markup::{
    clean, displayed_rect, parse_default_appearance, refused, union, AnnotationFont,
};
use crate::text::commit::{check_revision_page, commit_annotation_edit};
use crate::RectPt;

/// Longest text a field may be given, in characters.
pub const MAX_TEXT_CHARS: usize = 10_000;
const PAD_PT: f32 = 1.0;

/// One widget of the field and where it is.
struct WidgetPlan {
    id: ObjectId,
    rect: RectPt,
    frame: PageFrame,
    mk: Mk,
    on_page: bool,
    /// Every `/AP /N` state name the widget already has.
    states: Vec<String>,
}

/// Everything the edit needs, read from the snapshot before it starts.
struct Plan {
    field: RawField,
    widgets: Vec<WidgetPlan>,
}

fn pdfium_error(error: PdfiumError) -> CoreError {
    CoreError::Pdfium(format!("{error:?}"))
}

/// The face for a field's `/DA` font: its bundled twin when there is one, else a bundled face of the
/// same class (sans, serif or mono).
fn field_face(doc: &Document, da: &[u8]) -> fonts::FontFace {
    let text = String::from_utf8_lossy(da).into_owned();
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let resource = tokens
        .iter()
        .position(|t| *t == "Tf")
        .and_then(|i| i.checked_sub(2))
        .and_then(|i| tokens.get(i))
        .map(|t| t.trim_start_matches('/').to_owned());
    let base = resource.and_then(|name| {
        let from_dr = doc
            .catalog()
            .ok()
            .and_then(|c| c.get_deref(b"AcroForm", doc).ok())
            .and_then(|f| f.as_dict().ok())
            .and_then(|f| f.get_deref(b"DR", doc).ok())
            .and_then(|d| d.as_dict().ok())
            .and_then(|d| d.get_deref(b"Font", doc).ok())
            .and_then(|f| f.as_dict().ok())
            .and_then(|f| f.get_deref(name.as_bytes(), doc).ok())
            .and_then(|f| f.as_dict().ok())
            .and_then(|f| f.get(b"BaseFont").ok())
            .and_then(|b| b.as_name().ok())
            .map(|b| String::from_utf8_lossy(b).into_owned());
        from_dr.or_else(|| {
            Some(
                match name.as_str() {
                    "TiRo" => "Times-Roman",
                    "Cour" => "Courier",
                    _ => "Helvetica",
                }
                .to_owned(),
            )
        })
    });
    let key = fonts::parse_base_font(&base.unwrap_or_else(|| "Helvetica".into()));
    fonts::bundled_twin(&key.family, key.bold, key.italic)
        .unwrap_or_else(|| fonts::bundled(fonts::classify(&key.family), key.bold, key.italic))
}

fn plan(open: &mut OpenDoc, page: u32, patch: &FieldPatch) -> CoreResult<Plan> {
    open.source()?;
    let doc = &open
        .source_cache
        .as_ref()
        .expect("source() filled the cache")
        .doc;
    let field = walk(doc)
        .fields
        .into_iter()
        .find(|f| f.id.0 == patch.field)
        .ok_or_else(|| refused("that field is not in this form"))?;
    let mut widgets = Vec::new();
    let page_ids: Vec<ObjectId> = doc.page_iter().collect();
    let annots: Vec<_> = page_ids.iter().map(|id| page_annots(doc, *id)).collect();
    for id in &field.widgets {
        let Ok(dict) = doc.get_dictionary(*id) else {
            continue;
        };
        let index = page_ids.iter().enumerate().position(|(i, p)| {
            annots[i].contains(id)
                || dict.get(b"P").ok().and_then(|o| o.as_reference().ok()) == Some(*p)
        });
        let Some(index) = index else {
            continue;
        };
        let pdf_page = open
            .doc
            .pages()
            .get(index as PdfPageIndex)
            .map_err(pdfium_error)?;
        let frame = PageFrame::of(&pdf_page)?;
        let Some(rect) = displayed_rect(doc, dict, frame).filter(|r| r.w >= 1.0 && r.h >= 1.0)
        else {
            continue;
        };
        widgets.push(WidgetPlan {
            id: *id,
            rect,
            frame,
            mk: read_mk(doc, dict),
            on_page: index == page as usize,
            states: ap_states(doc, dict),
        });
    }
    if !widgets.iter().any(|w| w.on_page) {
        return Err(refused("that field is not on this page"));
    }
    Ok(Plan { field, widgets })
}

fn validate_text(field: &RawField, text: &str) -> CoreResult<()> {
    if text.chars().count() > MAX_TEXT_CHARS {
        return Err(refused("the text is longer than 10,000 characters"));
    }
    if let Some(max) = field.max_len {
        if text.chars().count() > max as usize {
            return Err(refused(&format!(
                "this field takes at most {max} characters"
            )));
        }
    }
    Ok(())
}

/// Sets the field's value. A revision other than the document's is `Stale`; an unknown, read-only,
/// signature or push-button field, a value of the wrong kind or too long, or text the field's font
/// cannot draw is refused with nothing changed.
pub(crate) fn set_field_value(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
    patch: &FieldPatch,
) -> CoreResult<()> {
    check_revision_page(open, page, revision)?;
    let plan = plan(open, page, patch)?;
    if plan.field.flags & FF_READ_ONLY != 0 {
        return Err(refused("this field is read-only"));
    }
    let bounds: Vec<RectPt> = plan
        .widgets
        .iter()
        .filter(|w| w.on_page)
        .map(|w| union(&[w.rect], PAD_PT))
        .collect();
    match (plan.field.kind, &patch.value) {
        (FieldKind::Text, FieldValue::Text { text }) => {
            let text = clean(text);
            validate_text(&plan.field, &text)?;
            write_text(pdfium, open, page, revision, plan, text, &bounds)
        }
        (FieldKind::Checkbox, FieldValue::Checked { on }) => write_buttons(
            pdfium,
            open,
            page,
            revision,
            plan,
            Selected::Checkbox(*on),
            &bounds,
        ),
        (FieldKind::Radio, FieldValue::Choice { values }) => {
            let chosen = match values.as_slice() {
                [] if plan.field.flags & FF_NO_TOGGLE_TO_OFF != 0 => {
                    return Err(refused("one of these options must stay selected"));
                }
                [] => None,
                [one] => Some(one.clone()),
                _ => return Err(refused("choose a single option")),
            };
            if let Some(export) = &chosen {
                let known = plan
                    .widgets
                    .iter()
                    .enumerate()
                    .any(|(i, w)| &on_name(&plan.field, w, i, true) == export);
                if !known {
                    return Err(refused("that option is not one of this group's choices"));
                }
            }
            write_buttons(
                pdfium,
                open,
                page,
                revision,
                plan,
                Selected::Radio(chosen),
                &bounds,
            )
        }
        (FieldKind::Combo | FieldKind::List, FieldValue::Choice { values }) => {
            check_choice(&plan.field, values)?;
            write_choice(pdfium, open, page, revision, plan, values.clone(), &bounds)
        }
        (FieldKind::PushButton | FieldKind::Signature, _) => {
            Err(refused("this kind of field cannot be filled in"))
        }
        _ => Err(refused("that value does not suit this kind of field")),
    }
}

fn write_text(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
    plan: Plan,
    text: String,
    bounds: &[RectPt],
) -> CoreResult<()> {
    let face = {
        let doc = &open
            .source_cache
            .as_ref()
            .expect("source() filled the cache")
            .doc;
        field_face(doc, plan.field.da.as_deref().unwrap_or(b""))
    };
    let (size, color) = parse_default_appearance(plan.field.da.as_deref().unwrap_or(b""));
    let flags = plan.field.flags;
    let style = TextStyle {
        size: size.unwrap_or(0.0),
        color: color.map_or([0.0; 3], |c| c.map(|v| f32::from(v) / 255.0)),
        align: plan.field.q,
        multiline: flags & FF_MULTILINE != 0,
        comb: (flags & FF_COMB != 0 && flags & (FF_MULTILINE | FF_PASSWORD) == 0)
            .then_some(plan.field.max_len)
            .flatten(),
    };
    // A password field shows dots; the value keeps the real text.
    let shown: String = if flags & FF_PASSWORD != 0 {
        text.chars().map(|_| '\u{2022}').collect()
    } else {
        text.clone()
    };
    commit_annotation_edit(pdfium, open, page, revision, bounds, |doc, _| {
        let font = AnnotationFont::embed_face(doc, &shown, &face)?;
        for widget in &plan.widgets {
            let stream =
                text_appearance(&font, widget.frame, widget.rect, &shown, &style, &widget.mk)?;
            let normal = doc.add_object(stream);
            set_normal_appearance(doc, widget.id, normal)?;
        }
        let dict = doc
            .get_dictionary_mut(plan.field.id)
            .map_err(|_| refused("that field is unreadable"))?;
        dict.set("V", text_string(&text));
        // Rich text is displayed from `/RV`; a stale one would show the old text.
        dict.remove(b"RV");
        Ok(())
    })
}

/// Points the widget's `/AP /N` at `normal`, keeping its other appearance keys (`/D`, `/R`).
pub(super) fn set_normal_appearance(
    doc: &mut Document,
    widget: ObjectId,
    normal: ObjectId,
) -> CoreResult<()> {
    let mut ap: Dictionary = doc
        .get_dictionary(widget)
        .ok()
        .and_then(|d| d.get_deref(b"AP", doc).ok())
        .and_then(|a| a.as_dict().ok())
        .cloned()
        .unwrap_or_default();
    ap.set("N", normal);
    doc.get_dictionary_mut(widget)
        .map_err(|_| refused("that widget is unreadable"))?
        .set("AP", Object::Dictionary(ap));
    Ok(())
}

/// What a button write sets.
enum Selected {
    Checkbox(bool),
    Radio(Option<String>),
}

/// The name of a widget's "on" state: its existing non-`Off` appearance state, else (radio buttons)
/// the matching `/Opt` entry or its position, else `Yes`.
fn on_name(field: &RawField, widget: &WidgetPlan, index: usize, radio: bool) -> String {
    if let Some(state) = widget.states.iter().find(|s| s.as_str() != "Off") {
        return state.clone();
    }
    if radio {
        return field
            .options
            .get(index)
            .map_or_else(|| index.to_string(), |o| o.export.clone());
    }
    "Yes".to_owned()
}

fn write_buttons(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
    plan: Plan,
    selected: Selected,
    bounds: &[RectPt],
) -> CoreResult<()> {
    let radio = plan.field.kind == FieldKind::Radio;
    let names: Vec<String> = plan
        .widgets
        .iter()
        .enumerate()
        .map(|(i, w)| on_name(&plan.field, w, i, radio))
        .collect();
    let group_value = match &selected {
        Selected::Checkbox(true) => names.first().cloned(),
        Selected::Checkbox(false) => None,
        Selected::Radio(choice) => choice.clone(),
    };
    commit_annotation_edit(pdfium, open, page, revision, bounds, |doc, _| {
        for (widget, name) in plan.widgets.iter().zip(&names) {
            let mut states: Dictionary = doc
                .get_dictionary(widget.id)
                .ok()
                .and_then(|d| d.get_deref(b"AP", doc).ok())
                .and_then(|a| a.as_dict().ok())
                .and_then(|a| a.get_deref(b"N", doc).ok())
                .and_then(|n| n.as_dict().ok())
                .cloned()
                .unwrap_or_default();
            // Existing state streams are kept as they are; only missing ones are generated.
            for (state, on) in [(name.as_str(), true), ("Off", false)] {
                if !states.has(state.as_bytes()) {
                    let stream =
                        button_appearance(widget.frame, widget.rect, &widget.mk, radio, on);
                    states.set(state.as_bytes().to_vec(), doc.add_object(stream));
                }
            }
            let mut ap: Dictionary = doc
                .get_dictionary(widget.id)
                .ok()
                .and_then(|d| d.get_deref(b"AP", doc).ok())
                .and_then(|a| a.as_dict().ok())
                .cloned()
                .unwrap_or_default();
            ap.set("N", Object::Dictionary(states));
            let on = match &selected {
                Selected::Checkbox(on) => *on,
                Selected::Radio(choice) => choice.as_deref() == Some(name.as_str()),
            };
            let dict = doc
                .get_dictionary_mut(widget.id)
                .map_err(|_| refused("that widget is unreadable"))?;
            dict.set("AP", Object::Dictionary(ap));
            dict.set(
                "AS",
                Object::Name(if on { name.clone() } else { "Off".to_owned() }.into_bytes()),
            );
        }
        doc.get_dictionary_mut(plan.field.id)
            .map_err(|_| refused("that field is unreadable"))?
            .set(
                "V",
                Object::Name(group_value.unwrap_or_else(|| "Off".to_owned()).into_bytes()),
            );
        Ok(())
    })
}

/// A combo takes one value (any text when editable, otherwise one of its options); a list takes one
/// option, or several when it is multi-select.
fn check_choice(field: &RawField, values: &[String]) -> CoreResult<()> {
    if field.option_count > super::read::MAX_OPTIONS {
        return Err(refused("this field has too many options to fill in"));
    }
    if values.iter().any(|v| v.chars().count() > MAX_TEXT_CHARS) {
        return Err(refused("the text is longer than 10,000 characters"));
    }
    let editable = field.kind == FieldKind::Combo && field.flags & FF_EDIT != 0;
    let multi = field.kind == FieldKind::List && field.flags & FF_MULTI_SELECT != 0;
    if values.len() > 1 && !multi {
        return Err(refused("choose a single option"));
    }
    if !editable
        && values
            .iter()
            .any(|v| !field.options.iter().any(|o| &o.export == v))
    {
        return Err(refused("that is not one of this field's options"));
    }
    Ok(())
}

fn write_choice(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    page: u32,
    revision: u64,
    plan: Plan,
    values: Vec<String>,
    bounds: &[RectPt],
) -> CoreResult<()> {
    let field = &plan.field;
    let list = field.kind == FieldKind::List;
    // Selected options in option order (a typed value of an editable combo has no index).
    let mut selected: Vec<(usize, String)> = values
        .iter()
        .filter_map(|v| {
            field
                .options
                .iter()
                .position(|o| &o.export == v)
                .map(|i| (i, v.clone()))
        })
        .collect();
    selected.sort_by_key(|(i, _)| *i);
    selected.dedup_by_key(|(i, _)| *i);
    let stored: Vec<String> = if list && !selected.is_empty() {
        selected.iter().map(|(_, v)| v.clone()).collect()
    } else {
        values.clone()
    };
    let label = |value: &str| {
        field
            .options
            .iter()
            .find(|o| o.export == value)
            .map_or_else(|| value.to_owned(), |o| o.label.clone())
    };
    let face = {
        let doc = &open
            .source_cache
            .as_ref()
            .expect("source() filled the cache")
            .doc;
        field_face(doc, field.da.as_deref().unwrap_or(b""))
    };
    let (size, color) = parse_default_appearance(field.da.as_deref().unwrap_or(b""));
    let color = color.map_or([0.0; 3], |c| c.map(|v| f32::from(v) / 255.0));
    let rows: Vec<(String, bool)> = if list {
        field
            .options
            .iter()
            .map(|o| (o.label.clone(), stored.contains(&o.export)))
            .collect()
    } else {
        Vec::new()
    };
    let shown: String = if list {
        rows.iter()
            .map(|(l, _)| l.as_str())
            .collect::<Vec<_>>()
            .join("")
    } else {
        stored.first().map(|v| label(v)).unwrap_or_default()
    };
    let style = TextStyle {
        size: size.unwrap_or(0.0),
        color,
        align: field.q,
        multiline: false,
        comb: None,
    };
    let list_size = size.filter(|s| *s > 0.0).unwrap_or(12.0);
    commit_annotation_edit(pdfium, open, page, revision, bounds, |doc, _| {
        let font = AnnotationFont::embed_face(doc, &clean(&shown), &face)?;
        for widget in &plan.widgets {
            let stream = if list {
                list_appearance(
                    &font,
                    widget.frame,
                    widget.rect,
                    &rows,
                    list_size,
                    color,
                    &widget.mk,
                )?
            } else {
                text_appearance(
                    &font,
                    widget.frame,
                    widget.rect,
                    &clean(&shown),
                    &style,
                    &widget.mk,
                )?
            };
            let normal = doc.add_object(stream);
            set_normal_appearance(doc, widget.id, normal)?;
        }
        let dict = doc
            .get_dictionary_mut(field.id)
            .map_err(|_| refused("that field is unreadable"))?;
        match stored.as_slice() {
            [] => {
                dict.remove(b"V");
            }
            [one] if !(list && field.flags & FF_MULTI_SELECT != 0) => {
                dict.set("V", text_string(one))
            }
            many => dict.set(
                "V",
                Object::Array(many.iter().map(|v| text_string(v)).collect()),
            ),
        }
        if list && !selected.is_empty() {
            dict.set(
                "I",
                Object::Array(
                    selected
                        .iter()
                        .map(|(i, _)| Object::Integer(*i as i64))
                        .collect(),
                ),
            );
        } else {
            dict.remove(b"I");
        }
        Ok(())
    })
}
