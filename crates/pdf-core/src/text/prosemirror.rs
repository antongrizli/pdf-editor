//! Validation and conversion from the editor's ProseMirror document format.

use std::ops::RangeInclusive;

use serde_json::{Map, Value};
use unicode_normalization::UnicodeNormalization;

use super::model::{Align, BlockContent, ParaKind, Paragraph, Run, RunStyle};
use crate::{CoreError, CoreResult};

pub const MAX_BLOCK_CHARS: usize = 10_000;
pub const FONT_SIZE_RANGE: RangeInclusive<f32> = 1.0..=500.0;

// Also bound the work done for empty paragraphs, empty text nodes, and lists.
const MAX_NODES: usize = 4 * MAX_BLOCK_CHARS;
const MAX_MARKS: usize = 4;
const MAX_STYLE_VALUE_BYTES: usize = 1024;

pub fn parse_doc(json: &Value, defaults: &RunStyle) -> CoreResult<BlockContent> {
    let kind = node_type(json)?;
    if kind != "doc" {
        return Err(unsupported(kind));
    }
    node_attrs(json, &[])?;
    let content = block_children(json)?;
    let mut parser = Parser {
        defaults,
        remaining_chars: MAX_BLOCK_CHARS,
        remaining_nodes: MAX_NODES,
    };
    let mut paragraphs = Vec::new();
    for node in content {
        match node_type(node)? {
            "paragraph" | "heading" => {
                paragraphs.push(parser.paragraph(node, ParaKind::Plain, 0)?)
            }
            "bulletList" | "orderedList" => parser.list(node, &mut paragraphs, 0)?,
            kind => return Err(unsupported(kind)),
        }
    }
    Ok(BlockContent { paragraphs })
}

/// Returns the first family name, without CSS quotes or simple escapes.
pub fn first_family(css_stack: &str) -> String {
    let mut chars = css_stack.trim_start().chars().peekable();
    let quote = chars.next_if(|c| matches!(c, '\'' | '"'));
    let mut family = String::new();
    while let Some(c) = chars.next() {
        if Some(c) == quote || (quote.is_none() && c == ',') {
            if quote.is_none() {
                family.truncate(family.trim_end().len());
            }
            return family;
        }
        if c == '\\' {
            let Some(escaped) = chars.next() else {
                return String::new();
            };
            family.push(escaped);
        } else {
            family.push(c);
        }
    }
    if quote.is_some() {
        return String::new();
    }
    family.truncate(family.trim_end().len());
    family
}

/// Outermost list plus three nested levels.
const MAX_LIST_LEVELS: u8 = 4;

struct Parser<'a> {
    defaults: &'a RunStyle,
    remaining_chars: usize,
    remaining_nodes: usize,
}

