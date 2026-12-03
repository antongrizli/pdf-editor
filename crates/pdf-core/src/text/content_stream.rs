//! Targeted source-level rewrites of complete PDF text show instructions.

use std::collections::HashMap;
use std::ops::Range;

use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Document, Encoding, Object, ObjectId, Stream};
use unicode_normalization::UnicodeNormalization;

use crate::{CoreError, CoreResult};

use super::source_index::{PageSource, ShowOperator, SourceFontKind};
use super::source_position::TextPosition;

const MAX_STREAM_BYTES: usize = 16 * 1024 * 1024;
const MAX_NESTING: usize = 64;

fn refused(message: &str) -> CoreError {
    CoreError::InvalidRequest(message.into())
}

fn parse_error(_: lopdf::Error) -> CoreError {
    // Parser diagnostics can contain arbitrary data from the PDF.
    refused("Cannot safely read or rewrite the PDF content stream")
}

pub(super) struct ShowEdit<'a> {
    pub expected: &'a str,
    pub replacement: &'a str,
    pub anchor: Option<TextPosition>,
}

/// Replacement bytes for one instruction's span in a decoded content stream.
pub(crate) struct StreamPatch {
    /// Index into `PageSource::streams`.
    pub stream: usize,
    pub span: Range<usize>,
    pub bytes: Vec<u8>,
}

/// Replace a complete editor-written section without moving it to a new stream.
pub(crate) fn editor_section_patch(
    source: &PageSource,
    shows: &[usize],
    emission: Option<&[u8]>,
) -> Option<StreamPatch> {
    if !source.balanced {
        return None;
    }
    let first_index = *shows.iter().min()?;
    let first = source.shows.get(first_index)?;
    let section = first.editor_section.as_ref()?;
    if shows.len() != section.show_count {
        return None;
    }
    let mut selected = shows.to_vec();
    selected.sort_unstable();
    if !selected
        .into_iter()
        .eq(first_index..first_index + section.show_count)
    {
        return None;
    }
    let mark = first.editor_mark?;
    if source.shows[first_index..first_index + section.show_count]
        .iter()
        .any(|show| show.editor_mark != Some(mark))
    {
        return None;
    }
    // After deletion, formerly separated operators must remain separate tokens.
    let mut bytes = b"\n".to_vec();
    if let Some(emission) = emission {
        bytes.extend_from_slice(emission);
    }
    Some(StreamPatch {
        stream: first.stream,
        span: section.span.clone(),
        bytes,
    })
}

