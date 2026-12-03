//! A per-revision lopdf index of one page's text shows and fonts. Detection runs on PDFium;
//! this index ties each detected run to the one source instruction that draws it, so a block
//! is offered for editing only when the writer can find and rewrite all of its text.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;

use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Encoding, Object, ObjectId};
use unicode_normalization::{is_nfc, UnicodeNormalization};

use crate::{CoreError, CoreResult};

use super::content_stream::{decode_page_streams, operation_spans, page_streams, show_items};
use super::group::RunIn;
use super::source_position::{Glyph, Positions, TextPosition};

const MAX_STREAM_BYTES: usize = 16 * 1024 * 1024;
const MAX_WIDTH_UNITS: f32 = 10_000.0;
const DEFAULT_ASCENT_EM: f32 = 0.8;
const DEFAULT_DESCENT_EM: f32 = 0.2;
/// The marked-content tag the editor wraps around text it writes.
const EDITOR_TAG: &[u8] = b"PdfEditorBlock";

fn refused(message: &str) -> CoreError {
    CoreError::InvalidRequest(message.into())
}

fn parse_error(_: lopdf::Error) -> CoreError {
    // Parser diagnostics can contain arbitrary data from the PDF.
    refused("Cannot safely read or rewrite the PDF content stream")
}

pub(crate) struct SourceFont {
    /// The font's resource name on the page, as used by `Tf`.
    pub resource: Vec<u8>,
    pub base_font: String,
    pub kind: SourceFontKind,
    /// The embedded TrueType program (`FontFile2`), decompressed.
    pub program: Option<Vec<u8>>,
    #[cfg_attr(
        not(test),
        expect(dead_code, reason = "indexed with the font; nothing reads it yet")
    )]
    pub flags: u32,
    pub ascent_em: f32,
    /// A positive distance below the baseline.
    pub descent_em: f32,
    /// Every character this page's shows decode to in this font.
    pub seen: BTreeSet<char>,
}

pub(crate) enum SourceFontKind {
    Simple {
        codes: HashMap<char, u8>,
        widths_em: HashMap<u8, f32>,
    },
    Identity {
        /// Inverse ToUnicode; a character more than one code maps to is left out.
        codes: HashMap<char, u16>,
        widths_em: HashMap<u16, f32>,
        default_width_em: f32,
    },
    Type3,
    Unsupported(
        #[expect(
            dead_code,
            reason = "why the font is unsupported, kept for diagnostics"
        )]
        &'static str,
    ),
}

/// How a show instruction moves the pen before drawing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum ShowOperator {
    /// `Tj` or `TJ`: draws at the current position.
    Show,
    /// `'`: moves to the next line first.
    NextLine,
    /// `aw ac "`: sets word and character spacing, then moves to the next line.
    NextLineSpaced { word: f32, character: f32 },
}

pub(super) struct EditorSection {
    /// The complete marked-content section in the decoded stream containing its first show.
    pub span: Range<usize>,
    pub show_count: usize,
}

pub(crate) struct SourceShow {
    /// Index into `PageSource::streams`.
    pub stream: usize,
    /// Index of the instruction in the page's joined instruction sequence.
    pub op: usize,
    /// Byte range of the instruction, operands included, in the decoded `stream`. `None`
    /// when it cannot be located (after an inline image, or across two streams).
    pub span: Option<Range<usize>>,
    /// Index into `PageSource::fonts`.
    pub font: usize,
    /// The pen origin, when the preceding instructions determine it.
    pub position: Option<TextPosition>,
    /// The decoded text, NFC-normalised.
    pub text: String,
    /// Horizontal advance in unscaled text space, including horizontal scaling.
    pub advance: Option<f32>,
    /// The font size (the `Tf` operand) and horizontal scale in force, when known.
    pub text_scale: Option<(f32, f32)>,
    pub operator: ShowOperator,
    /// True when the next show in the same text object starts where this one ends,
    /// with no `Td`, `TD`, `Tm` or `T*` in between and no line move of its own.
    pub carries_pen: bool,
    /// Whether the writer can rewrite this show in place.
    pub supported: bool,
    /// Whether the show is drawn in a plain state: no clip, text rise, render mode, opaque
    /// graphics state or opaque marked content. Only such shows may be blanked.
    pub plain_state: bool,
    /// The id of the innermost `/PdfEditorBlock <</id n>> BDC` around the show.
    pub editor_mark: Option<i64>,
    /// Set on the first show of a complete, replaceable editor section.
    pub(super) editor_section: Option<EditorSection>,
    /// The tagged underline painted immediately after this show, if it owns one.
    pub(super) editor_underline: Option<Range<usize>>,
}

