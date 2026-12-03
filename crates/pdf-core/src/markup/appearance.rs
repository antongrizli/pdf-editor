//! Appearance streams for text-markup annotations. Every reader draws these instead of guessing
//! from `/QuadPoints` and `/C`.

use lopdf::{dictionary, Object, Stream};

use super::MarkupKind;

/// One marked line in PDF user space.
pub(crate) struct Mapped {
    /// Top-left, top-right, bottom-left and bottom-right corners as the reader sees the line.
    pub quad: [(f32, f32); 4],
    /// The underline or strikethrough segment, left to right.
    pub line: ((f32, f32), (f32, f32)),
    /// Stroke width for [`Self::line`].
    pub stroke: f32,
}

/// A form XObject covering `bbox` (`[left, bottom, right, top]`, user space) that draws `items`.
pub(crate) fn markup_appearance(
    kind: MarkupKind,
    color: [u8; 3],
    items: &[Mapped],
    bbox: [f32; 4],
) -> Stream {
    let [r, g, b] = color.map(|c| f32::from(c) / 255.0);
    let mut content = String::new();
    let mut dict = dictionary! {
        "Type" => "XObject", "Subtype" => "Form",
        "BBox" => bbox.iter().map(|v| Object::Real(*v)).collect::<Vec<_>>(),
    };
    match kind {
        MarkupKind::Highlight => {
            // Multiply keeps the text under the highlight readable, as in every other reader.
            dict.set(
                "Resources",
                dictionary! { "ExtGState" => dictionary! {
                    "GS" => dictionary! { "Type" => "ExtGState", "BM" => "Multiply", "ca" => 1, "CA" => 1 },
                } },
            );
            content.push_str(&format!("/GS gs {r:.4} {g:.4} {b:.4} rg\n"));
            for item in items {
                let [(x1, y1), (x2, y2), (x3, y3), (x4, y4)] = item.quad;
                content.push_str(&format!(
                    "{x1:.3} {y1:.3} m {x2:.3} {y2:.3} l {x4:.3} {y4:.3} l {x3:.3} {y3:.3} l h f\n"
                ));
            }
        }
        MarkupKind::Underline | MarkupKind::Strikeout => {
            dict.set("Resources", dictionary! {});
            content.push_str(&format!("{r:.4} {g:.4} {b:.4} RG 1 J\n"));
            for item in items {
                let ((x1, y1), (x2, y2)) = item.line;
                content.push_str(&format!(
                    "{:.3} w {x1:.3} {y1:.3} m {x2:.3} {y2:.3} l S\n",
                    item.stroke
                ));
            }
        }
    }
    Stream::new(dict, content.into_bytes())
}

/// The sticky-note icon in a `size` x `size` box (y up, origin bottom-left), upright once the form's
/// `matrix` is applied: a page in `color` with a border and three text lines.
pub(crate) fn note_appearance(color: [u8; 3], size: f32, matrix: [f32; 6]) -> Stream {
    let [r, g, b] = color.map(|c| f32::from(c) / 255.0);
    let u = size / 20.0;
    let content = format!(
        "q {u:.4} 0 0 {u:.4} 0 0 cm 0.2 G 0.8 w {r:.4} {g:.4} {b:.4} rg 1.5 1.5 17 17 re B \
         0.7 w 4 13 m 16 13 l S 4 9.5 m 16 9.5 l S 4 6 m 11 6 l S Q\n"
    );
    Stream::new(
        dictionary! {
            "Type" => "XObject", "Subtype" => "Form", "Resources" => dictionary! {},
            "BBox" => vec![0.into(), 0.into(), Object::Real(size), Object::Real(size)],
            "Matrix" => matrix.iter().map(|v| Object::Real(*v)).collect::<Vec<_>>(),
        },
        content.into_bytes(),
    )
}
