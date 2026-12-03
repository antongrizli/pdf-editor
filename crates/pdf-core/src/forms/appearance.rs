//! Widget appearance streams for form fields. A new appearance keeps the widget's own background and
//! border (`/MK`, `/BS`), then draws the value inside them.

use lopdf::{dictionary, Dictionary, Document, Object, Stream, Writer};

use crate::error::CoreResult;
use crate::geometry::PageFrame;
use crate::markup::{refused, upright_box, wrap, AnnotationFont};
use crate::RectPt;

const PADDING: f32 = 2.0;
const LINE_HEIGHT: f32 = 1.2;

pub(super) struct TextStyle {
    /// Font size in points; 0 picks one that fits the widget.
    pub size: f32,
    pub color: [f32; 3],
    pub align: u8,
    pub multiline: bool,
    pub comb: Option<u32>,
}

/// Background and border of a widget, from `/MK` and `/BS`.
pub(super) struct Mk {
    pub background: Option<[f32; 3]>,
    pub border: Option<[f32; 3]>,
    pub border_width: f32,
}

fn components(doc: &Document, object: Option<&Object>) -> Option<[f32; 3]> {
    let values: Vec<f32> = doc
        .dereference(object?)
        .ok()?
        .1
        .as_array()
        .ok()?
        .iter()
        .map(|n| doc.dereference(n).ok()?.1.as_float().ok())
        .collect::<Option<_>>()?;
    match values.as_slice() {
        [g] => Some([*g; 3]),
        [r, g, b] => Some([*r, *g, *b]),
        [c, m, y, k] => Some([
            (1.0 - c) * (1.0 - k),
            (1.0 - m) * (1.0 - k),
            (1.0 - y) * (1.0 - k),
        ]),
        _ => None,
    }
}

pub(super) fn read_mk(doc: &Document, widget: &Dictionary) -> Mk {
    let mk = widget
        .get_deref(b"MK", doc)
        .ok()
        .and_then(|m| m.as_dict().ok());
    let border_width = widget
        .get_deref(b"BS", doc)
        .ok()
        .and_then(|b| b.as_dict().ok())
        .and_then(|b| b.get(b"W").ok())
        .and_then(|w| w.as_float().ok())
        .filter(|w| w.is_finite() && *w >= 0.0)
        .unwrap_or(1.0);
    Mk {
        background: mk.and_then(|m| components(doc, m.get(b"BG").ok())),
        border: mk.and_then(|m| components(doc, m.get(b"BC").ok())),
        border_width: border_width.min(10.0),
    }
}

fn show(
    content: &mut Vec<u8>,
    font: &AnnotationFont,
    x: f32,
    y: f32,
    line: &str,
) -> CoreResult<()> {
    content.extend_from_slice(format!("1 0 0 1 {x:.3} {y:.3} Tm ").as_bytes());
    Writer::write_object(content, &font.encode(line))
        .map_err(|_| refused("The text could not be written"))?;
    content.extend_from_slice(b" Tj\n");
    Ok(())
}