impl Parser<'_> {
    fn count_node(&mut self) -> CoreResult<()> {
        self.remaining_nodes = self
            .remaining_nodes
            .checked_sub(1)
            .ok_or_else(|| invalid("document has too many nodes"))?;
        Ok(())
    }

    fn list(&mut self, node: &Value, paragraphs: &mut Vec<Paragraph>, depth: u8) -> CoreResult<()> {
        if depth >= MAX_LIST_LEVELS {
            return Err(invalid("lists nest at most 4 levels deep"));
        }
        self.count_node()?;
        let kind = node_type(node)?;
        let ordered = kind == "orderedList";
        let attrs = node_attrs(node, if ordered { &["start"] } else { &[] })?;
        let items = block_children(node)?;
        if items.is_empty() {
            return Err(unsupported(kind));
        }
        let start = if ordered {
            let start = match attr(attrs, "start") {
                Some(value) => value
                    .as_u64()
                    .and_then(|number| u32::try_from(number).ok())
                    .ok_or_else(|| unsupported(kind))?,
                None => 1,
            };
            // block_children bounds the length well within u32.
            start
                .checked_add((items.len() - 1) as u32)
                .ok_or_else(|| unsupported(kind))?;
            Some(start)
        } else {
            None
        };
        for (index, item) in items.iter().enumerate() {
            self.count_node()?;
            expect_list_child(item, "listItem")?;
            node_attrs(item, &[])?;
            let Some((paragraph, nested)) = block_children(item)?.split_first() else {
                return Err(unsupported("listItem"));
            };
            expect_list_child(paragraph, "paragraph")?;
            let kind = start.map_or(ParaKind::Bullet, |start| ParaKind::Ordered {
                number: start + index as u32,
            });
            paragraphs.push(self.paragraph(paragraph, kind, depth)?);
            for child in nested {
                match node_type(child)? {
                    "bulletList" | "orderedList" => self.list(child, paragraphs, depth + 1)?,
                    _ => return Err(unsupported("listItem")),
                }
            }
        }
        Ok(())
    }

    fn paragraph(&mut self, node: &Value, mut kind: ParaKind, indent: u8) -> CoreResult<Paragraph> {
        self.count_node()?;
        let in_list = matches!(kind, ParaKind::Bullet | ParaKind::Ordered { .. });
        let heading = node_type(node)? == "heading";
        let attrs = node_attrs(
            node,
            if heading {
                &["level", "textAlign"]
            } else {
                &["textAlign"]
            },
        )?;
        let mut defaults = self.defaults.clone();
        if heading {
            let level = match attr(attrs, "level").and_then(Value::as_u64) {
                Some(level @ 1..=3) => level as u8,
                _ => return Err(unsupported("heading")),
            };
            kind = ParaKind::Heading { level };
            defaults.bold = true;
            defaults.size_pt *= match level {
                1 => 2.0,
                2 => 1.5,
                _ => 1.25,
            };
        }
        let align = match attr(attrs, "textAlign") {
            None => Align::Left,
            Some(value) => match value.as_str() {
                Some("left") => Align::Left,
                Some("center") => Align::Center,
                Some("right") => Align::Right,
                Some("justify") => Align::Justify,
                _ => return Err(unsupported(node_type(node)?)),
            },
        };
        let mut runs = Vec::new();
        for child in block_children(node)? {
            self.count_node()?;
            let text = match node_type(child)? {
                "text" => {
                    fields(child, &["type", "marks", "text"], "text")?;
                    child
                        .get("text")
                        .and_then(Value::as_str)
                        .ok_or_else(|| unsupported("text"))?
                }
                "hardBreak" => {
                    fields(child, &["type", "marks"], "hardBreak")?;
                    "\n"
                }
                "bulletList" | "orderedList" if in_list => return Err(nested_lists()),
                kind => return Err(unsupported(kind)),
            };
            let style = run_style(child, &defaults)?;
            let text = self.normalize_text(text)?;
            if !text.is_empty() {
                runs.push(Run { text, style });
            }
        }
        Ok(Paragraph {
            align,
            kind,
            indent,
            runs,
        })
    }

    fn normalize_text(&mut self, text: &str) -> CoreResult<String> {
        // Limit the size fed into NFC before it can buffer a long sequence of combining
        // characters. Count Unicode scalars, rather than bytes, in the resulting text.
        if text.chars().take(4 * self.remaining_chars + 1).count() > 4 * self.remaining_chars {
            return Err(invalid("text is too long"));
        }
        let mut normalized = String::new();
        for ch in text.nfc() {
            self.remaining_chars = self
                .remaining_chars
                .checked_sub(1)
                .ok_or_else(|| invalid("text is too long"))?;
            normalized.push(ch);
        }
        Ok(normalized)
    }
}

fn run_style(node: &Value, defaults: &RunStyle) -> CoreResult<RunStyle> {
    let mut style = RunStyle {
        underline: false,
        ..defaults.clone()
    };
    let mut seen = [false; MAX_MARKS];
    let (mut bold, mut italic) = (None, None);
    for mark in array(node, "marks")? {
        let kind = node_type(mark)?;
        let attrs = match kind {
            "textStyle" => &["fontFamily", "fontSize", "color", "bold", "italic"][..],
            _ => &[],
        };
        fields(mark, &["type", "attrs"], kind)?;
        let attrs = node_attrs(mark, attrs)?;
        let index = match kind {
            "bold" => {
                style.bold = true;
                0
            }
            "italic" => {
                style.italic = true;
                1
            }
            "underline" => {
                style.underline = true;
                2
            }
            "textStyle" => {
                apply_text_style(&mut style, attrs)?;
                bold = style_bool(attrs, "bold")?;
                italic = style_bool(attrs, "italic")?;
                3
            }
            _ => return Err(unsupported(kind)),
        };
        if std::mem::replace(&mut seen[index], true) {
            return Err(unsupported(kind));
        }
    }
    // An explicit mark takes precedence regardless of its position in the mark array.
    if !seen[0] {
        style.bold = bold.unwrap_or(style.bold);
    }
    if !seen[1] {
        style.italic = italic.unwrap_or(style.italic);
    }
    if !FONT_SIZE_RANGE.contains(&style.size_pt) {
        return Err(invalid("font size out of range"));
    }
    Ok(style)
}

