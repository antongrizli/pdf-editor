//! Point-based layout in displayed page coordinates. Font IDs are supplied by the caller.

use std::ops::Range;

use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

use super::model::{Align, TextBlock};
use crate::RectPt;

pub trait Measure {
    /// Advances are additive across grapheme clusters, in points.
    fn advance(&self, font: usize, text: &str, size: f32) -> f32;
    fn ascent(&self, font: usize, size: f32) -> f32;
    /// Distance below the baseline, as a positive number.
    fn descent(&self, font: usize, size: f32) -> f32;
    /// Underline center below the baseline and thickness, in ems.
    fn underline_em(&self, _font: usize) -> (f32, f32) {
        (0.1, 0.05)
    }
}

pub struct StyledRun {
    pub text: String,
    pub font: usize,
    pub size: f32,
    pub color: [u8; 3],
    pub underline: bool,
}

impl StyledRun {
    fn same_style(&self, other: &Self) -> bool {
        self.font == other.font
            && self.size == other.size
            && self.color == other.color
            && self.underline == other.underline
    }
}

pub struct LayoutParagraph {
    pub align: Align,
    pub left_indent: f32,
    /// How far a nested list level is shifted right; included in `left_indent`.
    pub level_offset: f32,
    pub marker: Option<StyledRun>,
    pub runs: Vec<StyledRun>,
}

#[derive(Clone, Copy)]
pub enum Grow {
    Fixed,
    SingleLine { min_x: f32, max_x: f32 },
}

pub struct LayoutBox {
    pub x: f32,
    pub top: f32,
    pub width: f32,
    pub page_bottom: f32,
    pub page_right: f32,
    pub line_ratio: f32,
    pub grow: Grow,
}

pub struct Placed {
    pub text: String,
    pub font: usize,
    pub size: f32,
    pub color: [u8; 3],
    pub x: f32,
    pub width: f32,
    pub baseline: f32,
    /// Extra points after each inter-word space.
    pub word_spacing: f32,
    /// The underline's left edge, right edge, center y, and thickness.
    pub underline: Option<(f32, f32, f32, f32)>,
}

pub struct LayoutResult {
    pub placed: Vec<Placed>,
    pub rect: RectPt,
    pub exceeds_page: bool,
}

pub(super) const DEFAULT_LINE_RATIO: f32 = 1.2;
const PAGE_MARGIN: f32 = 36.0;

pub fn layout_box_for(
    block: &TextBlock,
    source_line_count: usize,
    page_w: f32,
    page_h: f32,
) -> LayoutBox {
    let first_run = block
        .content
        .paragraphs
        .first()
        .and_then(|para| para.runs.first());
    let line_ratio = first_run
        .map(|run| block.line_height_pt / run.style.size_pt)
        .filter(|ratio| ratio.is_finite() && *ratio > 0.0)
        .unwrap_or(DEFAULT_LINE_RATIO);
    let single_line = source_line_count == 1 && block.content.paragraphs.len() == 1;
    LayoutBox {
        x: block.rect.x,
        top: block.rect.y,
        width: block.rect.w,
        page_bottom: page_h,
        page_right: page_w,
        line_ratio,
        grow: if single_line {
            Grow::SingleLine {
                min_x: PAGE_MARGIN,
                max_x: page_w - PAGE_MARGIN,
            }
        } else {
            Grow::Fixed
        },
    }
}

#[derive(PartialEq, Eq)]
enum Break {
    None,
    Space,
    Hyphen,
    Hard,
}

struct Cluster<'a> {
    bytes: Range<usize>,
    style: &'a StyledRun,
    width: f32,
    break_after: Break,
}

