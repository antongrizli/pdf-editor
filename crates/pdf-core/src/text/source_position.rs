//! Conservative PDF text positioning used to match source instructions to rendered runs.

use std::collections::HashSet;

use lopdf::content::Operation;
use lopdf::Object;
use pdfium_render::prelude::PdfMatrix;

use crate::{CoreError, CoreResult};

/// A text show's pen origin in PDF user space (before the page's rotation and crop), with the
/// effective font size. This is not the ink box: `TextBlock.rect` starts at the first glyph's
/// left side bearing, while this is where the writer must place the pen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TextPosition {
    pub x: f32,
    pub y: f32,
    pub size: f32,
}

impl TextPosition {
    pub(crate) fn matches(self, other: Self) -> bool {
        const TOLERANCE_PT: f32 = 0.05;
        (self.x - other.x).abs() <= TOLERANCE_PT
            && (self.y - other.y).abs() <= TOLERANCE_PT
            && (self.size - other.size).abs() <= TOLERANCE_PT
    }
}

#[derive(Clone, Copy)]
struct Graphics {
    matrix: PdfMatrix,
    size: Option<f32>,
    leading: f32,
    rise: f32,
    render_mode: i64,
    character_spacing: f32,
    word_spacing: f32,
    horizontal_scale: f32,
    clipped: bool,
    opaque: bool,
}

impl Default for Graphics {
    fn default() -> Self {
        Self {
            matrix: PdfMatrix::IDENTITY,
            size: None,
            leading: 0.0,
            rise: 0.0,
            render_mode: 0,
            character_spacing: 0.0,
            word_spacing: 0.0,
            horizontal_scale: 1.0,
            clipped: false,
            opaque: false,
        }
    }
}

#[derive(Default)]
pub(super) struct Positions {
    /// Names of `/ExtGState` resources known not to change the font, the text or how it paints.
    plain_states: HashSet<Vec<u8>>,
    graphics: Graphics,
    saved: Vec<Graphics>,
    line: Option<PdfMatrix>,
    current: Option<PdfMatrix>,
    marked: Vec<bool>,
    opaque_marks: usize,
}

fn unsupported() -> CoreError {
    CoreError::InvalidRequest("Cannot resolve this PDF text position safely".into())
}

fn number(value: &Object) -> CoreResult<f32> {
    value
        .as_float()
        .ok()
        .filter(|value| value.is_finite())
        .ok_or_else(unsupported)
}

fn matrix(operands: &[Object]) -> CoreResult<PdfMatrix> {
    let [a, b, c, d, e, f] = operands else {
        return Err(unsupported());
    };
    Ok(PdfMatrix::new(
        number(a)?,
        number(b)?,
        number(c)?,
        number(d)?,
        number(e)?,
        number(f)?,
    ))
}

/// One element of a text show, for computing how far it moves the pen.
pub(super) enum Glyph {
    /// A glyph whose width is known in ems (or unknown). `word_space` is true for the
    /// single-byte code 32, the only code word spacing applies to.
    Code {
        width_em: Option<f32>,
        word_space: bool,
    },
    /// A numeric `TJ` adjustment in thousandths of an em.
    Adjust(f32),
}

pub(super) struct ShowPosition {
    pub position: TextPosition,
    pub supported: bool,
}

impl Positions {
    pub(super) fn new(plain_states: HashSet<Vec<u8>>) -> Self {
        Self {
            plain_states,
            ..Self::default()
        }
    }