fn apply_text_style(style: &mut RunStyle, attrs: Option<&Map<String, Value>>) -> CoreResult<()> {
    if let Some(css_family) = style_attr(attrs, "fontFamily")? {
        let family = first_family(css_family);
        if family.is_empty() {
            return Err(unsupported("textStyle"));
        }
        style.family = family;
        style.css_family = css_family.to_owned();
    }
    if let Some(size) = style_attr(attrs, "fontSize")? {
        style.size_pt = size
            .strip_suffix("pt")
            .and_then(|size| size.parse().ok())
            .ok_or_else(|| unsupported("textStyle"))?;
    }
    if let Some(color) = style_attr(attrs, "color")? {
        style.color = normalize_color(color).ok_or_else(|| unsupported("textStyle"))?;
    }
    Ok(())
}

fn style_bool(attrs: Option<&Map<String, Value>>, key: &str) -> CoreResult<Option<bool>> {
    attr(attrs, key)
        .map(|value| value.as_bool().ok_or_else(|| unsupported("textStyle")))
        .transpose()
}

fn style_attr<'a>(attrs: Option<&'a Map<String, Value>>, key: &str) -> CoreResult<Option<&'a str>> {
    attr(attrs, key)
        .map(|value| {
            value
                .as_str()
                .filter(|text| text.len() <= MAX_STYLE_VALUE_BYTES)
                .ok_or_else(|| unsupported("textStyle"))
        })
        .transpose()
}

fn normalize_color(color: &str) -> Option<String> {
    let color = color.trim();
    if let Some(hex) = color.strip_prefix('#') {
        if !hex.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        let hex = hex.to_ascii_lowercase();
        return match hex.len() {
            3 => Some(format!(
                "#{}",
                hex.chars().flat_map(|c| [c, c]).collect::<String>()
            )),
            6 => Some(format!("#{hex}")),
            _ => None,
        };
    }
    let mut channels = color.strip_prefix("rgb(")?.strip_suffix(')')?.split(',');
    let mut next = || {
        let value = channels.next()?.trim();
        if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        value.parse::<u8>().ok()
    };
    let [r, g, b] = [next()?, next()?, next()?];
    if channels.next().is_some() {
        return None;
    }
    Some(format!("#{r:02x}{g:02x}{b:02x}"))
}

fn expect_list_child(node: &Value, expected: &str) -> CoreResult<()> {
    match node_type(node)? {
        kind if kind == expected => Ok(()),
        "bulletList" | "orderedList" => Err(nested_lists()),
        kind => Err(unsupported(kind)),
    }
}

fn node_type(node: &Value) -> CoreResult<&str> {
    node.get("type")
        .and_then(Value::as_str)
        .ok_or_else(|| unsupported("unknown"))
}

fn block_children(node: &Value) -> CoreResult<&[Value]> {
    fields(node, &["type", "content", "attrs"], node_type(node)?)?;
    array(node, "content")
}

fn node_attrs<'a>(node: &'a Value, allowed: &[&str]) -> CoreResult<Option<&'a Map<String, Value>>> {
    match node.get("attrs") {
        None | Some(Value::Null) => Ok(None),
        Some(attrs) => {
            let kind = node_type(node)?;
            fields(attrs, allowed, kind).map(Some)
        }
    }
}

fn attr<'a>(attrs: Option<&'a Map<String, Value>>, key: &str) -> Option<&'a Value> {
    attrs?.get(key).filter(|value| !value.is_null())
}

fn fields<'a>(
    value: &'a Value,
    allowed: &[&str],
    kind: &str,
) -> CoreResult<&'a Map<String, Value>> {
    value
        .as_object()
        .filter(|object| object.keys().all(|key| allowed.contains(&key.as_str())))
        .ok_or_else(|| unsupported(kind))
}