fn clusters<'a>(runs: &'a [StyledRun], m: &dyn Measure) -> (String, Vec<Cluster<'a>>) {
    let mut source = String::new();
    let runs: Vec<_> = runs
        .iter()
        .filter(|run| !run.text.is_empty())
        .map(|run| {
            source.push_str(&run.text);
            (source.len(), run)
        })
        .collect();
    let mut normalized = String::with_capacity(source.len());
    let mut clusters = Vec::new();
    let mut source_run = 0;
    for (offset, grapheme) in source.grapheme_indices(true) {
        while offset >= runs[source_run].0 {
            source_run += 1;
        }
        // Keep a cluster whole even when an inline style boundary falls inside it.
        let (_, style) = runs[source_run];
        let start = normalized.len();
        normalized.extend(grapheme.nfc());
        let bytes = start..normalized.len();
        let break_after = match grapheme {
            "\n" | "\r" | "\r\n" | "\u{2028}" | "\u{2029}" => Break::Hard,
            " " => Break::Space,
            "-" => Break::Hyphen,
            _ => Break::None,
        };
        let width = if break_after == Break::Hard {
            0.0
        } else {
            m.advance(style.font, &normalized[bytes.clone()], style.size)
        };
        clusters.push(Cluster {
            bytes,
            style,
            width,
            break_after,
        });
    }
    (normalized, clusters)
}

fn line_end(clusters: &[Cluster<'_>], width: f32) -> usize {
    let mut advance = 0.0;
    let mut last_break = None;
    for (index, cluster) in clusters.iter().enumerate() {
        advance += cluster.width;
        // Trailing spaces hang. They count again when a subsequent glyph fits on this line.
        if index > 0 && advance > width && cluster.break_after != Break::Space {
            return last_break.unwrap_or(index);
        }
        if matches!(cluster.break_after, Break::Space | Break::Hyphen) {
            last_break = Some(index + 1);
        }
    }
    clusters.len()
}

fn grown_box(b: &LayoutBox, align: Align, desired_width: f32) -> (f32, f32) {
    let Grow::SingleLine { min_x, max_x } = b.grow else {
        return (b.x, b.width);
    };
    let left_room = (b.x - min_x).max(0.0);
    let right_room = (max_x - b.x - b.width).max(0.0);
    let capacity = match align {
        Align::Left | Align::Justify => right_room,
        Align::Center => 2.0 * left_room.min(right_room),
        Align::Right => left_room,
    };
    let growth = (desired_width - b.width).clamp(0.0, capacity);
    let left_growth = match align {
        Align::Left | Align::Justify => 0.0,
        Align::Center => growth / 2.0,
        Align::Right => growth,
    };
    (b.x - left_growth, b.width + growth)
}

fn visible_len(clusters: &[Cluster<'_>]) -> usize {
    clusters
        .iter()
        .rposition(|cluster| cluster.break_after != Break::Space)
        .map_or(0, |last| last + 1)
}

fn placed(
    text: String,
    style: &StyledRun,
    x: f32,
    width: f32,
    baseline: f32,
    word_spacing: f32,
    measure: &dyn Measure,
) -> Placed {
    let underline = (style.underline && width > 0.0 && !text.trim().is_empty()).then(|| {
        let (position, thickness) = measure.underline_em(style.font);
        (
            x,
            x + width,
            baseline + position * style.size,
            (thickness * style.size).max(0.5),
        )
    });
    Placed {
        text,
        font: style.font,
        size: style.size,
        color: style.color,
        x,
        width,
        baseline,
        word_spacing,
        underline,
    }
}

struct Line<'a> {
    text: &'a str,
    clusters: &'a [Cluster<'a>],
    empty_style: Option<&'a StyledRun>,
    marker: Option<&'a StyledRun>,
    marker_inset: f32,
    justify: bool,
}

struct Layout<'a> {
    measure: &'a dyn Measure,
    result: LayoutResult,
    line_top: f32,
    line_ratio: f32,
    horizontal_bounds: Option<(f32, f32)>,
}

