//! Writes laid-out text as content stream instructions, inside one `/PdfEditorBlock` marked
//! content section so the editor recognises its own text later.

use std::collections::HashMap;

use crate::geometry::PageFrame;

use super::content_stream::decimal;
use super::layout::Placed;

/// How a font's codes are written.
pub(crate) enum Encoder {
    /// A simple font: one byte per character.
    OneByte(HashMap<char, u8>),
    /// An Identity-H font: two big-endian bytes per character.
    TwoByte(HashMap<char, u16>),
}

/// A font as the writer uses it: its resource name on the page and its codes.
pub(crate) struct WriteFont {
    pub resource: Vec<u8>,
    pub encoder: Encoder,
    /// Whether whitespace is written with the font's space code. When false, each whitespace
    /// character becomes a `TJ` offset of `-space_em × 1000`.
    pub space_glyph: bool,
    pub space_em: f32,
}

enum Piece {
    Code(u16),
    Gap,
}

impl WriteFont {
    fn piece(&self, ch: char) -> Option<Piece> {
        // `Measure` sets every whitespace character as a space, so the writer does too.
        let ch = if ch.is_whitespace() {
            if !self.space_glyph {
                return Some(Piece::Gap);
            }
            ' '
        } else {
            ch
        };
        match &self.encoder {
            Encoder::OneByte(codes) => codes.get(&ch).map(|&code| Piece::Code(code.into())),
            Encoder::TwoByte(codes) => codes.get(&ch).map(|&code| Piece::Code(code)),
        }
    }

    /// The characters of `text` this font cannot write, in order, without repeats.
    pub(crate) fn missing(&self, text: &str) -> Vec<char> {
        let mut missing = Vec::new();
        for ch in text.chars() {
            if self.piece(ch).is_none() && !missing.contains(&ch) {
                missing.push(ch);
            }
        }
        missing
    }

    /// A string operand: hex for two-byte codes, a literal for one-byte codes.
    fn string(&self, codes: &[u16]) -> String {
        match self.encoder {
            Encoder::TwoByte(_) => {
                let hex: String = codes.iter().map(|code| format!("{code:04X}")).collect();
                format!("<{hex}>")
            }
            Encoder::OneByte(_) => {
                let mut literal = String::from("(");
                for &code in codes {
                    match code as u8 {
                        byte @ (b'(' | b')' | b'\\') => {
                            literal.push('\\');
                            literal.push(byte as char);
                        }
                        byte @ 0x20..=0x7e => literal.push(byte as char),
                        byte => literal.push_str(&format!("\\{byte:03o}")),
                    }
                }
                literal.push(')');
                literal
            }
        }
    }
}

/// A PDF name, with delimiters, whitespace and non-ASCII bytes written as `#xx`.
fn name(bytes: &[u8]) -> String {
    let mut name = String::from("/");
    for &byte in bytes {
        if byte.is_ascii_graphic() && !b"#()<>[]{}/%".contains(&byte) {
            name.push(byte as char);
        } else {
            name.push_str(&format!("#{byte:02X}"));
        }
    }
    name
}

/// The show instruction uses Tj for unadjusted codes, otherwise TJ with offsets
/// for justification and spaces the font cannot draw.
fn show(font: &WriteFont, text: &str, extra_space_em: f64) -> String {
    let mut parts = Vec::new();
    let mut codes = Vec::new();
    for (ch, piece) in text.chars().filter_map(|ch| Some((ch, font.piece(ch)?))) {
        let extra = if ch == ' ' { extra_space_em } else { 0.0 };
        let gap_em = match piece {
            Piece::Code(code) => {
                codes.push(code);
                if extra == 0.0 {
                    continue;
                }
                extra
            }
            Piece::Gap => f64::from(font.space_em) + extra,
        };
        if !codes.is_empty() {
            parts.push(font.string(&std::mem::take(&mut codes)));
        }
        parts.push(decimal(-gap_em * 1000.0));
    }
    if !codes.is_empty() {
        parts.push(font.string(&codes));
    }
    match parts.as_slice() {
        [single] if single.starts_with(['<', '(']) => format!("{single} Tj"),
        _ => format!("[{}] TJ", parts.join(" ")),
    }
}