fn array<'a>(node: &'a Value, key: &str) -> CoreResult<&'a [Value]> {
    match node.get(key) {
        None => Ok(&[]),
        Some(Value::Array(values)) if values.len() <= MAX_NODES => Ok(values),
        Some(Value::Array(_)) => Err(invalid("document has too many nodes")),
        _ => Err(unsupported(node_type(node)?)),
    }
}

fn nested_lists() -> CoreError {
    invalid("nested lists are not supported")
}

fn unsupported(kind: &str) -> CoreError {
    // The type label comes from request JSON and may be arbitrarily large.
    let kind = if !kind.is_empty()
        && kind.len() <= 64
        && kind
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        kind
    } else {
        "unknown"
    };
    CoreError::InvalidRequest(format!("unsupported content: {kind}"))
}

fn invalid(message: &str) -> CoreError {
    CoreError::InvalidRequest(message.to_owned())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn defaults() -> RunStyle {
        RunStyle {
            family: "Base".into(),
            css_family: "Base, serif".into(),
            size_pt: 10.0,
            bold: false,
            italic: false,
            underline: false,
            color: "#123456".into(),
        }
    }

    fn doc(blocks: Value) -> Value {
        json!({ "type": "doc", "content": blocks })
    }

    fn paragraph(inline: Value) -> Value {
        doc(json!([{ "type": "paragraph", "content": inline }]))
    }

    fn error(doc: &Value) -> String {
        match parse_doc(doc, &defaults()).unwrap_err() {
            CoreError::InvalidRequest(message) => message,
            other => panic!("expected InvalidRequest, got {other:?}"),
        }
    }

    #[test]
    fn text_style_can_clear_inherited_emphasis() {
        let default = RunStyle {
            bold: true,
            italic: true,
            ..defaults()
        };
        let parsed = parse_doc(
            &paragraph(json!([
                { "type": "text", "text": "regular", "marks": [
                    { "type": "textStyle", "attrs": { "bold": false, "italic": false } }
                ] },
                { "type": "text", "text": " bold", "marks": [
                    { "type": "bold" },
                    { "type": "textStyle", "attrs": { "bold": false } }
                ] }
            ])),
            &default,
        )
        .unwrap();
        let runs = &parsed.paragraphs[0].runs;
        assert!(!runs[0].style.bold && !runs[0].style.italic);
        assert!(runs[1].style.bold && runs[1].style.italic);
    }

    #[test]
    fn parses_marks_and_defaults() {
        let content = parse_doc(
            &paragraph(json!([
                {
                    "type": "text",
                    "text": "marked",
                    "marks": [
                        { "type": "bold" },
                        { "type": "italic" },
                        { "type": "underline" },
                        {
                            "type": "textStyle",
                            "attrs": {
                                "fontFamily": "\"Times New Roman\", serif",
                                "fontSize": "14pt",
                                "color": "rgb(255, 0, 0)"
                            }
                        }
                    ]
                },
                {
                    "type": "text",
                    "text": " unmarked",
                    "marks": [
                        { "type": "textStyle", "attrs": { "color": null } }
                    ]
                }
            ])),
            &defaults(),
        )
        .unwrap();
        assert_eq!(
            content.paragraphs[0].runs,
            [
                Run {
                    text: "marked".into(),
                    style: RunStyle {
                        family: "Times New Roman".into(),
                        css_family: "\"Times New Roman\", serif".into(),
                        size_pt: 14.0,
                        bold: true,
                        italic: true,
                        underline: true,
                        color: "#ff0000".into(),
                    }
                },
                Run {
                    text: " unmarked".into(),
                    style: defaults(),
                }
            ]
        );
    }

    #[test]
    fn parses_heading_and_lists() {
        let item = || {
            json!({
                "type": "listItem",
                "content": [{ "type": "paragraph", "attrs": { "textAlign": null } }]
            })
        };
        let content = parse_doc(
            &doc(json!([
                {
                    "type": "heading",
                    "attrs": { "level": 2, "textAlign": "center" },
                    "content": [
                        { "type": "text", "text": "Heading" },
                        {
                            "type": "text",
                            "text": "14pt",
                            "marks": [{ "type": "textStyle", "attrs": { "fontSize": "14pt" } }]
                        }
                    ]
                },
                { "type": "bulletList", "content": [item()] },
                { "type": "orderedList", "attrs": { "start": 3 }, "content": [item(), item()] },
                { "type": "orderedList", "content": [item()] }
            ])),
            &defaults(),
        )
        .unwrap();
        let paragraphs = content.paragraphs;
        let heading = &paragraphs[0];
        assert_eq!(heading.kind, ParaKind::Heading { level: 2 });
        assert_eq!(heading.align, Align::Center);
        assert_eq!(heading.runs[0].style.size_pt, 15.0);
        assert_eq!(heading.runs[1].style.size_pt, 14.0);
        assert!(heading.runs.iter().all(|run| run.style.bold));
        assert_eq!(paragraphs[1].kind, ParaKind::Bullet);
        assert_eq!(paragraphs[2].kind, ParaKind::Ordered { number: 3 });
        assert_eq!(paragraphs[3].kind, ParaKind::Ordered { number: 4 });
        assert_eq!(paragraphs[4].kind, ParaKind::Ordered { number: 1 });
    }

    #[test]
    fn hard_break_becomes_newline() {
        let content = parse_doc(
            &paragraph(json!([
                { "type": "text", "text": "a" },
                { "type": "hardBreak", "marks": [{ "type": "italic" }] },
                { "type": "text", "text": "b" }
            ])),
            &defaults(),
        )
        .unwrap();
        let runs = &content.paragraphs[0].runs;
        assert_eq!(
            runs.iter().map(|run| run.text.as_str()).collect::<String>(),
            "a\nb"
        );
        assert!(runs[1].style.italic);
    }

    #[test]
    fn rejects_unsupported_nodes_and_marks() {
        for kind in ["codeBlock", "blockquote", "horizontalRule", "image"] {
            assert_eq!(
                error(&doc(json!([{ "type": kind }]))),
                format!("unsupported content: {kind}"),
            );
        }
        for kind in ["strike", "link", "code"] {
            assert_eq!(
                error(&paragraph(json!([
                    { "type": "text", "text": "a", "marks": [{ "type": kind }] }
                ]))),
                format!("unsupported content: {kind}"),
            );
        }
    }

    #[test]
    fn bounds_unsupported_type_labels() {
        for kind in ["a".repeat(10_000), "bad\r\nlabel".to_owned()] {
            assert_eq!(
                error(&doc(json!([{ "type": kind }]))),
                "unsupported content: unknown",
            );
        }
    }

    fn item(text: &str, nested: Option<Value>) -> Value {
        let mut children = vec![json!({
            "type": "paragraph",
            "content": [{ "type": "text", "text": text }]
        })];
        children.extend(nested);
        json!({ "type": "listItem", "content": children })
    }

    fn list_of(kind: &str, items: Vec<Value>) -> Value {
        json!({ "type": kind, "content": items })
    }

    #[test]
    fn nested_lists_set_the_indent_and_restart_numbering() {
        let inner = list_of("orderedList", vec![item("A1", None), item("A2", None)]);
        let outer = list_of("bulletList", vec![item("A", Some(inner)), item("B", None)]);
        let parsed = parse_doc(&doc(json!([outer])), &defaults()).unwrap();
        let shape: Vec<_> = parsed
            .paragraphs
            .iter()
            .map(|p| (p.runs[0].text.as_str(), p.kind.clone(), p.indent))
            .collect();
        assert_eq!(
            shape,
            [
                ("A", ParaKind::Bullet, 0),
                ("A1", ParaKind::Ordered { number: 1 }, 1),
                ("A2", ParaKind::Ordered { number: 2 }, 1),
                ("B", ParaKind::Bullet, 0),
            ]
        );
    }

    #[test]
    fn plain_paragraphs_and_headings_have_no_indent() {
        let parsed = parse_doc(
            &paragraph(json!([{ "type": "text", "text": "x" }])),
            &defaults(),
        )
        .unwrap();
        assert_eq!(parsed.paragraphs[0].indent, 0);
    }

    #[test]
    fn lists_nest_four_levels_deep_and_no_further() {
        let nest = |depth: usize| {
            let mut list = list_of("bulletList", vec![item("leaf", None)]);
            for _ in 1..depth {
                list = list_of("bulletList", vec![item("x", Some(list))]);
            }
            doc(json!([list]))
        };
        let parsed = parse_doc(&nest(4), &defaults()).unwrap();
        assert_eq!(parsed.paragraphs.iter().map(|p| p.indent).max(), Some(3));
        assert_eq!(error(&nest(5)), "lists nest at most 4 levels deep");
    }

    #[test]
    fn rejects_list_items_that_start_with_a_list_and_other_invalid_items() {
        let list = |children| {
            doc(json!([{
                "type": "bulletList",
                "content": [{ "type": "listItem", "content": children }]
            }]))
        };
        assert_eq!(
            error(&list(json!([{ "type": "orderedList" }]))),
            "nested lists are not supported",
        );
        assert_eq!(
            error(&list(
                json!([{ "type": "paragraph" }, { "type": "heading" }])
            )),
            "unsupported content: listItem",
        );
        for children in [
            json!([]),
            json!([{ "type": "paragraph" }, { "type": "paragraph" }]),
        ] {
            assert_eq!(error(&list(children)), "unsupported content: listItem");
        }
        let item = json!({ "type": "listItem", "content": [{ "type": "paragraph" }] });
        assert_eq!(
            error(&doc(json!([{
                "type": "orderedList",
                "attrs": { "start": u32::MAX },
                "content": [item.clone(), item]
            }]))),
            "unsupported content: orderedList",
        );
    }

    #[test]
    fn rejects_heading_level_4() {
        assert_eq!(
            error(&doc(
                json!([{ "type": "heading", "attrs": { "level": 4 } }])
            )),
            "unsupported content: heading",
        );
    }

    #[test]
    fn rejects_size_out_of_range() {
        for size in ["0.5pt", "501pt", "NaNpt", "infpt"] {
            assert_eq!(
                error(&paragraph(json!([{
                    "type": "text",
                    "text": "a",
                    "marks": [{ "type": "textStyle", "attrs": { "fontSize": size } }]
                }]))),
                "font size out of range",
            );
        }
    }

    #[test]
    fn validates_colors() {
        for (value, expected) in [
            ("#AbC", Some("#aabbcc")),
            ("#0aB012", Some("#0ab012")),
            ("rgb(0, 128, 255)", Some("#0080ff")),
            ("#abcd", None),
            ("#abcdef00", None),
            ("#GGG", None),
            ("rgb(256, 0, 0)", None),
            ("rgb(1, 2, 3, 4)", None),
            ("red", None),
        ] {
            let doc = paragraph(json!([{
                "type": "text",
                "text": "a",
                "marks": [{ "type": "textStyle", "attrs": { "color": value } }]
            }]));
            match expected {
                Some(expected) => assert_eq!(
                    parse_doc(&doc, &defaults()).unwrap().paragraphs[0].runs[0]
                        .style
                        .color,
                    expected,
                ),
                None => assert_eq!(error(&doc), "unsupported content: textStyle"),
            }
        }
    }

    #[test]
    fn normalizes_nfc_and_rejects_too_long() {
        let text = "e\u{301}".repeat(MAX_BLOCK_CHARS);
        let doc = |extra: bool| {
            let mut nodes = vec![json!({ "type": "text", "text": text })];
            if extra {
                nodes.push(json!({ "type": "hardBreak" }));
            }
            paragraph(json!(nodes))
        };
        let result = parse_doc(&doc(false), &defaults()).unwrap();
        assert_eq!(
            result.paragraphs[0].runs[0].text,
            "é".repeat(MAX_BLOCK_CHARS)
        );
        assert_eq!(error(&doc(true)), "text is too long");
    }

    #[test]
    fn rejects_excessive_empty_nodes() {
        let empty = json!({ "type": "paragraph" });
        assert_eq!(
            error(&doc(json!(vec![empty; MAX_NODES + 1]))),
            "document has too many nodes",
        );
    }

    #[test]
    fn empty_doc_is_empty_content() {
        let content = parse_doc(&doc(json!([{ "type": "paragraph" }])), &defaults()).unwrap();
        assert_eq!(content.paragraphs.len(), 1);
        assert!(content.paragraphs[0].runs.is_empty());
    }

    #[test]
    fn first_family_examples() {
        for (stack, expected) in [
            (
                "\"Times New Roman\", \"Noto Serif\", serif",
                "Times New Roman",
            ),
            (" 'A, B', serif", "A, B"),
            ("unquoted name , serif", "unquoted name"),
            (r#""Font \"escaped\"", serif"#, r#"Font "escaped""#),
            ("serif", "serif"),
            ("", ""),
        ] {
            assert_eq!(first_family(stack), expected);
        }
    }
}