/// The frame of a widget as a form XObject: matrix upright on a rotated page, background and
/// border from `mk`, then `body` (already positioned in a `w` x `h` box) clipped inside the border.
fn widget_form(
    frame: PageFrame,
    rect: RectPt,
    mk: &Mk,
    font: Option<&AnnotationFont>,
    tag: &str,
    body: Vec<u8>,
) -> Stream {
    let (w, h) = (rect.w, rect.h);
    let (_, matrix) = upright_box(frame, rect, w, h);
    let mut content = Vec::new();
    if let Some([r, g, b]) = mk.background {
        content.extend_from_slice(
            format!("q {r:.4} {g:.4} {b:.4} rg 0 0 {w:.3} {h:.3} re f Q\n").as_bytes(),
        );
    }
    if let (Some([r, g, b]), bw) = (mk.border, mk.border_width) {
        if bw > 0.0 {
            let half = bw / 2.0;
            content.extend_from_slice(
                format!(
                    "q {r:.4} {g:.4} {b:.4} RG {bw:.3} w {half:.3} {half:.3} {:.3} {:.3} re S Q\n",
                    w - bw,
                    h - bw
                )
                .as_bytes(),
            );
        }
    }
    let inset = mk.border_width.min(w / 4.0).min(h / 4.0);
    content.extend_from_slice(
        format!(
            "/{tag} BMC q {inset:.3} {inset:.3} {:.3} {:.3} re W n\n",
            w - 2.0 * inset,
            h - 2.0 * inset
        )
        .as_bytes(),
    );
    content.extend_from_slice(&body);
    content.extend_from_slice(b"Q EMC\n");
    let mut resources = Dictionary::new();
    if let Some(font) = font {
        resources.set("Font", dictionary! { "F" => font.id });
    }
    Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form", "Resources" => resources,
            "BBox" => vec![0.into(), 0.into(), Object::Real(w), Object::Real(h)],
            "Matrix" => matrix.iter().map(|v| Object::Real(*v)).collect::<Vec<_>>(),
        },
        content,
    )
}

/// The appearance of a text field showing `text` (for a password field, the dots to draw).
pub(super) fn text_appearance(
    font: &AnnotationFont,
    frame: PageFrame,
    rect: RectPt,
    text: &str,
    style: &TextStyle,
    mk: &Mk,
) -> CoreResult<Stream> {
    let (w, h) = (rect.w, rect.h);
    let inner_w = (w - 2.0 * PADDING).max(1.0);
    let size = if style.size > 0.0 {
        style.size
    } else if style.multiline {
        12.0
    } else {
        ((h - 4.0) * 0.9).clamp(4.0, 12.0)
    };
    let [r, g, b] = style.color;
    let mut body = format!("BT /F {size:.3} Tf {r:.4} {g:.4} {b:.4} rg\n").into_bytes();
    let width_of = |s: &str| s.chars().map(|c| font.advance(c)).sum::<f32>() * size;
    if let Some(cells) = style.comb.filter(|c| *c > 0) {
        let cell = inner_w / cells as f32;
        let baseline = (h - size) / 2.0 + size * 0.22;
        for (index, ch) in text.chars().take(cells as usize).enumerate() {
            let x = PADDING + index as f32 * cell + (cell - font.advance(ch) * size) / 2.0;
            show(&mut body, font, x, baseline, &ch.to_string())?;
        }
    } else if style.multiline {
        for (index, line) in wrap(font, text, size, inner_w).iter().enumerate() {
            if line.is_empty() {
                continue;
            }
            let x = aligned(style.align, width_of(line), w);
            let baseline = h - PADDING - size * 0.95 - index as f32 * size * LINE_HEIGHT;
            show(&mut body, font, x, baseline, line)?;
        }
    } else {
        let line: String = text
            .chars()
            .map(|c| if c == '\n' { ' ' } else { c })
            .collect();
        if !line.is_empty() {
            let baseline = (h - size) / 2.0 + size * 0.22;
            show(
                &mut body,
                font,
                aligned(style.align, width_of(&line), w),
                baseline,
                &line,
            )?;
        }
    }
    body.extend_from_slice(b"ET\n");
    Ok(widget_form(frame, rect, mk, Some(font), "Tx", body))
}

/// Left edge of a line of `text_w` points in a `w`-wide widget for `/Q` 0, 1 or 2.
fn aligned(align: u8, text_w: f32, w: f32) -> f32 {
    match align {
        1 => ((w - text_w) / 2.0).max(PADDING),
        2 => (w - PADDING - text_w).max(PADDING),
        _ => PADDING,
    }
}

/// A circle of radius `r` centred on (`cx`, `cy`) as path operators.
fn circle(cx: f32, cy: f32, r: f32) -> String {
    let k = r * 0.552_284_8;
    format!(
        "{:.3} {:.3} m {:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c {:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c \
         {:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c {:.3} {:.3} {:.3} {:.3} {:.3} {:.3} c h ",
        cx + r, cy, cx + r, cy + k, cx + k, cy + r, cx, cy + r,
        cx - k, cy + r, cx - r, cy + k, cx - r, cy,
        cx - r, cy - k, cx - k, cy - r, cx, cy - r,
        cx + k, cy - r, cx + r, cy - k, cx + r, cy,
    )
}