pub(crate) struct PageSource {
    pub page_id: ObjectId,
    pub streams: Vec<ObjectId>,
    pub fonts: Vec<SourceFont>,
    pub shows: Vec<SourceShow>,
    /// False when text objects, graphics states or marked content do not nest properly.
    pub balanced: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unmapped {
    NoShow,
    Ambiguous,
    PartialShow,
    Unsupported,
    Type3,
}

struct MarkedContent {
    editor_id: Option<i64>,
    op: usize,
    first_show: usize,
}

pub(crate) fn index_page(doc: &Document, page: u32) -> CoreResult<PageSource> {
    let page_id = doc
        .page_iter()
        .nth(page as usize)
        .ok_or_else(|| refused("The document snapshot has no matching page"))?;
    let (streams, _) = page_streams(doc, page_id)?;
    let (bytes, stream_ranges) = decode_page_streams(doc, &streams)?;
    let content = Content::decode_strict(&bytes).map_err(parse_error)?;
    let operations = &content.operations;
    // An unlocatable instruction only makes its shows unsupported.
    let spans =
        operation_spans(&bytes, operations).unwrap_or_else(|_| vec![None; operations.len()]);
    let page_fonts = doc.get_page_fonts(page_id).map_err(parse_error)?;
    let mut positions = Positions::new(plain_graphics_states(doc, page_id));

    let mut fonts = Vec::new();
    let mut encodings: Vec<Option<Encoding>> = Vec::new();
    let mut by_name = HashMap::new();
    let mut font: Option<usize> = None;
    let mut saved_fonts = Vec::new();
    let mut marks: Vec<MarkedContent> = Vec::new();
    let mut in_text = false;
    let mut balanced = true;
    let mut shows: Vec<SourceShow> = Vec::new();
    // The last show whose end position the next `Tj`/`TJ` would start from.
    let mut pen_from: Option<usize> = None;

    for (index, operation) in operations.iter().enumerate() {
        let shown = positions.observe(operation)?;
        match (operation.operator.as_str(), operation.operands.as_slice()) {
            ("q", []) => saved_fonts.push(font),
            ("Q", []) => match saved_fonts.pop() {
                Some(saved) => font = saved,
                None => balanced = false,
            },
            ("BT", []) => {
                balanced &= !in_text;
                in_text = true;
                pen_from = None;
            }
            ("ET", []) => {
                balanced &= in_text;
                in_text = false;
                pen_from = None;
            }
            ("Td" | "TD" | "Tm" | "T*", _) => pen_from = None,
            ("BMC" | "BDC", operands) => marks.push(MarkedContent {
                editor_id: match (operation.operator.as_str(), operands) {
                    ("BDC", [Object::Name(tag), properties]) => editor_mark(tag, properties),
                    _ => None,
                },
                op: index,
                first_show: shows.len(),
            }),
            ("EMC", []) => match marks.pop() {
                Some(mark) => {
                    if mark.editor_id.is_some() {
                        let show_count = shows.len() - mark.first_show;
                        if let Some(first) = shows.get(mark.first_show) {
                            if let Some((section, underlines)) = editor_section(
                                mark.op,
                                index,
                                show_count,
                                operations,
                                &spans,
                                &stream_ranges,
                                first.stream,
                            ) {
                                shows[mark.first_show].editor_section = Some(section);
                                for (show, underline) in
                                    shows[mark.first_show..].iter_mut().zip(underlines)
                                {
                                    if underline {
                                        // The recognised suffix is ET / BMC / re / f / EMC.
                                        show.editor_underline = spans[show.op + 2]
                                            .as_ref()
                                            .zip(spans[show.op + 5].as_ref())
                                            .and_then(|(begin, end)| {
                                                locate_span(&stream_ranges, begin.start..end.end)
                                            })
                                            .filter(|(stream, _)| *stream == show.stream)
                                            .map(|(_, span)| span);
                                    }
                                }
                            }
                        }
                    }
                }
                None => balanced = false,
            },
            ("Tf", [Object::Name(name), _]) => {
                let next = *by_name.entry(name.clone()).or_insert_with(|| {
                    let (source, encoding) = match page_fonts.get(name) {
                        Some(dictionary) => read_font(doc, name, dictionary),
                        None => (placeholder(name, "missing"), None),
                    };
                    fonts.push(source);
                    encodings.push(encoding);
                    fonts.len() - 1
                });
                font = Some(next);
            }
            ("Tj" | "TJ" | "'" | "\"", _) if in_text => {
                let font = *font.get_or_insert_with(|| {
                    fonts.push(placeholder(b"", "no font"));
                    encodings.push(None);
                    fonts.len() - 1
                });
                let items = show_items(operation);
                let text = items.and_then(|items| decode(encodings[font].as_ref(), items));
                let advance = match items.and_then(|items| glyphs(&fonts[font].kind, items)) {
                    Some(glyphs) => positions.advance(glyphs),
                    None => {
                        positions.forget_advance();
                        None
                    }
                };
                let located = spans[index]
                    .as_ref()
                    .and_then(|span| locate_span(&stream_ranges, span.clone()));
                if let Some(text) = &text {
                    fonts[font].seen.extend(text.chars());
                }
                let plain_state = shown.as_ref().is_some_and(|shown| shown.supported);
                let supported = plain_state
                    && matches!(operation.operator.as_str(), "Tj" | "TJ")
                    && text.is_some()
                    && located.is_some()
                    && matches!(
                        fonts[font].kind,
                        SourceFontKind::Simple { .. } | SourceFontKind::Identity { .. }
                    );
                let (stream, span) = match located {
                    Some((stream, span)) => (stream, Some(span)),
                    None => (0, None),
                };
                let operator = match (operation.operator.as_str(), operation.operands.as_slice()) {
                    ("'", _) => ShowOperator::NextLine,
                    // `observe` has refused a `"` without two finite numbers already.
                    ("\"", [word, character, ..]) => ShowOperator::NextLineSpaced {
                        word: word.as_float().map_err(parse_error)?,
                        character: character.as_float().map_err(parse_error)?,
                    },
                    _ => ShowOperator::Show,
                };
                if operator == ShowOperator::Show {
                    if let Some(previous) = pen_from {
                        shows[previous].carries_pen = true;
                    }
                }
                pen_from = Some(shows.len());
                shows.push(SourceShow {
                    stream,
                    op: index,
                    span,
                    font,
                    position: shown.map(|shown| shown.position),
                    text: text.map(|text| text.nfc().collect()).unwrap_or_default(),
                    advance,
                    text_scale: positions.text_scale(),
                    operator,
                    carries_pen: false,
                    supported,
                    plain_state,
                    editor_mark: marks.iter().rev().find_map(|mark| mark.editor_id),
                    editor_section: None,
                    editor_underline: None,
                });
            }
            _ => {}
        }
    }
    balanced &= !in_text && saved_fonts.is_empty() && marks.is_empty() && positions.balanced();
    Ok(PageSource {
        page_id,
        streams,
        fonts,
        shows,
        balanced,
    })
}

fn locate_span(
    stream_ranges: &[Range<usize>],
    span: Range<usize>,
) -> Option<(usize, Range<usize>)> {
    let stream = stream_ranges.partition_point(|range| range.end <= span.start);
    let range = stream_ranges.get(stream)?;
    (range.start <= span.start && span.end <= range.end)
        .then(|| (stream, span.start - range.start..span.end - range.start))
}

fn editor_section(
    start: usize,
    end: usize,
    show_count: usize,
    operations: &[Operation],
    spans: &[Option<Range<usize>>],
    stream_ranges: &[Range<usize>],
    first_stream: usize,
) -> Option<(EditorSection, Vec<bool>)> {
    let start_byte = spans[start].as_ref()?.start;
    let end_byte = spans[end].as_ref()?.end;
    let (stream, span) = locate_span(stream_ranges, start_byte..end_byte)?;
    if stream != first_stream {
        return None;
    }
    let underlines = editor_instructions(&operations[start + 1..end])?;
    if underlines.len() != show_count {
        return None;
    }
    Some((EditorSection { span, show_count }, underlines))
}

/// A marker supplied by the PDF does not own arbitrary instructions. The writer emits one
/// self-positioned text object per run, followed by an optional tagged underline rectangle.
fn editor_instructions(operations: &[Operation]) -> Option<Vec<bool>> {
    let mut operations = operations.iter().peekable();
    let mut underlines = Vec::new();
    while let Some(operation) = operations.next() {
        if operation.operator != "BT"
            || !["Tf", "rg", "Tm"]
                .into_iter()
                .all(|expected| operations.next().is_some_and(|op| op.operator == expected))
            || !operations
                .next()
                .is_some_and(|op| matches!(op.operator.as_str(), "Tj" | "TJ"))
            || !operations.next().is_some_and(|op| op.operator == "ET")
        {
            return None;
        }
        let underline = operations
            .next_if(|op| {
                op.operator == "BMC"
                    && matches!(op.operands.as_slice(),
                [Object::Name(tag)] if tag == b"PdfEditorUnderline")
            })
            .is_some();
        if underline {
            let rect = operations.next()?;
            let [x, y, w, h] = rect.operands.as_slice() else {
                return None;
            };
            if rect.operator != "re"
                || ![x, y, w, h]
                    .iter()
                    .all(|n| n.as_float().is_ok_and(f32::is_finite))
                || w.as_float().ok()? <= 0.0
                || h.as_float().ok()? <= 0.0
                || !["f", "EMC"].into_iter().all(|name| {
                    operations
                        .next()
                        .is_some_and(|op| op.operator == name && op.operands.is_empty())
                })
            {
                return None;
            }
        }
        underlines.push(underline);
    }
    Some(underlines)
}

/// True when the run's characters are the characters a user edits: no decomposed marks that
/// NFC would compose and no ligature presentation forms such as U+FB01.
pub(super) fn is_editable_text(text: &str) -> bool {
    is_nfc(text)
        && !text
            .chars()
            .any(|ch| ('\u{fb00}'..='\u{fb4f}').contains(&ch))
}

pub(super) fn normalised(text: &str) -> String {
    text.nfc()
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The one supported source show for each run, in run order.
pub(super) fn shows_for_runs(source: &PageSource, runs: &[&RunIn]) -> Result<Vec<usize>, Unmapped> {
    if !source.balanced {
        return Err(Unmapped::Unsupported);
    }
    let mut found = Vec::with_capacity(runs.len());
    for run in runs {
        if !is_editable_text(&run.run.text) {
            return Err(Unmapped::Unsupported);
        }
        let wanted = normalised(&run.run.text);
        let at: Vec<usize> = source
            .shows
            .iter()
            .enumerate()
            .filter(|(_, show)| {
                show.position
                    .is_some_and(|position| run.position.matches(position))
            })
            .map(|(index, _)| index)
            .collect();
        let exact: Vec<usize> = at
            .iter()
            .copied()
            .filter(|&index| normalised(&source.shows[index].text) == wanted)
            .collect();
        let index = match exact.as_slice() {
            [index] => *index,
            [] if at.iter().any(|&index| {
                let text = normalised(&source.shows[index].text);
                text.len() > wanted.len() && text.contains(&wanted)
            }) =>
            {
                return Err(Unmapped::PartialShow)
            }
            [] => return Err(Unmapped::NoShow),
            _ => return Err(Unmapped::Ambiguous),
        };
        let show = &source.shows[index];
        if matches!(source.fonts[show.font].kind, SourceFontKind::Type3) {
            return Err(Unmapped::Type3);
        }
        if !show.supported {
            return Err(Unmapped::Unsupported);
        }
        if found.contains(&index) {
            // Two runs share one instruction, so each owns only part of it.
            return Err(Unmapped::PartialShow);
        }
        found.push(index);
    }
    Ok(found)
}

fn editor_mark(tag: &[u8], properties: &Object) -> Option<i64> {
    if tag != EDITOR_TAG {
        return None;
    }
    properties.as_dict().ok()?.get(b"id").ok()?.as_i64().ok()
}

fn decode(encoding: Option<&Encoding>, items: &[Object]) -> Option<String> {
    let encoding = encoding?;
    let mut text = String::new();
    for bytes in items.iter().filter_map(|item| item.as_str().ok()) {
        encoding.write_to_string(bytes, &mut text).ok()?;
    }
    Some(text)
}

fn glyphs(kind: &SourceFontKind, items: &[Object]) -> Option<Vec<Glyph>> {
    let mut glyphs = Vec::new();
    for item in items {
        match item {
            Object::String(bytes, _) => match kind {
                SourceFontKind::Simple { widths_em, .. } => {
                    glyphs.extend(bytes.iter().map(|byte| Glyph::Code {
                        width_em: widths_em.get(byte).copied(),
                        word_space: *byte == b' ',
                    }))
                }
                SourceFontKind::Identity {
                    widths_em,
                    default_width_em,
                    ..
                } => {
                    if bytes.len() % 2 != 0 {
                        return None;
                    }
                    glyphs.extend(bytes.as_chunks::<2>().0.iter().map(|pair| {
                        let code = u16::from_be_bytes(*pair);
                        Glyph::Code {
                            width_em: Some(*widths_em.get(&code).unwrap_or(default_width_em)),
                            word_space: false,
                        }
                    }))
                }
                SourceFontKind::Type3 | SourceFontKind::Unsupported(_) => return None,
            },
            item => glyphs.push(Glyph::Adjust(item.as_float().ok()?)),
        }
    }
    Some(glyphs)
}

fn placeholder(resource: &[u8], why: &'static str) -> SourceFont {
    SourceFont {
        resource: resource.to_vec(),
        base_font: String::new(),
        kind: SourceFontKind::Unsupported(why),
        program: None,
        flags: 0,
        ascent_em: DEFAULT_ASCENT_EM,
        descent_em: DEFAULT_DESCENT_EM,
        seen: BTreeSet::new(),
    }
}

fn name<'a>(doc: &'a Document, dictionary: &'a Dictionary, key: &[u8]) -> Option<&'a [u8]> {
    dictionary.get_deref(key, doc).ok()?.as_name().ok()
}

fn number(doc: &Document, dictionary: &Dictionary, key: &[u8]) -> Option<f32> {
    dictionary
        .get_deref(key, doc)
        .ok()?
        .as_float()
        .ok()
        .filter(|value| value.is_finite())
}

fn width_em(doc: &Document, object: &Object) -> Option<f32> {
    let units = doc.dereference(object).ok()?.1.as_float().ok()?;
    (0.0..=MAX_WIDTH_UNITS)
        .contains(&units)
        .then_some(units / 1000.0)
}

fn read_font<'a>(
    doc: &'a Document,
    resource: &[u8],
    dictionary: &'a Dictionary,
) -> (SourceFont, Option<Encoding<'a>>) {
    let subtype = name(doc, dictionary, b"Subtype").unwrap_or_default();
    // A composite font's metrics and program live in its descendant.
    let descendant = (subtype == b"Type0")
        .then(|| {
            let fonts = dictionary
                .get_deref(b"DescendantFonts", doc)
                .ok()?
                .as_array()
                .ok()?;
            let [font] = fonts.as_slice() else {
                return None;
            };
            doc.dereference(font).ok()?.1.as_dict().ok()
        })
        .flatten();
    let metrics = descendant.unwrap_or(dictionary);
    let descriptor = metrics
        .get_deref(b"FontDescriptor", doc)
        .and_then(Object::as_dict)
        .ok();
    let metric = |key: &[u8]| {
        descriptor
            .and_then(|descriptor| number(doc, descriptor, key))
            .filter(|value| *value != 0.0)
    };
    let program = descriptor.and_then(|descriptor| {
        descriptor
            .get_deref(b"FontFile2", doc)
            .and_then(Object::as_stream)
            .ok()?
            .get_plain_content_with_limit(MAX_STREAM_BYTES)
            .ok()
    });
    let encoding = dictionary
        .get_font_encoding_with_limit(doc, MAX_STREAM_BYTES)
        .ok()
        // An unknown named encoding cannot decode anything.
        .filter(|encoding| encoding.bytes_to_string(b" ").is_ok());

    let kind = match subtype {
        b"Type1" | b"MMType1" | b"TrueType" => match &encoding {
            Some(encoding) => simple_kind(doc, dictionary, descriptor, encoding),
            None => SourceFontKind::Unsupported("encoding"),
        },
        b"Type0" => match (&encoding, descendant) {
            (Some(encoding @ Encoding::UnicodeMapEncoding(_)), Some(descendant))
                if name(doc, dictionary, b"Encoding") == Some(b"Identity-H") =>
            {
                identity_kind(doc, descendant, encoding)
            }
            _ => SourceFontKind::Unsupported("Type0"),
        },
        b"Type3" => SourceFontKind::Type3,
        b"Type1C" | b"CIDFontType0" | b"CIDFontType2" => SourceFontKind::Unsupported("CIDFont"),
        _ => SourceFontKind::Unsupported("unknown"),
    };
    let source = SourceFont {
        resource: resource.to_vec(),
        base_font: name(doc, dictionary, b"BaseFont")
            .map(|name| String::from_utf8_lossy(name).into_owned())
            .unwrap_or_default(),
        kind,
        program,
        flags: descriptor
            .and_then(|descriptor| descriptor.get_deref(b"Flags", doc).ok()?.as_i64().ok())
            .and_then(|flags| u32::try_from(flags).ok())
            .unwrap_or(0),
        ascent_em: metric(b"Ascent").map_or(DEFAULT_ASCENT_EM, |ascent| ascent.abs() / 1000.0),
        descent_em: metric(b"Descent").map_or(DEFAULT_DESCENT_EM, |descent| descent.abs() / 1000.0),
        seen: BTreeSet::new(),
    };
    (source, encoding)
}

fn simple_kind(
    doc: &Document,
    font: &Dictionary,
    descriptor: Option<&Dictionary>,
    encoding: &Encoding,
) -> SourceFontKind {
    let mut codes = HashMap::new();
    for code in 0..=u8::MAX {
        let Ok(text) = encoding.bytes_to_string(&[code]) else {
            continue;
        };
        let mut chars = text.chars();
        if let (Some(ch), None) = (chars.next(), chars.next()) {
            if ch != char::REPLACEMENT_CHARACTER {
                codes.entry(ch).or_insert(code);
            }
        }
    }
    let mut widths_em = HashMap::new();
    let first = number(doc, font, b"FirstChar").and_then(|first| {
        (first.fract() == 0.0 && (0.0..=255.0).contains(&first)).then_some(first as u8)
    });
    if let (Some(first), Ok(widths)) = (
        first,
        font.get_deref(b"Widths", doc).and_then(Object::as_array),
    ) {
        for (code, width) in (first..=u8::MAX).zip(widths) {
            if let Some(width) = width_em(doc, width) {
                widths_em.insert(code, width);
            }
        }
    }
    // A standard Type 1 font can omit its Widths array. Explicit advances always win. Symbol
    // and ZapfDingbats are left out: their glyphs sit at built-in codes, so the code-to-character
    // map above (Standard or the font's /Encoding) would look up the wrong AFM advances.
    let base = name(doc, font, b"BaseFont").and_then(|v| std::str::from_utf8(v).ok());
    if !font.has(b"Widths")
        && !matches!(base, Some("Symbol" | "ZapfDingbats"))
        && name(doc, font, b"Subtype") == Some(b"Type1")
        && descriptor
            .is_none_or(|d| !d.has(b"FontFile") && !d.has(b"FontFile2") && !d.has(b"FontFile3"))
    {
        if let Some(base) = base {
            for (&ch, &code) in &codes {
                if let Some(width) = super::standard_widths::width(base, ch) {
                    widths_em.insert(code, width);
                }
            }
        }
    }
    if let Some(missing) =
        descriptor.and_then(|descriptor| width_em(doc, descriptor.get(b"MissingWidth").ok()?))
    {
        for code in 0..=u8::MAX {
            widths_em.entry(code).or_insert(missing);
        }
    }
    SourceFontKind::Simple { codes, widths_em }
}

fn identity_kind(doc: &Document, descendant: &Dictionary, encoding: &Encoding) -> SourceFontKind {
    // lopdf does not export the CMap type, so it is reached through the encoding.
    let Encoding::UnicodeMapEncoding(cmap) = encoding else {
        return SourceFontKind::Unsupported("Type0");
    };
    let mut inverse: HashMap<char, Option<u16>> = HashMap::new();
    for (range, _) in cmap.bf_ranges[1].iter() {
        for code in range.clone() {
            let Ok(code) = u16::try_from(code) else {
                break;
            };
            let Some(units) = cmap.get(u32::from(code), 2) else {
                continue;
            };
            let mut chars = char::decode_utf16(units);
            if let (Some(Ok(ch)), None) = (chars.next(), chars.next()) {
                inverse
                    .entry(ch)
                    .and_modify(|unique| *unique = None)
                    .or_insert(Some(code));
            }
        }
    }
    let codes = inverse
        .into_iter()
        .filter_map(|(ch, code)| Some((ch, code?)))
        .collect();

    let default_width_em = descendant
        .get(b"DW")
        .ok()
        .and_then(|width| width_em(doc, width))
        .unwrap_or(1.0);
    let mut widths_em = HashMap::new();
    if let Ok(array) = descendant.get_deref(b"W", doc).and_then(Object::as_array) {
        let cid =
            |object: &Object| u16::try_from(doc.dereference(object).ok()?.1.as_i64().ok()?).ok();
        let mut index = 0;
        while let Some(first) = array.get(index).and_then(cid) {
            match array.get(index + 1).map(|next| doc.dereference(next)) {
                Some(Ok((_, Object::Array(widths)))) => {
                    for (code, width) in (first..=u16::MAX).zip(widths) {
                        if let Some(width) = width_em(doc, width) {
                            widths_em.insert(code, width);
                        }
                    }
                    index += 2;
                }
                Some(Ok((_, last))) => {
                    let (Some(last), Some(width)) = (
                        cid(last),
                        array.get(index + 2).and_then(|width| width_em(doc, width)),
                    ) else {
                        break;
                    };
                    for code in first..=last {
                        widths_em.insert(code, width);
                    }
                    index += 3;
                }
                _ => break,
            }
        }
    }
    SourceFontKind::Identity {
        codes,
        widths_em,
        default_width_em,
    }
}

/// The page's `/ExtGState` resources that only set line style, rendering intent, overprint,
/// opaque alpha or the normal blend mode. Any other entry (a font, soft mask, transfer
/// function, transparency…) can change how text looks, so its use stays opaque.
fn plain_graphics_states(doc: &Document, page: ObjectId) -> HashSet<Vec<u8>> {
    let Ok((direct, ids)) = doc.get_page_resources(page) else {
        return HashSet::new();
    };
    let mut states = HashMap::new();
    for resources in direct
        .into_iter()
        .chain(ids.iter().filter_map(|id| doc.get_dictionary(*id).ok()))
    {
        let Ok(dictionary) = resources
            .get_deref(b"ExtGState", doc)
            .and_then(Object::as_dict)
        else {
            continue;
        };
        for (name, state) in dictionary.iter() {
            // As with fonts, the nearest resource dictionary wins.
            states.entry(name.clone()).or_insert_with(|| {
                doc.dereference(state)
                    .ok()
                    .and_then(|(_, state)| state.as_dict().ok())
                    .is_some_and(|state| is_plain_state(doc, state))
            });
        }
    }
    states
        .into_iter()
        .filter_map(|(name, plain)| plain.then_some(name))
        .collect()
}

fn is_plain_state(doc: &Document, state: &Dictionary) -> bool {
    state.iter().all(|(key, value)| {
        let value = match doc.dereference(value) {
            Ok((_, value)) => value,
            Err(_) => return false,
        };
        match key.as_slice() {
            b"Type" | b"LW" | b"LC" | b"LJ" | b"ML" | b"D" | b"RI" | b"FL" | b"SM" | b"SA"
            | b"OP" | b"op" | b"OPM" => true,
            b"CA" | b"ca" => value.as_float().is_ok_and(|alpha| alpha == 1.0),
            b"BM" => matches!(value.as_name(), Ok(b"Normal" | b"Compatible")),
            b"SMask" => value.as_name().is_ok_and(|mask| mask == b"None"),
            b"AIS" => matches!(value, Object::Boolean(false)),
            _ => false,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Run, RunStyle};
    use lopdf::{dictionary, Stream};

    fn page_with(font: impl FnOnce(&mut Document) -> Dictionary, content: &[u8]) -> Document {
        let mut doc = Document::with_version("1.7");
        let pages = doc.new_object_id();
        let font = font(&mut doc);
        let font = doc.add_object(font);
        let contents = doc.add_object(Stream::new(dictionary! {}, content.to_vec()));
        let page = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! {
                "Font" => dictionary! { "F1" => font },
                "ExtGState" => dictionary! {
                    "Plain" => dictionary! { "Type" => "ExtGState", "CA" => 1, "ca" => 1, "BM" => "Normal" },
                    "Faded" => dictionary! { "Type" => "ExtGState", "ca" => 0.5 },
                },
            },
            "Contents" => contents,
        });
        doc.objects.insert(
            pages,
            Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1,
            }),
        );
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        doc.trailer.set("Root", catalog);
        doc
    }

    fn helvetica_with_widths(_: &mut Document) -> Dictionary {
        let mut widths = vec![Object::Integer(0); 3];
        widths[0] = 667.into();
        widths[1] = 667.into();
        widths[2] = 722.into();
        dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
            "Encoding" => "WinAnsiEncoding", "FirstChar" => 65, "LastChar" => 67, "Widths" => widths,
        }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-4
    }

    #[test]
    fn indexes_simple_font_codes_widths_and_positions() {
        let doc = page_with(
            helvetica_with_widths,
            b"/Plain gs BT /F1 10 Tf 72 700 Td (AB) Tj [(C) -500] TJ (A) ' ET",
        );
        let source = index_page(&doc, 0).unwrap();
        assert!(source.balanced);
        assert_eq!(source.fonts.len(), 1);
        let font = &source.fonts[0];
        assert_eq!(font.resource, b"F1");
        assert_eq!(font.base_font, "Helvetica");
        assert_eq!(font.seen, BTreeSet::from(['A', 'B', 'C']));
        assert!((font.ascent_em, font.descent_em) == (0.8, 0.2));
        let SourceFontKind::Simple { codes, widths_em } = &font.kind else {
            panic!("simple font expected");
        };
        assert_eq!(codes[&'A'], 65);
        assert_eq!(codes[&'é'], 0xe9);
        assert!(close(widths_em[&65], 0.667) && close(widths_em[&67], 0.722));
        assert!(!widths_em.contains_key(&68));

        let [first, second, third] = source.shows.as_slice() else {
            panic!("three shows expected");
        };
        assert_eq!(first.text, "AB");
        assert!(first.supported && second.supported && !third.supported);
        assert_eq!(
            first.position,
            Some(TextPosition {
                x: 72.0,
                y: 700.0,
                size: 10.0
            })
        );
        assert!(close(first.advance.unwrap(), 13.34));
        let second_position = second.position.unwrap();
        assert!(close(second_position.x, 85.34), "{second_position:?}");
        assert!(close(second.advance.unwrap(), 7.22 + 5.0));
        assert_eq!((first.stream, first.op), (0, 4));
        let decoded = doc
            .get_object(source.streams[0])
            .and_then(Object::as_stream)
            .unwrap()
            .get_plain_content()
            .unwrap();
        assert_eq!(&decoded[first.span.clone().unwrap()], b"(AB) Tj");
        assert_eq!(&decoded[second.span.clone().unwrap()], b"[(C) -500] TJ");
        assert_eq!(first.editor_mark, None);
    }

    fn core_14_widths(base: &str, encoding: Option<&str>) -> HashMap<u8, f32> {
        let base = base.to_owned();
        let encoding = encoding.map(str::to_owned);
        let doc = page_with(
            move |_| {
                let mut font = dictionary! {
                    "Type" => "Font", "Subtype" => "Type1", "BaseFont" => base.as_str(),
                };
                if let Some(encoding) = encoding {
                    font.set("Encoding", encoding.as_str());
                }
                font
            },
            b"BT /F1 10 Tf 72 700 Td (1a) Tj ET",
        );
        let source = index_page(&doc, 0).unwrap();
        let SourceFontKind::Simple { widths_em, .. } = &source.fonts[0].kind else {
            panic!("simple font expected");
        };
        widths_em.clone()
    }

    #[test]
    fn symbolic_core_14_fonts_get_no_afm_widths() {
        // Their glyphs sit at built-in codes, so a Standard or WinAnsi code-to-character map
        // would look up the wrong AFM advances.
        assert!(close(
            core_14_widths("Helvetica", Some("WinAnsiEncoding"))[&b'1'],
            0.556
        ));
        for (base, encoding) in [
            ("Symbol", Some("WinAnsiEncoding")),
            ("Symbol", None),
            ("ZapfDingbats", Some("WinAnsiEncoding")),
            ("ZapfDingbats", None),
        ] {
            let widths = core_14_widths(base, encoding);
            assert!(widths.is_empty(), "{base} {encoding:?}: {widths:?}");
        }
    }

    #[test]
    fn opaque_graphics_state_makes_shows_unsupported() {
        let doc = page_with(
            helvetica_with_widths,
            b"/Faded gs BT /F1 10 Tf 72 700 Td (AB) Tj ET",
        );
        let source = index_page(&doc, 0).unwrap();
        assert!(!source.shows[0].supported);
    }

    fn identity(doc: &mut Document) -> Dictionary {
        let cmap = b"/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
            /CIDSystemInfo\n<</Registry (Adobe)\n/Ordering (UCS)\n/Supplement 0\n>> def\n\
            /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
            1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n\
            3 beginbfchar\n<0001> <0041>\n<0002> <0042>\n<0003> <0041>\nendbfchar\n\
            1 beginbfrange\n<0010> <0011> <0430>\nendbfrange\n\
            endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n";
        let to_unicode = doc.add_object(Stream::new(dictionary! {}, cmap.to_vec()));
        let descriptor = doc.add_object(dictionary! {
            "Type" => "FontDescriptor", "FontName" => "Noto", "Flags" => 32,
            "Ascent" => 1069, "Descent" => -293,
        });
        let descendant = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => "Noto",
            "FontDescriptor" => descriptor, "DW" => 1000,
            "W" => vec![1.into(), vec![500.into(), 600.into()].into(), 16.into(), 17.into(), 550.into()],
        });
        dictionary! {
            "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "Noto",
            "Encoding" => "Identity-H", "DescendantFonts" => vec![descendant.into()],
            "ToUnicode" => to_unicode,
        }
    }

    #[test]
    fn indexes_identity_h_font_through_to_unicode_and_w() {
        let doc = page_with(
            identity,
            b"BT /F1 10 Tf 0 0 Td <00010002> Tj <00100011> Tj <0004> Tj ET",
        );
        let source = index_page(&doc, 0).unwrap();
        let font = &source.fonts[0];
        assert_eq!(font.flags, 32);
        assert!(close(font.ascent_em, 1.069) && close(font.descent_em, 0.293));
        let SourceFontKind::Identity {
            codes,
            widths_em,
            default_width_em,
        } = &font.kind
        else {
            panic!("identity font expected");
        };
        // Two codes decode to 'A', so 'A' has no unique code to write with.
        assert_eq!(codes.get(&'A'), None);
        assert_eq!(codes[&'B'], 2);
        assert_eq!(codes[&'а'], 0x10);
        assert_eq!(codes[&'б'], 0x11);
        assert!(close(widths_em[&1], 0.5) && close(widths_em[&2], 0.6));
        assert!(close(widths_em[&16], 0.55) && close(widths_em[&17], 0.55));
        assert!(close(*default_width_em, 1.0));
        assert_eq!(source.shows[0].text, "AB");
        assert_eq!(source.shows[1].text, "аб");
        assert!(source.shows[0].supported);
        assert!(close(source.shows[0].advance.unwrap(), 11.0));
        assert!(close(source.shows[1].position.unwrap().x, 11.0));
        // An unmapped code still has the default width.
        assert!(close(source.shows[2].position.unwrap().x, 22.0));
        assert!(close(source.shows[2].advance.unwrap(), 10.0));
    }

    #[test]
    fn type3_font_is_reported() {
        let doc = page_with(
            |_| {
                dictionary! {
                    "Type" => "Font", "Subtype" => "Type3",
                    "FontMatrix" => vec![0.001.into(), 0.into(), 0.into(), 0.001.into(), 0.into(), 0.into()],
                    "Encoding" => dictionary! { "Differences" => vec![65.into(), Object::Name(b"A".to_vec())] },
                    "FirstChar" => 65, "LastChar" => 65, "Widths" => vec![1000.into()],
                }
            },
            b"BT /F1 12 Tf 72 520 Td (A) Tj ET",
        );
        let source = index_page(&doc, 0).unwrap();
        assert!(matches!(source.fonts[0].kind, SourceFontKind::Type3));
        assert_eq!(source.shows[0].text, "A");
        assert!(!source.shows[0].supported);
        let run = run_at("A", 72.0, 520.0, 12.0);
        assert_eq!(shows_for_runs(&source, &[&run]), Err(Unmapped::Type3));
    }

    #[test]
    fn editor_mark_is_recorded() {
        let doc = page_with(
            helvetica_with_widths,
            b"/PdfEditorBlock <</id 7>> BDC /Span <</Lang (en)>> BDC BT /F1 10 Tf 72 700 Td (A) Tj ET EMC EMC \
              BT /F1 10 Tf 72 680 Td (B) Tj ET /PdfEditorBlock /Props BDC BT /F1 10 Tf 72 660 Td (C) Tj ET EMC",
        );
        let source = index_page(&doc, 0).unwrap();
        assert!(source.balanced);
        let marks: Vec<_> = source.shows.iter().map(|show| show.editor_mark).collect();
        assert_eq!(marks, [Some(7), None, None]);
        assert!(source.shows[0].supported && source.shows[1].supported);
    }

    fn run_at(text: &str, x: f32, y: f32, size: f32) -> RunIn {
        RunIn {
            object_index: 0,
            position: TextPosition { x, y, size },
            run: Run {
                text: text.into(),
                style: RunStyle {
                    family: "Helvetica".into(),
                    css_family: "sans-serif".into(),
                    size_pt: size,
                    bold: false,
                    italic: false,
                    underline: false,
                    color: "#000000".into(),
                },
            },
            rect: crate::RectPt {
                x,
                y: 0.0,
                w: 10.0,
                h: size,
            },
            baseline: 0.0,
            reasons: Vec::new(),
        }
    }

    #[test]
    fn show_longer_than_run_is_partial() {
        let doc = page_with(
            helvetica_with_widths,
            b"BT /F1 10 Tf 72 700 Td (ABBA) Tj 0 -20 Td (CAB) Tj (CAB) Tj ET \
              BT /F1 10 Tf 72 680 Td (CAB) Tj ET",
        );
        let source = index_page(&doc, 0).unwrap();
        let partial = run_at("AB", 72.0, 700.0, 10.0);
        assert_eq!(
            shows_for_runs(&source, &[&partial]),
            Err(Unmapped::PartialShow)
        );
        let whole = run_at(" ABBA ", 72.0, 700.0, 10.0);
        assert_eq!(shows_for_runs(&source, &[&whole]), Ok(vec![0]));
        assert_eq!(
            shows_for_runs(&source, &[&whole, &whole]),
            Err(Unmapped::PartialShow)
        );
        let repeated = run_at("CAB", 72.0, 680.0, 10.0);
        assert_eq!(
            shows_for_runs(&source, &[&repeated]),
            Err(Unmapped::Ambiguous)
        );
        let elsewhere = run_at("ABBA", 300.0, 700.0, 10.0);
        assert_eq!(
            shows_for_runs(&source, &[&elsewhere]),
            Err(Unmapped::NoShow)
        );
    }

    #[test]
    fn ligatures_and_decomposed_marks_are_not_editable_text() {
        assert!(is_editable_text("final й"));
        assert!(!is_editable_text("\u{fb01}nal"));
        assert!(!is_editable_text("\u{0438}\u{0306}"));
        let doc = page_with(helvetica_with_widths, b"BT /F1 10 Tf 72 700 Td (A) Tj ET");
        let source = index_page(&doc, 0).unwrap();
        let decomposed = run_at("A\u{0301}", 72.0, 700.0, 10.0);
        assert_eq!(
            shows_for_runs(&source, &[&decomposed]),
            Err(Unmapped::Unsupported)
        );
    }
}