impl Layout<'_> {
    fn place(&mut self, item: Placed) {
        let left = item.x;
        let right = left + item.width;
        self.horizontal_bounds = Some(match self.horizontal_bounds {
            Some((min_x, max_x)) => (min_x.min(left), max_x.max(right)),
            None => (left, right),
        });
        if let Some((_, _, center, thickness)) = item.underline {
            let rect = &mut self.result.rect;
            let bottom = (rect.y + rect.h).max(center + thickness / 2.0);
            rect.y = rect.y.min(center - thickness / 2.0);
            rect.h = bottom - rect.y;
        }
        self.result.placed.push(item);
    }

    fn line(&mut self, line: Line<'_>, align: Align, x: f32, width: f32, indent: f32) {
        let mut size: f32 = 0.0;
        let mut ascent: f32 = 0.0;
        let mut descent: f32 = 0.0;
        for style in line
            .clusters
            .iter()
            .map(|cluster| cluster.style)
            .chain(line.empty_style.filter(|_| line.clusters.is_empty()))
            .chain(line.marker)
        {
            size = size.max(style.size);
            ascent = ascent.max(self.measure.ascent(style.font, style.size));
            descent = descent.max(self.measure.descent(style.font, style.size));
        }
        let baseline = self.line_top + ascent;
        self.result.rect.h = self
            .result
            .rect
            .h
            .max(baseline + descent - self.result.rect.y);
        self.line_top += size * self.line_ratio;

        if let Some(marker) = line.marker {
            let text: String = marker.text.nfc().collect();
            if !text.is_empty() {
                let marker_width = self.measure.advance(marker.font, &text, marker.size);
                self.place(placed(
                    text,
                    marker,
                    x + line.marker_inset,
                    marker_width,
                    baseline,
                    0.0,
                    self.measure,
                ));
            }
        }

        let visible_len = visible_len(line.clusters);
        let used: f32 = line.clusters[..visible_len]
            .iter()
            .map(|cluster| cluster.width)
            .sum();
        let slack = (width - indent - used).max(0.0);
        let spaces = |clusters: &[Cluster<'_>]| {
            clusters
                .iter()
                .filter(|cluster| cluster.break_after == Break::Space)
                .count()
        };
        let word_spacing = if line.justify {
            let count = spaces(&line.clusters[..visible_len]);
            if count > 0 {
                slack / count as f32
            } else {
                0.0
            }
        } else {
            0.0
        };
        let offset = match align {
            Align::Left | Align::Justify => 0.0,
            Align::Center => slack / 2.0,
            Align::Right => slack,
        };
        let mut run_x = x + indent + offset;
        let mut start = 0;
        while start < line.clusters.len() {
            let first = &line.clusters[start];
            let mut end = start + 1;
            while end < line.clusters.len() && first.style.same_style(line.clusters[end].style) {
                end += 1;
            }
            let visible =
                &line.clusters[start..end][..(end - start).min(visible_len.saturating_sub(start))];
            let run_width = visible.iter().map(|cluster| cluster.width).sum::<f32>()
                + word_spacing * spaces(visible) as f32;
            let text = line.text[first.bytes.start..line.clusters[end - 1].bytes.end].to_owned();
            self.place(placed(
                text,
                first.style,
                run_x,
                run_width,
                baseline,
                word_spacing,
                self.measure,
            ));
            run_x += run_width;
            start = end;
        }
    }
}