/// One state of a checkbox (a check mark when `on`) or radio button (a dot when `on`), drawn with
/// paths so no font is needed.
pub(super) fn button_appearance(
    frame: PageFrame,
    rect: RectPt,
    mk: &Mk,
    radio: bool,
    on: bool,
) -> Stream {
    let (w, h) = (rect.w, rect.h);
    let size = w.min(h);
    let mut body = String::new();
    let mut outline = Mk {
        background: mk.background,
        border: mk.border,
        border_width: mk.border_width,
    };
    if radio {
        // A round button: the background and border follow the circle, not the box.
        outline.background = None;
        outline.border = None;
        let r = size / 2.0 - mk.border_width / 2.0;
        if let Some([cr, cg, cb]) = mk.background {
            body.push_str(&format!(
                "q {cr:.4} {cg:.4} {cb:.4} rg {} f Q\n",
                circle(w / 2.0, h / 2.0, r)
            ));
        }
        if let (Some([cr, cg, cb]), bw) = (mk.border, mk.border_width) {
            if bw > 0.0 {
                body.push_str(&format!(
                    "q {cr:.4} {cg:.4} {cb:.4} RG {bw:.3} w {} S Q\n",
                    circle(w / 2.0, h / 2.0, r)
                ));
            }
        }
        if on {
            body.push_str(&format!(
                "q 0 g {} f Q\n",
                circle(w / 2.0, h / 2.0, size * 0.22)
            ));
        }
    } else if on {
        let line = (size * 0.12).max(1.0);
        body.push_str(&format!(
            "q 0 G {line:.3} w 1 J 1 j {:.3} {:.3} m {:.3} {:.3} l {:.3} {:.3} l S Q\n",
            w * 0.22,
            h * 0.5,
            w * 0.42,
            h * 0.28,
            w * 0.78,
            h * 0.74,
        ));
    }
    widget_form(frame, rect, &outline, None, "Btn", body.into_bytes())
}

/// A list box: the options top-down, selected ones on a light blue band, scrolled so the first
/// selected option is visible.
pub(super) fn list_appearance(
    font: &AnnotationFont,
    frame: PageFrame,
    rect: RectPt,
    items: &[(String, bool)],
    size: f32,
    color: [f32; 3],
    mk: &Mk,
) -> CoreResult<Stream> {
    let (w, h) = (rect.w, rect.h);
    let line = size * LINE_HEIGHT;
    let visible = (((h - 2.0 * PADDING) / line).floor() as usize).max(1);
    let first_selected = items.iter().position(|(_, on)| *on);
    let top = first_selected.map_or(0, |i| if i >= visible { i + 1 - visible } else { 0 });
    let mut body = Vec::new();
    for (row, (_, on)) in items.iter().skip(top).take(visible).enumerate() {
        if *on {
            let y = h - PADDING - (row + 1) as f32 * line;
            body.extend_from_slice(
                format!(
                    "q 0.6 0.75 0.86 rg {PADDING:.3} {y:.3} {:.3} {line:.3} re f Q\n",
                    w - 2.0 * PADDING
                )
                .as_bytes(),
            );
        }
    }
    let [r, g, b] = color;
    body.extend_from_slice(format!("BT /F {size:.3} Tf {r:.4} {g:.4} {b:.4} rg\n").as_bytes());
    for (row, (label, _)) in items.iter().skip(top).take(visible).enumerate() {
        let baseline = h - PADDING - (row + 1) as f32 * line + (line - size) / 2.0 + size * 0.22;
        show(&mut body, font, PADDING + 1.0, baseline, label)?;
    }
    body.extend_from_slice(b"ET\n");
    Ok(widget_form(frame, rect, mk, Some(font), "Tx", body))
}