/// The visible text shows written to the candidate, in content-stream order.
pub(super) fn emitted_runs(placed: &[Placed]) -> impl Iterator<Item = (&Placed, &str)> {
    placed
        .chunk_by(|left, right| left.baseline == right.baseline)
        .flat_map(|line| {
            let last_visible = line.iter().rposition(|item| !item.text.trim().is_empty());
            line.iter().enumerate().filter_map(move |(index, item)| {
                let text = if last_visible == Some(index) {
                    item.text.trim_end()
                } else {
                    &item.text
                };
                (!text.trim().is_empty()).then_some((item, text))
            })
        })
}

/// The content of one appended block: each placed run in its own text object, positioned by an
/// upright `Tm` at its displayed pen origin, all inside `/PdfEditorBlock <</id mark_id>> BDC`.
/// Whitespace that ends a line is not written; it has no ink and only widens the read-back box.
pub(crate) fn emit_block(
    placed: &[Placed],
    fonts: &[WriteFont],
    frame: PageFrame,
    mark_id: i64,
) -> Vec<u8> {
    let mut out = format!("/PdfEditorBlock <</id {mark_id}>> BDC\n");
    for (item, text) in emitted_runs(placed) {
        let font = &fonts[item.font];
        let m = frame.upright_text_matrix(item.x, item.baseline);
        let [r, g, b] = item
            .color
            .map(|channel| decimal(f64::from(channel) / 255.0));
        let matrix = [m.a(), m.b(), m.c(), m.d(), m.e(), m.f()]
            .map(|value| decimal(f64::from(value)))
            .join(" ");
        out.push_str(&format!(
            "BT\n{} {} Tf\n{r} {g} {b} rg\n{matrix} Tm\n{}\nET\n",
            name(&font.resource),
            decimal(f64::from(item.size)),
            show(
                font,
                text,
                f64::from(item.word_spacing) / f64::from(item.size)
            ),
        ));
        if let Some((left, right, center, thickness)) = item.underline {
            // Page rotations are quarter turns, so the displayed rectangle maps to an
            // axis-aligned user-space rectangle through its two opposite corners.
            let top = frame.upright_text_matrix(left, center - thickness / 2.0);
            let bottom = frame.upright_text_matrix(right, center + thickness / 2.0);
            let [x, y, w, h] = [
                top.e().min(bottom.e()),
                top.f().min(bottom.f()),
                (top.e() - bottom.e()).abs(),
                (top.f() - bottom.f()).abs(),
            ]
            .map(|value| decimal(f64::from(value)));
            out.push_str(&format!(
                "/PdfEditorUnderline BMC\n{x} {y} {w} {h} re\nf\nEMC\n"
            ));
        }
    }
    out.push_str("EMC\n");
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    use lopdf::content::Content;
    use lopdf::Object;
    use pdfium_render::prelude::PdfPageRenderRotation;

    use super::*;

    fn frame() -> PageFrame {
        PageFrame::for_test(0.0, 0.0, 612.0, 792.0, PdfPageRenderRotation::None)
    }

    fn placed(text: &str, font: usize, x: f32, baseline: f32) -> Placed {
        Placed {
            text: text.into(),
            font,
            size: 12.0,
            color: [255, 0, 0],
            x,
            width: 10.0,
            baseline,
            word_spacing: 0.0,
            underline: None,
        }
    }

    fn simple(space_glyph: bool) -> WriteFont {
        let codes = "Hi ()\\é"
            .chars()
            .map(|ch| (ch, if ch == 'é' { 0xe9 } else { ch as u8 }))
            .collect();
        WriteFont {
            resource: b"F1".to_vec(),
            encoder: Encoder::OneByte(codes),
            space_glyph,
            space_em: 0.25,
        }
    }

    fn two_byte() -> WriteFont {
        WriteFont {
            resource: b"Ed 1".to_vec(),
            encoder: Encoder::TwoByte(HashMap::from([('П', 0x0102), (' ', 3), ('р', 0x0a0b)])),
            space_glyph: true,
            space_em: 0.26,
        }
    }

    fn operations(bytes: &[u8]) -> Vec<(String, Vec<Object>)> {
        Content::decode_strict(bytes)
            .unwrap()
            .operations
            .into_iter()
            .map(|operation| (operation.operator, operation.operands))
            .collect()
    }

    #[test]
    fn emits_one_marked_section_with_a_text_object_per_run() {
        let fonts = [simple(true), two_byte()];
        let bytes = emit_block(
            &[
                placed("Hi ", 0, 72.0, 100.0),
                placed("Пр р ", 1, 90.0, 100.0),
            ],
            &fonts,
            frame(),
            7,
        );
        let text = String::from_utf8(bytes.clone()).unwrap();
        assert!(
            text.starts_with("/PdfEditorBlock <</id 7>> BDC\n"),
            "{text}"
        );
        assert!(text.ends_with("EMC\n"), "{text}");
        let operations = operations(&bytes);
        let operators: Vec<_> = operations.iter().map(|(op, _)| op.as_str()).collect();
        assert_eq!(
            operators,
            [
                "BDC", "BT", "Tf", "rg", "Tm", "Tj", "ET", "BT", "Tf", "rg", "Tm", "Tj", "ET",
                "EMC"
            ]
        );
        // The first run keeps its trailing space (more text follows on the line); the second
        // ends the line, so its trailing space is dropped.
        assert_eq!(operations[5].1, [Object::string_literal("Hi ")]);
        assert_eq!(
            operations[11].1,
            [Object::String(
                vec![1, 2, 0x0a, 0x0b, 0, 3, 0x0a, 0x0b],
                lopdf::StringFormat::Hexadecimal
            )]
        );
        assert_eq!(operations[8].1[0], Object::Name(b"Ed 1".to_vec()));
        assert_eq!(operations[3].1, [1.into(), 0.into(), 0.into()]);
        // Displayed (72, 100) on an unrotated 792 pt page is user (72, 692).
        assert_eq!(
            operations[4].1,
            [
                1.into(),
                0.into(),
                0.into(),
                1.into(),
                72.into(),
                692.into()
            ]
        );
    }

    #[test]
    fn spaces_without_a_glyph_become_tj_offsets() {
        let bytes = emit_block(
            &[placed("Hi Hi", 0, 72.0, 100.0)],
            &[simple(false)],
            frame(),
            1,
        );
        let operations = operations(&bytes);
        let show = operations.iter().find(|(op, _)| op == "TJ").unwrap();
        assert_eq!(
            show.1,
            [Object::Array(vec![
                Object::string_literal("Hi"),
                Object::Integer(-250),
                Object::string_literal("Hi"),
            ])]
        );
    }

    #[test]
    fn whitespace_is_written_as_a_space_and_literals_are_escaped() {
        let font = simple(true);
        assert_eq!(font.missing("Hi\u{a0}H\tx"), ['x']);
        assert_eq!(show(&font, "(H\u{a0}i)\\é", 0.0), "(\\(H i\\)\\\\\\351) Tj");
    }

    #[test]
    fn names_escape_delimiters_and_whitespace() {
        assert_eq!(name(b"F1"), "/F1");
        assert_eq!(name(b"A B/#"), "/A#20B#2F#23");
    }

    #[test]
    fn a_line_of_only_whitespace_writes_no_text_object() {
        let bytes = emit_block(&[placed("  ", 0, 72.0, 100.0)], &[simple(true)], frame(), 2);
        assert_eq!(bytes, b"/PdfEditorBlock <</id 2>> BDC\nEMC\n");
    }

    #[test]
    fn underline_is_a_marked_path_in_displayed_coordinates() {
        let frame = PageFrame::for_test(10.0, 20.0, 612.0, 792.0, PdfPageRenderRotation::Degrees90);
        let mut item = placed("Hi", 0, 72.0, 100.0);
        item.underline = Some((72.0, 82.0, 102.0, 2.0));
        let bytes = emit_block(&[item], &[simple(true)], frame, 4);
        let operations = operations(&bytes);
        let underline = &operations[7..11];
        assert_eq!(
            underline,
            [
                (
                    "BMC".into(),
                    vec![Object::Name(b"PdfEditorUnderline".to_vec())]
                ),
                (
                    "re".into(),
                    vec![111.into(), 92.into(), 2.into(), 10.into()]
                ),
                ("f".into(), vec![]),
                ("EMC".into(), vec![]),
            ]
        );
    }

    #[test]
    fn justified_two_byte_text_uses_adjusted_array_shows() {
        let mut item = placed("П р ", 0, 72.0, 100.0);
        item.word_spacing = 3.0;
        let bytes = emit_block(&[item], &[two_byte()], frame(), 5);
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("[<01020003> -250 <0A0B>] TJ\n"), "{text}");
    }

    #[test]
    fn justified_spaces_without_glyphs_add_to_their_base_gap() {
        let mut item = placed("Hi Hi", 0, 72.0, 100.0);
        item.word_spacing = 3.0;
        let bytes = emit_block(&[item], &[simple(false)], frame(), 5);
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("[(Hi) -500 (Hi)] TJ\n"), "{text}");
    }
}