pub fn layout(paras: &[LayoutParagraph], b: &LayoutBox, m: &dyn Measure) -> LayoutResult {
    let mut layout = Layout {
        measure: m,
        result: LayoutResult {
            placed: Vec::new(),
            rect: RectPt {
                x: b.x,
                y: b.top,
                w: 0.0,
                h: 0.0,
            },
            exceeds_page: false,
        },
        line_top: b.top,
        line_ratio: b.line_ratio,
        horizontal_bounds: None,
    };
    let default_style = paras.iter().find_map(|para| para.runs.first());
    for para in paras {
        let (text, clusters) = clusters(&para.runs, m);
        let is_hard_break = |cluster: &Cluster<'_>| cluster.break_after == Break::Hard;
        let mut breaks = clusters.iter().filter(|cluster| is_hard_break(cluster));
        let mut marker = para.marker.as_ref();
        // The caller reserves 1.5 em of the block's base size for list indentation.
        let marker_inset = (para.left_indent - para.level_offset) / 6.0;
        let indent = marker.map_or(para.left_indent, |marker| {
            let text: String = marker.text.nfc().collect();
            let width = m.advance(marker.font, &text, marker.size);
            para.left_indent
                .max(para.level_offset + width + 2.0 * marker_inset)
        });
        let mut previous_break = None;
        for mut clusters in clusters.split(is_hard_break) {
            let next_break = breaks.next();
            let break_cluster = next_break.or(previous_break);
            previous_break = next_break;
            let desired_width = indent
                + clusters[..visible_len(clusters)]
                    .iter()
                    .map(|cluster| cluster.width)
                    .sum::<f32>();
            let (x, width) = if paras.len() == 1 {
                grown_box(b, para.align, desired_width)
            } else {
                (b.x, b.width)
            };
            let empty_style = break_cluster
                .map(|cluster| cluster.style)
                .or(para.runs.first())
                .or(default_style);
            loop {
                let end = line_end(clusters, (width - indent).max(0.0));
                let (line, rest) = clusters.split_at(end);
                layout.line(
                    Line {
                        text: &text,
                        clusters: line,
                        empty_style,
                        marker: marker.take(),
                        marker_inset: para.level_offset + marker_inset,
                        justify: para.align == Align::Justify && !rest.is_empty(),
                    },
                    para.align,
                    x,
                    width,
                    indent,
                );
                if rest.is_empty() {
                    break;
                }
                clusters = rest;
            }
        }
    }
    let mut horizontal_overflow = false;
    if let Some((left, right)) = layout.horizontal_bounds {
        horizontal_overflow = left < -0.01 || right > b.page_right + 0.01;
        layout.result.rect.x = left;
        layout.result.rect.w = right - left;
    }
    let rect = layout.result.rect;
    layout.result.exceeds_page = horizontal_overflow
        || (rect.h > 0.0 && (rect.y < -0.01 || rect.y + rect.h > b.page_bottom + 0.01));
    layout.result
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FixedMeasure;

    impl Measure for FixedMeasure {
        fn advance(&self, _font: usize, text: &str, size: f32) -> f32 {
            text.graphemes(true).count() as f32 * size * 0.5
        }

        fn ascent(&self, _font: usize, size: f32) -> f32 {
            size * 0.8
        }

        fn descent(&self, _font: usize, size: f32) -> f32 {
            size * 0.2
        }
    }

    fn run(text: &str, size: f32) -> StyledRun {
        StyledRun {
            text: text.into(),
            font: 0,
            size,
            color: [0, 0, 0],
            underline: false,
        }
    }

    fn paragraph(text: &str, size: f32) -> LayoutParagraph {
        LayoutParagraph {
            align: Align::Left,
            left_indent: 0.0,
            level_offset: 0.0,
            marker: None,
            runs: vec![run(text, size)],
        }
    }

    fn bounds(width: f32) -> LayoutBox {
        LayoutBox {
            x: 0.0,
            top: 0.0,
            width,
            page_bottom: 792.0,
            page_right: 612.0,
            line_ratio: 1.4,
            grow: Grow::Fixed,
        }
    }

    fn lines(result: &LayoutResult) -> Vec<&str> {
        result
            .placed
            .iter()
            .map(|item| item.text.as_str())
            .collect()
    }

    #[test]
    fn wraps_at_spaces_and_hyphens() {
        let result = layout(
            &[paragraph("aaaa bbbb cccc dddd", 10.0)],
            &bounds(45.0),
            &FixedMeasure,
        );
        assert_eq!(lines(&result), ["aaaa bbbb ", "cccc dddd"]);
        assert_eq!(result.placed[0].width, 45.0);
        assert_eq!(result.rect.w, 45.0);
        let result = layout(
            &[paragraph("blue-green", 10.0)],
            &bounds(30.0),
            &FixedMeasure,
        );
        assert_eq!(lines(&result), ["blue-", "green"]);
    }

    #[test]
    fn wraps_between_graphemes_across_style_boundaries() {
        let mut para = paragraph("и\u{306}и", 10.0);
        para.runs.push(run("\u{306}", 20.0));
        para.runs.push(run("👩‍💻ﬁ", 10.0));
        let result = layout(&[para], &bounds(10.0), &FixedMeasure);
        assert_eq!(lines(&result), ["йй", "👩‍💻ﬁ"]);
        assert_eq!(result.placed[0].size, 10.0);
    }

    #[test]
    fn hard_breaks_keep_empty_lines_and_use_line_size() {
        let mut para = paragraph("abc\r", 10.0);
        para.runs.push(run("\n\n", 10.0));
        para.runs.push(run("def", 20.0));
        let b = LayoutBox {
            top: 20.0,
            ..bounds(100.0)
        };
        let result = layout(&[para, paragraph("ghi", 10.0)], &b, &FixedMeasure);
        assert_eq!(lines(&result), ["abc", "def", "ghi"]);
        assert_eq!(result.placed[0].baseline, 28.0);
        assert_eq!(result.placed[1].baseline, 64.0);
        assert_eq!(result.placed[2].baseline, 84.0);
        assert_eq!(result.rect.h, 66.0);
    }

    #[test]
    fn aligns_lines_using_visible_advance() {
        for (align, x) in [
            (Align::Left, 0.0),
            (Align::Center, 45.0),
            (Align::Right, 90.0),
            (Align::Justify, 0.0),
        ] {
            let mut para = paragraph("ab ", 10.0);
            para.align = align;
            let result = layout(&[para], &bounds(100.0), &FixedMeasure);
            assert_eq!(result.placed[0].x, x);
            assert_eq!(result.rect.x, x);
            assert_eq!(result.rect.w, 10.0);
        }
    }

    #[test]
    fn justify_spreads_all_but_last_line() {
        let mut para = paragraph("aa bb ccc d ee ff g", 10.0);
        para.align = Align::Justify;
        let result = layout(&[para], &bounds(39.0), &FixedMeasure);
        assert_eq!(lines(&result), ["aa bb ", "ccc d ", "ee ff g"]);
        assert_eq!(result.placed[0].x + result.placed[0].width, 39.0);
        assert_eq!(result.placed[1].x + result.placed[1].width, 39.0);
        assert_eq!(result.placed[2].width, 35.0);
        assert_eq!(result.placed[0].word_spacing, 14.0);
        assert_eq!(result.placed[1].word_spacing, 14.0);
        assert_eq!(result.placed[2].word_spacing, 0.0);
    }

    #[test]
    fn hard_break_line_is_not_justified() {
        let mut para = paragraph("aa bb\ncc dd ee ff", 10.0);
        para.align = Align::Justify;
        let result = layout(&[para], &bounds(39.0), &FixedMeasure);
        assert_eq!(lines(&result), ["aa bb", "cc dd ", "ee ff"]);
        assert_eq!(result.placed[0].width, 25.0);
        assert_eq!(result.placed[1].width, 39.0);
        assert_eq!(result.placed[2].width, 25.0);
    }

    #[test]
    fn heading_line_uses_its_own_size() {
        let result = layout(
            &[paragraph("Title", 20.0), paragraph("Body", 10.0)],
            &bounds(100.0),
            &FixedMeasure,
        );
        assert_eq!(result.placed[0].baseline, 16.0);
        assert_eq!(result.placed[1].baseline, 36.0);
    }

    #[test]
    fn marker_offset_uses_the_base_size_with_a_larger_first_run() {
        let mut para = paragraph("Item", 20.0);
        para.left_indent = 15.0;
        para.marker = Some(run("•", 20.0));
        let result = layout(&[para], &bounds(100.0), &FixedMeasure);
        assert_eq!(result.placed[0].x, 2.5);
        assert_eq!(result.placed[1].x, 15.0);
    }

    #[test]
    fn single_line_grows_from_the_correct_anchor_up_to_the_margin() {
        let b = LayoutBox {
            x: 72.0,
            grow: Grow::SingleLine {
                min_x: 36.0,
                max_x: 150.0,
            },
            ..bounds(10.0)
        };
        for (align, x) in [
            (Align::Left, 72.0),
            (Align::Right, 52.0),
            (Align::Center, 62.0),
        ] {
            let mut para = paragraph("abcdef", 10.0);
            para.align = align;
            let result = layout(&[para], &b, &FixedMeasure);
            assert_eq!(lines(&result), ["abcdef"]);
            assert_eq!(result.rect.x, x);
            assert_eq!(result.rect.w, 30.0);

            let mut para = paragraph(&"a".repeat(40), 10.0);
            para.align = align;
            let result = layout(&[para], &b, &FixedMeasure);
            assert!(result.placed.len() > 1);
            assert!(result
                .placed
                .iter()
                .all(|item| item.x >= 36.0 && item.x + item.width <= 150.0));
        }
    }

    #[test]
    fn preserves_style_pieces_and_sets_underline_and_marker_geometry() {
        let mut para = paragraph("ab", 10.0);
        para.left_indent = 15.0;
        para.marker = Some(run("•", 10.0));
        para.runs.push(run("c", 10.0));
        para.runs.push(StyledRun {
            font: 1,
            color: [12, 34, 56],
            underline: true,
            ..run("de", 10.0)
        });
        let result = layout(&[para], &bounds(100.0), &FixedMeasure);
        assert_eq!(lines(&result), ["•", "abc", "de"]);
        assert_eq!(result.placed[0].x, 2.5);
        assert_eq!(result.placed[1].x, 15.0);
        let last = &result.placed[2];
        assert_eq!(last.font, 1);
        assert_eq!(last.color, [12, 34, 56]);
        assert_eq!(last.underline, Some((30.0, 40.0, 9.0, 0.5)));
    }

    #[test]
    fn reports_page_overflow_but_empty_content_has_no_height() {
        let b = LayoutBox {
            top: 780.0,
            ..bounds(20.0)
        };
        let result = layout(&[paragraph("one\ntwo", 10.0)], &b, &FixedMeasure);
        assert!(result.exceeds_page);
        let result = layout(&[], &b, &FixedMeasure);
        assert!(result.placed.is_empty());
        assert_eq!(result.rect.h, 0.0);
        assert!(!result.exceeds_page);
    }

    #[test]
    fn extreme_sizes_always_make_progress() {
        let text = "a".repeat(200);
        for (size, line_count) in [(1.0, 2), (500.0, 200)] {
            let result = layout(&[paragraph(&text, size)], &bounds(50.0), &FixedMeasure);
            let lines = lines(&result);
            assert_eq!(lines.len(), line_count);
            assert!(lines.iter().all(|line| !line.is_empty()));
            assert_eq!(lines.concat(), text);
        }
    }

    #[test]
    fn derives_line_ratio_and_growth_from_source_geometry() {
        use crate::{BlockContent, ParaKind, Paragraph, Run, RunStyle};

        let block = TextBlock {
            id: 0,
            page: 0,
            revision: 0,
            rect: RectPt {
                x: 72.0,
                y: 24.0,
                w: 30.0,
                h: 10.0,
            },
            confidence: 1.0,
            editable: true,
            reasons: vec![],
            replace_rect: None,
            scan_patch: None,
            content: BlockContent {
                paragraphs: vec![Paragraph {
                    align: Align::Left,
                    kind: ParaKind::Plain,
                    indent: 0,
                    runs: vec![Run {
                        text: "text".into(),
                        style: RunStyle {
                            family: "font".into(),
                            css_family: "font".into(),
                            size_pt: 10.0,
                            bold: false,
                            italic: false,
                            underline: false,
                            color: "#000000".into(),
                        },
                    }],
                }],
            },
            line_height_pt: 14.0,
        };
        let b = layout_box_for(&block, 1, 612.0, 792.0);
        assert_eq!(
            (b.x, b.top, b.width, b.page_bottom),
            (72.0, 24.0, 30.0, 792.0)
        );
        assert_eq!(b.line_ratio, 1.4);
        assert!(matches!(
            b.grow,
            Grow::SingleLine {
                min_x: 36.0,
                max_x: 576.0
            }
        ));
        assert!(matches!(
            layout_box_for(&block, 2, 612.0, 792.0).grow,
            Grow::Fixed
        ));
    }

    #[test]
    fn reports_horizontal_overflow_even_when_a_single_wide_glyph_must_be_placed() {
        let b = LayoutBox {
            page_right: 120.0,
            ..bounds(120.0)
        };
        let result = layout(&[paragraph("X", 500.0)], &b, &FixedMeasure);
        assert_eq!(lines(&result), ["X"]);
        assert!(result.exceeds_page);
    }

    #[test]
    fn wide_ordered_marker_reserves_space_for_the_body_on_every_line() {
        let mut p = paragraph("alpha beta gamma", 12.0);
        p.left_indent = 18.0;
        p.marker = Some(run("123.", 12.0));
        let result = layout(&[p], &bounds(68.0), &FixedMeasure);
        let marker = &result.placed[0];
        let first = &result.placed[1];
        assert!(first.x > marker.x + marker.width);
        assert!(result.placed[2..].iter().all(|line| line.x == first.x));
    }
}