/// Rewrite distinct whole text shows of the indexed page in a copy of `document`.
/// The caller validates every targeted run with PDFium before adopting the result.
pub(super) fn rewrite(
    document: &Document,
    source: &PageSource,
    edits: &[ShowEdit<'_>],
) -> CoreResult<Vec<u8>> {
    matching_streams(document, source)?;
    let patches = find_shows(document, source, edits)?;
    let mut document = document.clone();
    apply_patches(&mut document, source, &patches, None)?;
    let mut output = Vec::new();
    document
        .save_to(&mut output)
        .map_err(|error| CoreError::Io(error.to_string()))?;
    Ok(output)
}

/// Patches that empty each listed show while keeping the pen where the show left it:
/// `[n] TJ` with `n = -1000·advance / (Tfs·Th)`. A `'` keeps its line move and a `"`
/// its spacing state. Text after an unknown advance must not depend on it. Only plain shows
/// (no clip, rise, render mode or opaque state) are blanked: callers pass `shows_for_runs`
/// results, and anything else is refused here too.
pub(crate) fn blank_shows(source: &PageSource, shows: &[usize]) -> CoreResult<Vec<StreamPatch>> {
    if !source.balanced {
        return Err(refused("Unbalanced PDF page content"));
    }
    let mut patches = Vec::with_capacity(shows.len());
    for &index in shows {
        let show = source
            .shows
            .get(index)
            .ok_or_else(|| refused("The page index does not match the document snapshot"))?;
        if !show.plain_state {
            return Err(refused("This text cannot be removed safely"));
        }
        let span = show.span.clone().ok_or_else(|| {
            refused("Cannot locate the text instruction in the original PDF stream")
        })?;
        let adjustment = show
            .advance
            .zip(show.text_scale)
            .map(|(advance, (size, scale))| {
                -1000.0 * f64::from(advance) / (f64::from(size) * f64::from(scale))
            })
            .filter(|adjustment| adjustment.is_finite());
        if adjustment.is_none() && show.carries_pen {
            return Err(refused(
                "Cannot remove this text without moving the text after it",
            ));
        }
        let line = match show.operator {
            ShowOperator::Show => String::new(),
            ShowOperator::NextLine => " T*".into(),
            ShowOperator::NextLineSpaced { word, character } => {
                format!(" {word} Tw {character} Tc T*")
            }
        };
        let array = adjustment.map(decimal).unwrap_or_default();
        patches.push(StreamPatch {
            stream: show.stream,
            span,
            // The span may follow an operator with no whitespace (`(AB)Tj(C)'`), so the
            // patch starts with a space and cannot merge with whatever precedes it.
            bytes: format!("{line} [{array}] TJ").into_bytes(),
        });
        if let Some(span) = &show.editor_underline {
            patches.push(StreamPatch {
                stream: show.stream,
                span: span.clone(),
                bytes: b"
"
                .to_vec(),
            });
        }
    }
    Ok(patches)
}

/// At most four decimals, without trailing zeros.
pub(crate) fn decimal(value: f64) -> String {
    let text = format!("{value:.4}");
    match text.trim_end_matches('0').trim_end_matches('.') {
        "-0" => "0".into(),
        text => text.into(),
    }
}

/// Splice `patches` into the page's streams, from the end of each stream, isolating a
/// stream occurrence that something else shares. With `append`, Contents becomes
/// `[ "q\n", originals…, "Q\n" + append ]`. Every refusal happens before `doc` changes.
pub(crate) fn apply_patches(
    doc: &mut Document,
    source: &PageSource,
    patches: &[StreamPatch],
    append: Option<&[u8]>,
) -> CoreResult<()> {
    let page = source.page_id;
    let direct_contents = matching_streams(doc, source)?;
    let streams = &source.streams;
    if append.is_some() && !source.balanced {
        return Err(refused("Unbalanced PDF page content"));
    }
    let locate_error = || refused("Cannot locate the instruction in the original PDF stream");
    let mut by_stream: Vec<Vec<&StreamPatch>> = vec![Vec::new(); streams.len()];
    for patch in patches {
        by_stream
            .get_mut(patch.stream)
            .ok_or_else(locate_error)?
            .push(patch);
    }
    let mut updates = Vec::new();
    for (index, mut list) in by_stream.into_iter().enumerate() {
        if list.is_empty() {
            continue;
        }
        list.sort_by_key(|patch| patch.span.start);
        if list.iter().any(|patch| patch.span.start > patch.span.end)
            || list
                .windows(2)
                .any(|pair| pair[0].span.end > pair[1].span.start)
        {
            return Err(refused("The selected text instructions overlap"));
        }
        let original = doc
            .get_object(streams[index])
            .and_then(Object::as_stream)
            .map_err(parse_error)?;
        let mut bytes = original
            .get_plain_content_with_limit(MAX_STREAM_BYTES)
            .map_err(parse_error)?;
        if list
            .last()
            .is_some_and(|patch| patch.span.end > bytes.len())
        {
            return Err(locate_error());
        }
        // From the end, so every span still refers to the source snapshot.
        for patch in list.iter().rev() {
            bytes.splice(patch.span.clone(), patch.bytes.iter().copied());
        }
        let mut stream = original.clone();
        stream.set_plain_content(bytes);
        stream.compress().map_err(parse_error)?;
        updates.push((index, stream));
    }

    let mut reference_counts = HashMap::new();
    if direct_contents {
        reference_counts.extend(updates.iter().map(|(index, _)| (streams[*index], 0)));
        for object in doc
            .objects
            .values()
            .chain(doc.trailer.iter().map(|(_, object)| object))
        {
            count_references(object, &mut reference_counts);
        }
    }
    // Isolate an occurrence if the stream or its enclosing array is shared.
    let private = |index: usize| reference_counts.get(&streams[index]) != Some(&1);
    let added = updates.iter().filter(|(index, _)| private(*index)).count()
        + if append.is_some() { 2 } else { 0 };
    if u64::from(doc.max_id) + added as u64 > u64::from(u32::MAX) {
        return Err(refused("Cannot allocate a private PDF content stream"));
    }
    doc.get_dictionary(page).map_err(parse_error)?;

    let mut rewired = append.is_some();
    let mut references: Vec<_> = streams.iter().copied().map(Object::Reference).collect();
    for (index, stream) in updates {
        if private(index) {
            references[index] = Object::Reference(doc.add_object(stream));
            rewired = true;
        } else {
            doc.objects.insert(streams[index], Object::Stream(stream));
        }
    }
    if let Some(append) = append {
        let open = doc.add_object(Stream::new(Dictionary::new(), b"q\n".to_vec()));
        let mut tail = b"Q\n".to_vec();
        tail.extend_from_slice(append);
        let close = doc.add_object(Stream::new(Dictionary::new(), tail));
        references.insert(0, Object::Reference(open));
        references.push(Object::Reference(close));
    }
    if rewired {
        doc.get_dictionary_mut(page)
            .map_err(parse_error)?
            .set("Contents", references);
    }
    Ok(())
}

/// The page's Contents still name the indexed streams. Returns whether Contents is
/// the page's own (direct) entry rather than a reference to an array.
fn matching_streams(document: &Document, source: &PageSource) -> CoreResult<bool> {
    let (streams, direct_contents) = page_streams(document, source.page_id)?;
    if streams != source.streams {
        return Err(refused(
            "The page index does not match the document snapshot",
        ));
    }
    Ok(direct_contents)
}

pub(crate) fn page_streams(
    document: &Document,
    page: ObjectId,
) -> CoreResult<(Vec<ObjectId>, bool)> {
    let dict = document.get_dictionary(page).map_err(parse_error)?;
    // A page with no Contents entry (PDFium's new blank pages) is an empty page.
    if !dict.has(b"Contents") {
        return Ok((Vec::new(), true));
    }
    let contents = dict.get(b"Contents").map_err(parse_error)?;
    let mut object = contents;
    let mut direct = true;
    for _ in 0..MAX_NESTING {
        match object {
            Object::Reference(id) => match document.objects.get(id) {
                Some(Object::Stream(_)) => return Ok((vec![*id], direct)),
                Some(value @ (Object::Reference(_) | Object::Array(_))) => {
                    object = value;
                    direct = false;
                }
                _ => break,
            },
            Object::Array(values) => {
                let streams = values
                    .iter()
                    .map(|value| {
                        let id = value.as_reference().map_err(parse_error)?;
                        if !matches!(document.objects.get(&id), Some(Object::Stream(_))) {
                            return Err(refused(
                                "The page has an indirect or missing content stream",
                            ));
                        }
                        Ok(id)
                    })
                    .collect::<CoreResult<_>>()?;
                return Ok((streams, direct));
            }
            _ => break,
        }
    }
    Err(refused("The page has an unsupported Contents entry"))
}

pub(super) fn count_references(object: &Object, counts: &mut HashMap<ObjectId, u8>) {
    match object {
        Object::Reference(id) => {
            if let Some(count) = counts.get_mut(id) {
                *count = count.saturating_add(1);
            }
        }
        Object::Array(values) => values
            .iter()
            .for_each(|item| count_references(item, counts)),
        Object::Dictionary(dict) => dict
            .iter()
            .for_each(|(_, item)| count_references(item, counts)),
        Object::Stream(stream) => stream
            .dict
            .iter()
            .for_each(|(_, item)| count_references(item, counts)),
        _ => {}
    }
}

fn find_shows(
    document: &Document,
    source: &PageSource,
    edits: &[ShowEdit<'_>],
) -> CoreResult<Vec<StreamPatch>> {
    if !source.balanced {
        return Err(refused("Unbalanced PDF page content"));
    }
    let expected: Vec<String> = edits
        .iter()
        .map(|edit| edit.expected.nfc().collect())
        .collect();
    let mut found = vec![false; edits.len()];
    let mut targets = Vec::with_capacity(edits.len());
    for (show_index, show) in source.shows.iter().enumerate() {
        let mut matches = edits.iter().enumerate().filter(|(index, edit)| {
            show.text == expected[*index]
                && edit.anchor.is_none_or(|anchor| {
                    show.position
                        .is_some_and(|position| anchor.matches(position))
                })
        });
        let Some((edit_index, edit)) = matches.next() else {
            continue;
        };
        if found[edit_index] || matches.next().is_some() {
            return Err(refused("The selected text instructions are ambiguous"));
        }
        if show.span.is_none() {
            return Err(refused(
                "Cannot locate the text instruction in the original PDF stream",
            ));
        }
        let SourceFontKind::Simple { widths_em, .. } = &source.fonts[show.font].kind else {
            return Err(unsupported_show());
        };
        if !show.supported {
            return Err(unsupported_show());
        }
        targets.push((
            show_index,
            (edit.expected != edit.replacement).then_some((edit, widths_em)),
        ));
        found[edit_index] = true;
    }
    if found.iter().any(|found| !found) {
        return Err(refused(if edits.iter().any(|edit| edit.anchor.is_some()) {
            "No complete text instruction matches one or more selected block runs"
        } else {
            "No complete text instruction matches this text"
        }));
    }

    let fonts = document
        .get_page_fonts(source.page_id)
        .map_err(parse_error)?;
    let (bytes, _) = decode_page_streams(document, &source.streams)?;
    let content = Content::decode_strict(&bytes).map_err(parse_error)?;
    let mut patches = Vec::with_capacity(targets.len());
    for (index, edit) in targets {
        let Some((edit, widths_em)) = edit else {
            continue;
        };
        let show = &source.shows[index];
        let operation = &content.operations[show.op];
        let items = show_items(operation).ok_or_else(unsupported_show)?;
        let dictionary = fonts
            .get(&source.fonts[show.font].resource)
            .ok_or_else(unsupported_show)?;
        let encoding = dictionary
            .get_font_encoding_with_limit(document, MAX_STREAM_BYTES)
            .map_err(parse_error)?;
        let rewritten = rewrite_glyphs(operation, items, &encoding, edit.replacement, widths_em)?;
        let encoded = Content {
            operations: [rewritten],
        }
        .encode()
        .map_err(parse_error)?;
        let span = show.span.clone().ok_or_else(unsupported_show)?;
        patches.push(StreamPatch {
            stream: show.stream,
            span,
            bytes: encoded,
        });
    }
    Ok(patches)
}

fn unsupported_show() -> CoreError {
    refused("This font or text instruction is not supported by the stream editor yet")
}

/// A page's Contents array is one instruction sequence. An instruction can
/// straddle entries, so parse the joint sequence and keep original byte ranges.
pub(crate) fn decode_page_streams(
    document: &Document,
    streams: &[ObjectId],
) -> CoreResult<(Vec<u8>, Vec<Range<usize>>)> {
    let mut joined = Vec::new();
    let mut ranges = Vec::with_capacity(streams.len());
    for stream in streams {
        let remaining = MAX_STREAM_BYTES
            .checked_sub(joined.len())
            .ok_or_else(|| refused("The page content is too large to edit safely"))?;
        let bytes = document
            .get_object(*stream)
            .and_then(Object::as_stream)
            .map_err(parse_error)?
            .get_plain_content_with_limit(remaining)
            .map_err(parse_error)?;
        let start = joined.len();
        joined.extend_from_slice(&bytes);
        ranges.push(start..joined.len());
        joined.push(b'\n');
    }
    Ok((joined, ranges))
}

pub(super) fn show_items(operation: &Operation) -> Option<&[Object]> {
    match (operation.operator.as_str(), operation.operands.as_slice()) {
        ("TJ", [Object::Array(items)])
            if items.iter().all(|item| {
                matches!(
                    item,
                    Object::String(..) | Object::Real(_) | Object::Integer(_)
                )
            }) =>
        {
            Some(items)
        }
        ("Tj" | "'", [Object::String(..)]) => Some(&operation.operands),
        ("\"", [_, _, item @ Object::String(..)]) => Some(std::slice::from_ref(item)),
        _ => None,
    }
}

/// Preserve the total text advance and every existing TJ adjustment. For a new
/// glyph set, exact font widths are required in addition to the one-byte encoding.
fn rewrite_glyphs(
    operation: &Operation,
    items: &[Object],
    encoding: &Encoding,
    replacement: &str,
    widths_em: &HashMap<u8, f32>,
) -> CoreResult<Operation> {
    let mut original = Vec::new();
    let mut by_char = HashMap::new();
    for item in items.iter().filter_map(|item| item.as_str().ok()) {
        for &byte in item {
            original.push(byte);
            let decoded = encoding.bytes_to_string(&[byte]).map_err(parse_error)?;
            let mut chars = decoded.chars();
            let Some(ch) = chars.next().filter(|_| chars.next().is_none()) else {
                return Err(refused(
                    "The font does not map each glyph to a single character",
                ));
            };
            let (code, count) = by_char.entry(ch).or_insert((byte, 0usize));
            if *code != byte {
                return Err(refused(
                    "The font uses multiple glyph codes for the same character",
                ));
            }
            *count += 1;
        }
    }
    let reordered: Option<Vec<_>> = replacement
        .chars()
        .map(|ch| {
            let (code, count) = by_char.get_mut(&ch).filter(|(_, count)| *count > 0)?;
            *count -= 1;
            Some(*code)
        })
        .collect();

    let (new_codes, adjustment) = match reordered {
        Some(codes) if codes.len() == original.len() => (codes, 0.0),
        _ => encode_within_original_advance(widths_em, encoding, &original, replacement)?,
    };
    let mut bytes = new_codes.into_iter();
    let mut rewritten: Vec<_> = items
        .iter()
        .map(|item| match item {
            Object::String(old, format) => {
                Object::String(bytes.by_ref().take(old.len()).collect(), *format)
            }
            item => item.clone(),
        })
        .collect();
    // A negative TJ adjustment moves the text position forward by the amount
    // the new run got narrower. Character/word-spacing contributions cancel.
    if adjustment != 0.0 {
        rewritten.push(Object::Real(adjustment));
    }
    let result = if operation.operator == "TJ" || adjustment != 0.0 {
        Operation::new("TJ", vec![Object::Array(rewritten)])
    } else {
        Operation::new("Tj", rewritten)
    };
    Ok(result)
}

fn encode_within_original_advance(
    widths_em: &HashMap<u8, f32>,
    encoding: &Encoding,
    original: &[u8],
    replacement: &str,
) -> CoreResult<(Vec<u8>, f32)> {
    let codes = encoding.string_to_bytes(replacement);
    if codes.len() != original.len()
        || codes.iter().filter(|&&code| code == b' ').count()
            != original.iter().filter(|&&code| code == b' ').count()
        || encoding.bytes_to_string(&codes).map_err(parse_error)? != replacement
    {
        return Err(refused(
            "The replacement must fit the existing font, glyph count, and spacing",
        ));
    }
    // A dictionary may represent a ligature with one byte; that still requires
    // a different editor path because glyph slots must correspond to characters.
    for &code in &codes {
        if encoding
            .bytes_to_string(&[code])
            .map_err(parse_error)?
            .chars()
            .count()
            != 1
        {
            return Err(refused("The replacement uses an unsupported glyph mapping"));
        }
    }

    let width_error =
        || refused("The font does not specify all widths needed for this replacement");
    let sum = |codes: &[u8]| -> CoreResult<f64> {
        codes.iter().try_fold(0.0, |total, code| {
            Ok(total + f64::from(*widths_em.get(code).ok_or_else(width_error)?) * 1000.0)
        })
    };
    // Widths are stored in ems; round back to the thousandths a TJ adjustment is written in.
    let adjustment = (((sum(&codes)? - sum(original)?) * 1000.0).round() / 1000.0) as f32;
    if adjustment > 0.0 {
        return Err(refused("The replacement is wider than the original text"));
    }
    Ok((codes, adjustment))
}

/// Locate every instruction in the original bytes, operands included. lopdf validates the
/// grammar first; this pass only tracks lexical boundaries and must agree with its parsed
/// operator sequence. Instructions from an inline image on cannot be located.
pub(crate) fn operation_spans(
    bytes: &[u8],
    operations: &[Operation],
) -> CoreResult<Vec<Option<Range<usize>>>> {
    let locate_error = || refused("Cannot locate the instruction in the original PDF stream");
    let mut spans = Vec::with_capacity(operations.len());
    let mut cursor = 0;
    let mut operand_start = None;
    while let Some(operation) = operations.get(spans.len()) {
        let range = next_token(bytes, &mut cursor, 0)?.ok_or_else(locate_error)?;
        let token = &bytes[range.clone()];
        if token == operation.operator.as_bytes() {
            if operation.operator == "BI" {
                spans.resize(operations.len(), None);
                break;
            }
            spans.push(Some(operand_start.take().unwrap_or(range.start)..range.end));
        } else {
            if !is_operand(token) {
                return Err(locate_error());
            }
            operand_start.get_or_insert(range.start);
        }
    }
    Ok(spans)
}

fn is_operand(token: &[u8]) -> bool {
    matches!(
        token[0],
        b'/' | b'(' | b'[' | b'<' | b'+' | b'-' | b'.' | b'0'..=b'9'
    ) || matches!(token, b"true" | b"false" | b"null")
}

fn skip_trivia(bytes: &[u8], cursor: &mut usize) {
    while let Some(&byte) = bytes.get(*cursor) {
        if white(byte) {
            *cursor += 1;
        } else if byte == b'%' {
            while bytes
                .get(*cursor)
                .is_some_and(|byte| !matches!(byte, b'\n' | b'\r'))
            {
                *cursor += 1;
            }
        } else {
            break;
        }
    }
}

fn white(byte: u8) -> bool {
    matches!(byte, 0 | b'\t' | b'\n' | 12 | b'\r' | b' ')
}

fn delimiter(byte: u8) -> bool {
    white(byte)
        || matches!(
            byte,
            b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
        )
}

fn next_token(bytes: &[u8], cursor: &mut usize, depth: usize) -> CoreResult<Option<Range<usize>>> {
    skip_trivia(bytes, cursor);
    let start = *cursor;
    let Some(&byte) = bytes.get(start) else {
        return Ok(None);
    };
    if depth >= MAX_NESTING {
        return Err(refused("The PDF content is nested too deeply"));
    }
    *cursor += 1;
    match byte {
        b'(' => {
            let mut level = 1usize;
            while let Some(&byte) = bytes.get(*cursor) {
                *cursor += 1;
                match byte {
                    b'\\' if *cursor < bytes.len() => *cursor += 1,
                    b'(' => level += 1,
                    b')' => {
                        level -= 1;
                        if level == 0 {
                            break;
                        }
                    }
                    _ => {}
                }
            }
            if level != 0 {
                return Err(refused("Unterminated PDF string"));
            }
        }
        b'[' => consume_container(bytes, cursor, depth, b"]")?,
        b'<' if bytes.get(*cursor) == Some(&b'<') => {
            *cursor += 1;
            consume_container(bytes, cursor, depth, b">>")?;
        }
        b'<' => {
            while bytes.get(*cursor).is_some_and(|byte| *byte != b'>') {
                *cursor += 1;
            }
            if *cursor == bytes.len() {
                return Err(refused("Unterminated PDF hex string"));
            }
            *cursor += 1;
        }
        b')' | b']' | b'>' | b'{' | b'}' => return Err(refused("Unexpected PDF delimiter")),
        _ => {
            while bytes.get(*cursor).is_some_and(|&byte| !delimiter(byte)) {
                *cursor += 1;
            }
        }
    }
    Ok(Some(start..*cursor))
}

fn consume_container(bytes: &[u8], cursor: &mut usize, depth: usize, end: &[u8]) -> CoreResult<()> {
    loop {
        skip_trivia(bytes, cursor);
        if bytes[*cursor..].starts_with(end) {
            *cursor += end.len();
            return Ok(());
        }
        if next_token(bytes, cursor, depth + 1)?.is_none() {
            return Err(refused("Unterminated PDF content operand"));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use fonts::{bundled, FontClass};
    use lopdf::{dictionary, Dictionary, Stream, StringFormat};

    use super::super::embed::embed_subset;
    use super::super::source_index::{index_page, SourceFontKind};
    use super::super::test_support::worker;
    use super::*;
    use crate::{DocWorker, TileRequest};

    #[test]
    fn isolates_only_the_real_text_show_in_an_encoded_stream() {
        let input = b"q\n/Span <</Note (fake Tj) /More [<54 4a> (nested (TJ) \\) text)]>> BDC\nBT\n% (also fake) Tj\n[(Page ) -25 <6f6e65>]TJ\nET\nEMC Q";
        let parsed = Content::decode_strict(input).unwrap();
        let index = parsed
            .operations
            .iter()
            .position(|op| op.operator == "TJ")
            .unwrap();
        let spans = operation_spans(input, &parsed.operations).unwrap();
        let span = spans[index].clone().unwrap();
        assert_eq!(&input[span], b"[(Page ) -25 <6f6e65>]TJ");
    }

    #[test]
    fn own_block_replacement_removes_its_whole_section_in_place() {
        let before = b"q\nQ";
        let mark =
            b"/PdfEditorBlock <</id 7>> BDC BT /F1 10 Tf 0 0 0 rg 1 0 0 1 72 700 Tm (A) Tj ET EMC";
        let after = b"\nBT /F1 10 Tf 72 680 Td (C) Tj ET\n";
        let stream = [before.as_slice(), mark, after].concat();
        let mut pdf = document(helvetica, &[&stream]);
        let source = index_page(&pdf, 0).unwrap();
        let replacement = b"/PdfEditorBlock <</id 8>> BDC BT /F1 10 Tf 0 0 0 rg 1 0 0 1 72 700 Tm (B) Tj ET EMC\n";
        let patch = editor_section_patch(&source, &[0], Some(replacement)).unwrap();

        apply_patches(&mut pdf, &source, &[patch], None).unwrap();

        let current = index_page(&pdf, 0).unwrap();
        assert_eq!(current.streams, source.streams);
        let decoded = pdf
            .get_object(current.streams[0])
            .unwrap()
            .as_stream()
            .unwrap()
            .get_plain_content()
            .unwrap();
        assert_eq!(current.shows[0].text, "B");
        assert_eq!(current.shows[1].text, "C");
        assert!(decoded.starts_with(before) && decoded.ends_with(after));
    }

    #[test]
    fn own_block_section_requires_all_shows_and_preserves_other_paint() {
        let show_a = b"BT /F1 10 Tf 0 0 0 rg 1 0 0 1 72 700 Tm (A) Tj ET\n";
        let show_b = b"BT /F1 10 Tf 0 0 0 rg 1 0 0 1 72 680 Tm (B) Tj ET\n";
        let open = b"/PdfEditorBlock <</id 7>> BDC\n";
        let close = b"EMC\n";
        let plain = [open.as_slice(), show_a, show_b, close].concat();
        let mixed = [open.as_slice(), show_a, b"72 697 6 1 re f\n", close].concat();
        let mut pdf = document(helvetica, &[&plain]);
        let plain_source = index_page(&pdf, 0).unwrap();
        let mixed_source = index_page(&document(helvetica, &[&mixed]), 0).unwrap();
        assert!(editor_section_patch(&plain_source, &[0], None).is_none());
        assert!(editor_section_patch(&plain_source, &[0, 0], None).is_none());
        assert!(editor_section_patch(&mixed_source, &[0], None).is_none());

        let patch = editor_section_patch(&plain_source, &[1, 0], None).unwrap();
        apply_patches(&mut pdf, &plain_source, &[patch], None).unwrap();
        assert!(index_page(&pdf, 0).unwrap().shows.is_empty());
    }

    fn helvetica(_: &mut Document) -> Object {
        let mut widths = vec![Object::Integer(500); 95];
        for (ch, width) in [
            (' ', 278),
            ('A', 667),
            ('B', 667),
            ('C', 722),
            ('H', 722),
            ('W', 944),
            ('d', 556),
            ('e', 556),
            ('l', 222),
            ('o', 556),
            ('r', 333),
        ] {
            widths[ch as usize - 32] = width.into();
        }
        Object::Dictionary(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
            "Encoding" => "WinAnsiEncoding", "FirstChar" => 32, "LastChar" => 126,
            "Widths" => widths,
        })
    }

    /// Widths for A, B and C only, so other codes have no known advance.
    fn narrow(_: &mut Document) -> Object {
        Object::Dictionary(dictionary! {
            "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica",
            "Encoding" => "WinAnsiEncoding", "FirstChar" => 65, "LastChar" => 67,
            "Widths" => vec![667.into(), 667.into(), 722.into()],
        })
    }

    fn identity(doc: &mut Document) -> Object {
        let cmap = b"/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n\
            /CIDSystemInfo\n<</Registry (Adobe)\n/Ordering (UCS)\n/Supplement 0\n>> def\n\
            /CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n\
            1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n\
            2 beginbfchar\n<0001> <0421>\n<0002> <044A>\nendbfchar\n\
            1 beginbfrange\n<0010> <0011> <0430>\nendbfrange\n\
            endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n";
        let to_unicode = doc.add_object(Stream::new(dictionary! {}, cmap.to_vec()));
        let descendant = doc.add_object(dictionary! {
            "Type" => "Font", "Subtype" => "CIDFontType2", "BaseFont" => "Noto", "DW" => 1000,
            "W" => vec![1.into(), vec![500.into(), 600.into()].into(), 16.into(), 17.into(), 550.into()],
        });
        Object::Dictionary(dictionary! {
            "Type" => "Font", "Subtype" => "Type0", "BaseFont" => "Noto",
            "Encoding" => "Identity-H", "DescendantFonts" => vec![descendant.into()],
            "ToUnicode" => to_unicode,
        })
    }

    /// One page whose Contents are `streams` (an array when there is more than one).
    fn document(font: impl FnOnce(&mut Document) -> Object, streams: &[&[u8]]) -> Document {
        let mut doc = Document::with_version("1.7");
        let pages = doc.new_object_id();
        let font = font(&mut doc);
        let font = doc.add_object(font);
        let ids: Vec<Object> = streams
            .iter()
            .map(|bytes| {
                doc.add_object(Stream::new(dictionary! {}, bytes.to_vec()))
                    .into()
            })
            .collect();
        let contents = match ids.as_slice() {
            [id] => id.clone(),
            _ => Object::Array(ids),
        };
        let page = doc.add_object(dictionary! {
            "Type" => "Page",
            "Parent" => pages,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => dictionary! { "Font" => dictionary! { "F1" => font } },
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

    /// One page shaped like PDFium's `FPDFPage_New` output: a MediaBox, an empty Resources
    /// dictionary and, with `None`, no Contents entry at all (`Some` adds one stream).
    fn bare_page(contents: Option<&[u8]>) -> (Document, ObjectId) {
        let mut doc = Document::with_version("1.7");
        let pages = doc.new_object_id();
        let mut page = dictionary! {
            "Type" => "Page",
            "Parent" => pages,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Resources" => Dictionary::new(),
        };
        if let Some(bytes) = contents {
            let stream = doc.add_object(Stream::new(dictionary! {}, bytes.to_vec()));
            page.set("Contents", stream);
        }
        let page = doc.add_object(page);
        doc.objects.insert(
            pages,
            Object::Dictionary(dictionary! {
                "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1,
            }),
        );
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        doc.trailer.set("Root", catalog);
        (doc, page)
    }

    /// The page's content streams' bytes joined without separators (unlike
    /// `Document::get_page_content`, which adds a newline after every stream).
    fn joined_content(doc: &Document, page: ObjectId) -> Vec<u8> {
        let (streams, _) = page_streams(doc, page).unwrap();
        streams
            .iter()
            .flat_map(|id| {
                let stream = doc.get_object(*id).unwrap().as_stream().unwrap();
                stream.get_plain_content().unwrap()
            })
            .collect()
    }

    #[test]
    fn a_pdfium_created_page_indexes_as_empty() {
        // PDFium writes a new blank page with an empty Resources dictionary and no
        // Contents entry; pin that shape against the real engine output.
        let w = worker();
        let info = w.new_document(612.0, 792.0, 1).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new.pdf");
        w.save_as(info.id, path.clone()).unwrap();
        w.close(info.id).unwrap();
        let doc = Document::load(&path).unwrap();
        let page = doc.page_iter().next().unwrap();
        assert!(!doc.get_dictionary(page).unwrap().has(b"Contents"));
        let source = index_page(&doc, 0).unwrap();
        assert!(source.streams.is_empty() && source.shows.is_empty() && source.balanced);
    }

    #[test]
    fn a_page_without_contents_indexes_as_empty() {
        let (doc, _) = bare_page(None);
        let source = index_page(&doc, 0).unwrap();
        assert!(source.streams.is_empty());
        assert!(source.shows.is_empty());
        assert!(source.balanced);
    }

    #[test]
    fn a_page_with_an_empty_content_stream_indexes_as_empty() {
        let (doc, _) = bare_page(Some(b""));
        let source = index_page(&doc, 0).unwrap();
        assert_eq!(source.streams.len(), 1);
        assert!(source.shows.is_empty());
        assert!(source.balanced);
    }

    #[test]
    fn appending_to_a_page_without_contents_creates_its_contents() {
        let (mut doc, page) = bare_page(None);
        let source = index_page(&doc, 0).unwrap();
        apply_patches(&mut doc, &source, &[], Some(b"BT ET\n")).unwrap();
        assert_eq!(joined_content(&doc, page), b"q\nQ\nBT ET\n");
        let contents = doc.get_dictionary(page).unwrap().get(b"Contents").unwrap();
        assert_eq!(contents.as_array().unwrap().len(), 2);
        let after = index_page(&doc, 0).unwrap();
        assert_eq!(after.streams.len(), 2);
        assert!(after.balanced);
    }

    #[test]
    fn appending_to_an_empty_content_stream_keeps_it() {
        let (mut doc, page) = bare_page(Some(b""));
        let source = index_page(&doc, 0).unwrap();
        apply_patches(&mut doc, &source, &[], Some(b"BT ET\n")).unwrap();
        assert_eq!(joined_content(&doc, page), b"q\nQ\nBT ET\n");
        let (streams, _) = page_streams(&doc, page).unwrap();
        assert_eq!(streams.len(), 3);
        assert_eq!(streams[1], source.streams[0]);
    }

    #[test]
    fn a_page_with_a_non_stream_contents_is_still_refused() {
        let (mut doc, page) = bare_page(None);
        doc.get_dictionary_mut(page)
            .unwrap()
            .set("Contents", Object::Integer(7));
        assert!(index_page(&doc, 0).is_err());
    }

    fn blanked(doc: &Document, shows: &[usize]) -> CoreResult<Document> {
        let source = index_page(doc, 0)?;
        let patches = blank_shows(&source, shows)?;
        let mut doc = doc.clone();
        apply_patches(&mut doc, &source, &patches, None)?;
        Ok(doc)
    }

    fn operations(doc: &Document) -> Vec<Operation> {
        let source = index_page(doc, 0).unwrap();
        let (bytes, _) = decode_page_streams(doc, &source.streams).unwrap();
        Content::decode_strict(&bytes).unwrap().operations
    }

    fn stream_bytes(doc: &Document, index: usize) -> Vec<u8> {
        let (streams, _) = page_streams(doc, doc.page_iter().next().unwrap()).unwrap();
        doc.get_object(streams[index])
            .and_then(Object::as_stream)
            .unwrap()
            .get_plain_content()
            .unwrap()
    }

    /// The single numeric adjustment of an emptied `TJ`.
    fn blank_adjustment(operation: &Operation) -> f32 {
        assert_eq!(operation.operator, "TJ", "{operation:?}");
        let [Object::Array(items)] = operation.operands.as_slice() else {
            panic!("{operation:?}");
        };
        let [item] = items.as_slice() else {
            panic!("{operation:?}");
        };
        item.as_float().unwrap()
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    /// Every show other than `blanked` keeps its pen origin and advance.
    fn assert_others_kept(before: &Document, after: &Document, blanked: &[usize]) {
        let before = index_page(before, 0).unwrap();
        let after = index_page(after, 0).unwrap();
        assert_eq!(before.shows.len(), after.shows.len());
        for (index, (old, new)) in before.shows.iter().zip(&after.shows).enumerate() {
            if blanked.contains(&index) {
                assert_eq!(new.text, "");
                continue;
            }
            assert_eq!(old.text, new.text);
            let (old_at, new_at) = (old.position.unwrap(), new.position.unwrap());
            assert!(
                close(old_at.x, new_at.x) && close(old_at.y, new_at.y),
                "show {index}: {old_at:?} became {new_at:?}"
            );
            assert!(close(old.advance.unwrap(), new.advance.unwrap()));
        }
    }

    #[test]
    fn blanking_keeps_the_next_show_at_its_position() {
        let content: &[u8] = b"BT /F1 12 Tf 72 700 Td (Hello) Tj (World) Tj ET";
        let doc = document(helvetica, &[content]);
        let after = blanked(&doc, &[0]).unwrap();
        let operations = operations(&after);
        // Hello = 722 + 556 + 222 + 222 + 556 thousandths of an em.
        assert!(close(blank_adjustment(&operations[3]), -2278.0));
        assert_eq!(operations[4].operator, "Tj");
        assert_eq!(operations[4].operands, [Object::string_literal("World")]);
        assert_others_kept(&doc, &after, &[0]);
        // Bytes outside the instruction are untouched.
        let bytes = stream_bytes(&after, 0);
        let (start, end) = (b"BT /F1 12 Tf 72 700 Td ".len(), b" (World) Tj ET".len());
        assert_eq!(bytes[..start], content[..start]);
        assert_eq!(bytes[bytes.len() - end..], content[content.len() - end..]);
    }

    #[test]
    fn blanking_identity_h_show_uses_w_widths() {
        let doc = document(
            identity,
            &[b"BT /F1 10 Tf 3 Tz 50 Tz 0 0 Td <00010002> Tj <00100011> Tj ET"],
        );
        let source = index_page(&doc, 0).unwrap();
        assert!(matches!(
            source.fonts[0].kind,
            SourceFontKind::Identity { .. }
        ));
        assert_eq!(source.shows[0].text, "Съ");
        let after = blanked(&doc, &[0]).unwrap();
        // 500 + 600 thousandths; the horizontal scale is undone by the adjustment itself.
        assert!(close(blank_adjustment(&operations(&after)[5]), -1100.0));
        assert_others_kept(&doc, &after, &[0]);
        assert!(close(
            index_page(&after, 0).unwrap().shows[1].position.unwrap().x,
            5.5
        ));
    }

    #[test]
    fn blanking_quote_operators_preserves_line_and_spacing_state() {
        let doc = document(
            helvetica,
            &[b"BT /F1 10 Tf 12 TL 72 700 Td (AB) Tj (C) ' 1 2 (A B) \" (C) Tj (A) ' ET"],
        );
        let after = blanked(&doc, &[1, 2]).unwrap();
        let operators: Vec<_> = operations(&after)
            .iter()
            .map(|operation| operation.operator.clone())
            .collect();
        assert_eq!(
            operators,
            ["BT", "Tf", "TL", "Td", "Tj", "T*", "TJ", "Tw", "Tc", "T*", "TJ", "Tj", "'", "ET"]
        );
        let operations = operations(&after);
        assert!(close(blank_adjustment(&operations[6]), -722.0));
        assert_eq!(operations[7].operands, [Object::Integer(1)]);
        assert_eq!(operations[8].operands, [Object::Integer(2)]);
        // "A B" with Tc 2 on three glyphs and Tw 1 on the space, in thousandths of 10 pt.
        assert!(close(
            blank_adjustment(&operations[10]),
            -(667.0 + 278.0 + 667.0 + 3.0 * 200.0 + 100.0)
        ));
        assert_others_kept(&doc, &after, &[1, 2]);
    }

    #[test]
    fn blank_never_merges_with_the_operator_before_it() {
        // `(` is a delimiter, so an operand may follow an operator with no whitespace.
        for (content, blanked_bytes, operators) in [
            (
                b"BT /F1 10 Tf 12 TL 72 700 Td (AB)Tj(C)' ET".as_slice(),
                b"BT /F1 10 Tf 12 TL 72 700 Td (AB)Tj T* [-722] TJ ET".as_slice(),
                ["Tj", "T*", "TJ"].as_slice(),
            ),
            (
                b"BT /F1 10 Tf 12 TL 72 700 Td (AB)Tj 1 2(C)\" ET",
                b"BT /F1 10 Tf 12 TL 72 700 Td (AB)Tj  1 Tw 2 Tc T* [-922] TJ ET",
                &["Tj", "Tw", "Tc", "T*", "TJ"],
            ),
            (
                b"BT /F1 10 Tf 72 700 Td (AB)Tj(C)Tj ET",
                b"BT /F1 10 Tf 72 700 Td (AB)Tj [-722] TJ ET",
                &["Tj", "TJ"],
            ),
        ] {
            let doc = document(helvetica, &[content]);
            let after = blanked(&doc, &[1]).unwrap();
            assert_eq!(
                String::from_utf8_lossy(&stream_bytes(&after, 0)),
                String::from_utf8_lossy(blanked_bytes)
            );
            let parsed: Vec<_> = Content::decode_strict(&stream_bytes(&after, 0))
                .unwrap()
                .operations
                .into_iter()
                .map(|operation| operation.operator)
                .skip_while(|operator| operator != "Tj")
                .take(operators.len())
                .collect();
            assert_eq!(parsed, operators);
            assert_others_kept(&doc, &after, &[1]);
        }
    }

    #[test]
    fn blanking_refuses_shows_outside_a_plain_graphics_state() {
        for content in [
            b"BT /F1 12 Tf 72 700 Td 2 Ts (Hello) Tj ET".as_slice(),
            b"BT /F1 12 Tf 3 Tr 72 700 Td (Hello) Tj ET",
            b"0 0 10 10 re W n BT /F1 12 Tf 72 700 Td (Hello) Tj ET",
            b"/OC /L1 BDC BT /F1 12 Tf 72 700 Td (Hello) Tj ET EMC",
        ] {
            let doc = document(helvetica, &[content]);
            let source = index_page(&doc, 0).unwrap();
            assert!(!source.shows[0].plain_state);
            match blank_shows(&source, &[0]) {
                Err(CoreError::InvalidRequest(message)) => {
                    assert_eq!(message, "This text cannot be removed safely")
                }
                other => panic!("{:?}", other.map(|_| ())),
            }
        }
    }

    #[test]
    fn unknown_advance_is_refused_only_when_later_text_depends_on_it() {
        let refusal = "Cannot remove this text without moving the text after it";
        for content in [
            b"BT /F1 10 Tf 72 700 Td (D) Tj (A) Tj ET".as_slice(),
            b"BT /F1 10 Tf 72 700 Td [(D)] TJ /F1 12 Tf [(A)] TJ ET",
        ] {
            let doc = document(narrow, &[content]);
            assert!(index_page(&doc, 0).unwrap().shows[0].advance.is_none());
            match blanked(&doc, &[0]) {
                Err(CoreError::InvalidRequest(message)) => assert_eq!(message, refusal),
                other => panic!("{:?}", other.map(|_| ())),
            }
        }
        for content in [
            b"BT /F1 10 Tf 72 700 Td (D) Tj 0 -12 Td (A) Tj ET".as_slice(),
            b"BT /F1 10 Tf 12 TL 72 700 Td (D) Tj T* (A) Tj ET",
            b"BT /F1 10 Tf 72 700 Td (D) Tj 1 0 0 1 72 600 Tm (A) Tj ET",
            b"BT /F1 10 Tf 12 TL 72 700 Td (D) Tj (A) ' 0 0 (B) \" ET",
            b"BT /F1 10 Tf 72 700 Td (D) Tj ET BT /F1 10 Tf (A) Tj ET",
        ] {
            let doc = document(narrow, &[content]);
            let after = blanked(&doc, &[0]).unwrap();
            let blank = operations(&after)
                .into_iter()
                .find(|operation| operation.operator == "TJ")
                .unwrap();
            assert_eq!(blank.operands, [Object::Array(vec![])]);
            assert_others_kept(&doc, &after, &[0]);
        }
    }

    #[test]
    fn marked_content_and_mcids_survive_blanking() {
        let content: &[u8] = b"/P <</MCID 0>> BDC BT /F1 12 Tf 72 700 Td (Hello) Tj ET EMC\n\
            /Span <</MCID 1 /ActualText (W)>> BDC BT /F1 12 Tf 72 680 Td (World) Tj ET EMC\n\
            /Artifact BMC BT /F1 12 Tf 72 660 Td (Hello) Tj ET EMC";
        let doc = document(helvetica, &[content]);
        let after = blanked(&doc, &[0, 2]).unwrap();
        let marks = |doc: &Document| -> Vec<(String, Vec<Object>)> {
            operations(doc)
                .into_iter()
                .filter(|operation| matches!(operation.operator.as_str(), "BDC" | "BMC" | "EMC"))
                .map(|operation| (operation.operator, operation.operands))
                .collect()
        };
        assert_eq!(marks(&after), marks(&doc));
        assert_eq!(marks(&after).len(), 6);
        assert_eq!(
            marks(&after)[0].1[1],
            Object::Dictionary(dictionary! { "MCID" => 0 })
        );
        // Everything but the two shows is byte-identical.
        let source = index_page(&doc, 0).unwrap();
        let bytes = stream_bytes(&after, 0);
        let (first, last) = (
            source.shows[0].span.clone().unwrap(),
            source.shows[2].span.clone().unwrap(),
        );
        assert_eq!(bytes[..first.start], content[..first.start]);
        assert_eq!(
            bytes[bytes.len() - (content.len() - last.end)..],
            content[last.end..]
        );
        let middle = &content[first.end..last.start];
        assert!(bytes.windows(middle.len()).any(|window| window == middle));
    }

    #[test]
    fn append_wraps_original_content_in_q_and_q() {
        let doc = document(
            helvetica,
            &[b"BT /F1 12 Tf 72 700 Td (Hello) Tj", b" (World) Tj ET"],
        );
        let source = index_page(&doc, 0).unwrap();
        let patches = blank_shows(&source, &[1]).unwrap();
        let mut after = doc.clone();
        let appended: &[u8] =
            b"/PdfEditorBlock <</id 1>> BDC BT /F1 12 Tf 72 600 Td (New) Tj ET EMC";
        apply_patches(&mut after, &source, &patches, Some(appended)).unwrap();
        let (streams, _) = page_streams(&after, source.page_id).unwrap();
        assert_eq!(streams.len(), source.streams.len() + 2);
        assert_eq!(&streams[1..3], source.streams.as_slice());
        assert_eq!(stream_bytes(&after, 0), b"q\n");
        assert_eq!(stream_bytes(&after, 1), stream_bytes(&doc, 0));
        let last = stream_bytes(&after, 3);
        assert!(last.starts_with(b"Q\n"), "{last:?}");
        assert!(last.ends_with(appended));
        let reindexed = index_page(&after, 0).unwrap();
        assert!(reindexed.balanced);
        let texts: Vec<_> = reindexed
            .shows
            .iter()
            .map(|show| show.text.as_str())
            .collect();
        assert_eq!(texts, ["Hello", "", "New"]);
        assert_eq!(reindexed.shows[2].editor_mark, Some(1));
    }

    #[test]
    fn a_refused_patch_leaves_the_document_untouched() {
        let content: &[u8] = b"BT /F1 12 Tf 72 700 Td (Hello) Tj (World) Tj ET";
        let doc = document(helvetica, &[content]);
        let source = index_page(&doc, 0).unwrap();
        let mut patches = blank_shows(&source, &[0, 1]).unwrap();
        patches[1].span = patches[0].span.start + 1..patches[1].span.end;
        let mut after = doc.clone();
        let result = apply_patches(&mut after, &source, &patches, Some(b"BT ET"));
        assert!(matches!(result, Err(CoreError::InvalidRequest(_))));
        assert_eq!(after.objects, doc.objects);
        assert_eq!(after.max_id, doc.max_id);

        patches.truncate(1);
        patches[0].span.end = content.len() + 1;
        assert!(apply_patches(&mut after, &source, &patches, None).is_err());
        assert_eq!(after.objects, doc.objects);

        // A listed show must be locatable, and a stale index is refused.
        assert!(blank_shows(&source, &[2]).is_err());
        let other = document(helvetica, &[content]);
        let mut other_source = index_page(&other, 0).unwrap();
        other_source.streams[0] = (999, 0);
        assert!(apply_patches(&mut after, &other_source, &[], Some(b"BT ET")).is_err());
        assert_eq!(after.objects, doc.objects);
    }

    #[test]
    fn a_stream_shared_with_another_page_is_isolated_before_blanking() {
        let mut doc = document(helvetica, &[b"BT /F1 12 Tf 72 700 Td (Hello) Tj ET"]);
        let first = doc.page_iter().next().unwrap();
        let mut copy = doc.get_dictionary(first).unwrap().clone();
        let pages = copy.get(b"Parent").unwrap().as_reference().unwrap();
        copy.set("Resources", copy.get(b"Resources").unwrap().clone());
        let second = doc.add_object(copy);
        let kids = doc.get_dictionary_mut(pages).unwrap();
        kids.set("Kids", vec![first.into(), second.into()]);
        kids.set("Count", 2);
        let shared = page_streams(&doc, second).unwrap().0;

        let after = blanked(&doc, &[0]).unwrap();
        assert_eq!(page_streams(&after, second).unwrap().0, shared);
        assert_eq!(after.objects[&shared[0]], doc.objects[&shared[0]]);
        assert_ne!(page_streams(&after, first).unwrap().0, shared);
        assert_eq!(index_page(&after, 0).unwrap().shows[0].text, "");
    }

    const SCALE: f32 = 2.0;

    fn render(worker: &DocWorker, doc: &Document) -> image::GrayImage {
        let mut bytes = Vec::new();
        doc.clone().save_to(&mut bytes).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("render.pdf");
        std::fs::write(&path, &bytes).unwrap();
        let id = worker.open(path, None).unwrap().id;
        let png = worker
            .render_tile(TileRequest {
                doc: id,
                page: 0,
                scale: SCALE,
                x: 0,
                y: 0,
                w: (612.0 * SCALE) as u32,
                h: (792.0 * SCALE) as u32,
            })
            .unwrap();
        worker.close(id).unwrap();
        image::load_from_memory(&png).unwrap().to_luma8()
    }

    /// A box in displayed points, top-left origin: (left, top, right, bottom).
    type Area = (f32, f32, f32, f32);

    /// Pixels change only inside `removed`, and nothing dark is left there.
    fn assert_only_removed(before: &image::GrayImage, after: &image::GrayImage, removed: &[Area]) {
        let inside = |x: u32, y: u32| {
            let (x, y) = (x as f32 / SCALE, y as f32 / SCALE);
            removed
                .iter()
                .any(|&(left, top, right, bottom)| x >= left && x < right && y >= top && y < bottom)
        };
        let mut erased = 0;
        for ((x, y, old), new) in before.enumerate_pixels().zip(after.pixels()) {
            if inside(x, y) {
                assert!(new.0[0] > 200, "ink left at ({x}, {y})");
                erased += usize::from(old.0[0] < 128);
            } else {
                assert!(old.0[0].abs_diff(new.0[0]) <= 2, "pixel ({x}, {y}) changed");
            }
        }
        assert!(erased > 50, "{erased} dark pixels erased");
    }

    #[test]
    fn blanking_latin_text_changes_no_pixels_outside_it() {
        let doc = document(
            helvetica,
            &[b"BT /F1 12 Tf 72 700 Td (Hello) Tj (World) Tj ET"],
        );
        let worker = worker();
        let after = blanked(&doc, &[0]).unwrap();
        // Hello spans 27.336 pt from the origin, 12 pt above and 4 pt below the baseline.
        assert_only_removed(
            &render(&worker, &doc),
            &render(&worker, &after),
            &[(71.0, 80.0, 72.0 + 27.0, 96.0)],
        );
    }

    #[test]
    fn blanking_identity_h_text_changes_no_pixels_outside_it() {
        let mut doc = document(helvetica, &[b""]);
        let page = doc.page_iter().next().unwrap();
        let first = "Съешь";
        let rest = " же ещё";
        let chars: BTreeSet<char> = format!("{first}{rest}").chars().collect();
        let face = bundled(FontClass::Sans, false, false);
        let embedded = embed_subset(&mut doc, page, &face, &chars).unwrap();
        let hex = |text: &str| -> Object {
            Object::String(
                text.chars()
                    .flat_map(|ch| embedded.codes[&ch].to_be_bytes())
                    .collect(),
                StringFormat::Hexadecimal,
            )
        };
        let content = Content {
            operations: vec![
                Operation::new("BT", vec![]),
                Operation::new(
                    "Tf",
                    vec![Object::Name(embedded.resource.clone()), 12.into()],
                ),
                Operation::new("Td", vec![72.into(), 700.into()]),
                Operation::new("Tj", vec![hex(first)]),
                Operation::new("Tj", vec![hex(rest)]),
                Operation::new("ET", vec![]),
            ],
        };
        let (streams, _) = page_streams(&doc, page).unwrap();
        doc.objects.insert(
            streams[0],
            Object::Stream(Stream::new(Dictionary::new(), content.encode().unwrap())),
        );
        let source = index_page(&doc, 0).unwrap();
        assert!(matches!(
            source.fonts[source.shows[0].font].kind,
            SourceFontKind::Identity { .. }
        ));
        let width: f32 = first
            .chars()
            .map(|ch| face.advance_em(ch).unwrap() * 12.0)
            .sum();
        assert!(close(source.shows[0].advance.unwrap(), width));

        let worker = worker();
        let after = blanked(&doc, &[0]).unwrap();
        assert_others_kept(&doc, &after, &[0]);
        assert_only_removed(
            &render(&worker, &doc),
            &render(&worker, &after),
            &[(71.0, 80.0, 72.0 + width - 0.5, 96.0)],
        );
    }

    fn block_text(block: &crate::TextBlock) -> String {
        block
            .content
            .paragraphs
            .iter()
            .flat_map(|paragraph| &paragraph.runs)
            .map(|run| run.text.as_str())
            .collect()
    }

    fn blocks(worker: &DocWorker, doc: &Document) -> Vec<crate::TextBlock> {
        let mut bytes = Vec::new();
        doc.clone().save_to(&mut bytes).unwrap();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("blocks.pdf");
        std::fs::write(&path, &bytes).unwrap();
        let id = worker.open(path, None).unwrap().id;
        let blocks = worker.text_blocks(id, 0).unwrap();
        worker.close(id).unwrap();
        blocks
    }

    #[test]
    fn blanking_the_fixture_cyrillic_block_leaves_the_rest_of_the_page() {
        let path =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/text_blocks.pdf");
        let doc = Document::load(path).unwrap();
        let worker = worker();
        let before_blocks = blocks(&worker, &doc);
        let block = before_blocks
            .iter()
            .find(|block| block_text(block).starts_with("Съешь"))
            .unwrap();
        assert!(block.editable);
        let rect = block.rect;
        let source = index_page(&doc, 0).unwrap();
        let shows: Vec<usize> = (0..source.shows.len())
            .filter(|&index| {
                let show = &source.shows[index];
                let top = 792.0 - show.position.unwrap().y;
                !show.text.trim().is_empty()
                    && block_text(block).contains(show.text.trim())
                    && top >= rect.y
                    && top <= rect.y + rect.h
            })
            .collect();
        assert_eq!(shows.len(), 2);
        for &index in &shows {
            let font = &source.fonts[source.shows[index].font];
            assert!(matches!(font.kind, SourceFontKind::Identity { .. }));
        }

        let after = blanked(&doc, &shows).unwrap();
        assert_only_removed(
            &render(&worker, &doc),
            &render(&worker, &after),
            &[(
                rect.x - 1.0,
                rect.y - 1.0,
                rect.x + rect.w + 1.0,
                rect.y + rect.h + 1.0,
            )],
        );
        let kept: Vec<String> = before_blocks
            .iter()
            .filter(|other| other.id != block.id)
            .map(block_text)
            .collect();
        let after_texts: Vec<String> = blocks(&worker, &after).iter().map(block_text).collect();
        assert_eq!(after_texts, kept);
    }
}