    pub(super) fn observe(&mut self, operation: &Operation) -> CoreResult<Option<ShowPosition>> {
        let args = operation.operands.as_slice();
        match (operation.operator.as_str(), args) {
            ("q", []) => self.saved.push(self.graphics),
            ("Q", []) => self.graphics = self.saved.pop().ok_or_else(unsupported)?,
            ("cm", _) => self.graphics.matrix = matrix(args)?.multiply(self.graphics.matrix),
            ("W" | "W*", []) => self.graphics.clipped = true,
            ("gs", [Object::Name(name)]) if self.plain_states.contains(name) => {}
            // An external graphics state can set the effective font or introduce a soft mask.
            ("gs", _) => self.graphics.opaque = true,
            ("BT", []) => {
                self.line = Some(PdfMatrix::IDENTITY);
                self.current = self.line;
            }
            ("ET", []) => {
                self.line = None;
                self.current = None;
            }
            ("Tm", _) => {
                self.line = Some(matrix(args)?);
                self.current = self.line;
            }
            ("Td" | "TD", [x, y]) => {
                let (x, y) = (number(x)?, number(y)?);
                if operation.operator == "TD" {
                    self.graphics.leading = -y;
                }
                self.translate_line(x, y);
            }
            ("T*", []) => self.translate_line(0.0, -self.graphics.leading),
            ("TL", [leading]) => self.graphics.leading = number(leading)?,
            ("Tf", [Object::Name(_), size]) => self.graphics.size = Some(number(size)?),
            ("Tc", [spacing]) => self.graphics.character_spacing = number(spacing)?,
            ("Tw", [spacing]) => self.graphics.word_spacing = number(spacing)?,
            ("Tz", [scale]) => self.graphics.horizontal_scale = number(scale)? / 100.0,
            ("Ts", [rise]) => self.graphics.rise = number(rise)?,
            ("Tr", [mode]) => {
                self.graphics.render_mode = mode.as_i64().map_err(|_| unsupported())?
            }
            ("BMC", [Object::Name(tag)]) => self.push_mark(tag == b"OC"),
            ("BDC", [Object::Name(tag), properties]) => {
                // An indirect property list may carry ActualText. Avoid assuming its contents.
                let opaque = tag == b"OC"
                    || !matches!(properties, Object::Dictionary(dict) if !dict.has(b"ActualText"));
                self.push_mark(opaque);
            }
            ("EMC", []) => {
                self.opaque_marks -= usize::from(self.marked.pop().ok_or_else(unsupported)?)
            }
            ("Tj" | "TJ" | "'" | "\"", _) => {
                if operation.operator == "\"" {
                    let [word, character, _] = args else {
                        return Err(unsupported());
                    };
                    self.graphics.word_spacing = number(word)?;
                    self.graphics.character_spacing = number(character)?;
                }
                if matches!(operation.operator.as_str(), "'" | "\"") {
                    self.translate_line(0.0, -self.graphics.leading);
                }
                let position = self.current.zip(self.graphics.size).map(|(text, size)| {
                    let matrix = text.multiply(self.graphics.matrix);
                    ShowPosition {
                        position: TextPosition {
                            x: matrix.e() + matrix.c() * self.graphics.rise,
                            y: matrix.f() + matrix.d() * self.graphics.rise,
                            size: size * matrix.c().hypot(matrix.d()),
                        },
                        supported: !self.graphics.clipped
                            && !self.graphics.opaque
                            && self.graphics.render_mode == 0
                            && self.graphics.rise == 0.0
                            && self.opaque_marks == 0,
                    }
                });
                // A clipping text show can establish a clip for subsequent painting.
                self.graphics.clipped |= (4..=7).contains(&self.graphics.render_mode);
                return Ok(position);
            }
            (
                "Td" | "TD" | "TL" | "Tf" | "Ts" | "Tr" | "Tc" | "Tw" | "Tz" | "BMC" | "BDC"
                | "EMC",
                _,
            ) => return Err(unsupported()),
            _ => {}
        }
        Ok(None)
    }

    /// A show changes the text matrix but leaves the line matrix in place.
    /// If any widths are unknown, the next explicit positioning instruction
    /// can recover the origin without guessing the preceding glyph advance.
    /// Returns the show's horizontal advance in unscaled text space, including `Tz`.
    pub(super) fn advance(&mut self, glyphs: impl IntoIterator<Item = Glyph>) -> Option<f32> {
        if self.graphics.opaque {
            self.forget_advance();
            return None;
        }
        let graphics = self.graphics;
        let advance = graphics
            .size
            .and_then(|size| {
                let size = f64::from(size);
                glyphs
                    .into_iter()
                    .try_fold(0.0, |distance, glyph| match glyph {
                        Glyph::Code {
                            width_em,
                            word_space,
                        } => {
                            let word = if word_space {
                                graphics.word_spacing
                            } else {
                                0.0
                            };
                            Some(
                                distance
                                    + f64::from(width_em?) * size
                                    + f64::from(word + graphics.character_spacing),
                            )
                        }
                        Glyph::Adjust(amount) => Some(distance - f64::from(amount) / 1000.0 * size),
                    })
            })
            .map(|delta| (delta * f64::from(graphics.horizontal_scale)) as f32)
            .filter(|advance| advance.is_finite());
        self.current = self
            .current
            .zip(advance)
            .map(|(text, x)| PdfMatrix::new(1.0, 0.0, 0.0, 1.0, x, 0.0).multiply(text));
        advance
    }

    /// The font size (the `Tf` operand) and horizontal scale (`Tz` / 100) in force.
    pub(super) fn text_scale(&self) -> Option<(f32, f32)> {
        self.graphics
            .size
            .map(|size| (size, self.graphics.horizontal_scale))
    }

    pub(super) fn forget_advance(&mut self) {
        self.current = None;
    }

    pub(super) fn balanced(&self) -> bool {
        self.marked.is_empty() && self.saved.is_empty()
    }

    fn translate_line(&mut self, x: f32, y: f32) {
        let translation = PdfMatrix::new(1.0, 0.0, 0.0, 1.0, x, y);
        self.line = self.line.map(|line| translation.multiply(line));
        self.current = self.line;
    }

    fn push_mark(&mut self, opaque: bool) {
        self.marked.push(opaque);
        self.opaque_marks += usize::from(opaque);
    }
}
