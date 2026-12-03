use unicode_normalization::UnicodeNormalization;

use super::source_position::TextPosition;
use crate::RectPt;

use super::model::{Align, BlockContent, ComplexReason, ParaKind, Paragraph, Run};

const BASELINE_TOLERANCE_EM: f32 = 0.3;
/// A horizontal gap wider than this many ems separates columns, within a line or a text object.
pub(super) const COLUMN_GAP_EM: f32 = 2.5;
const MAX_LEADING_EM: f32 = 1.8;
const SIZE_TOLERANCE: f32 = 0.2;
const LEADING_TOLERANCE: f32 = 0.25;
const ALIGN_TOLERANCE_PT: f32 = 1.5;
const SHORT_LINE_FRACTION: f32 = 0.85;
/// The longest a table cell's line may be, in words and characters.
const MAX_CELL_WORDS: usize = 4;
const MAX_CELL_CHARS: usize = 30;
/// The width of the space a wrapped word needs before it, in ems of the next line's size.
const PARAGRAPH_SPACE_EM: f32 = 0.25;

#[derive(Clone)]
pub(super) struct RunIn {
    pub object_index: usize,
    pub position: TextPosition,
    pub run: Run,
    pub rect: RectPt,
    pub baseline: f32,
    pub reasons: Vec<ComplexReason>,
}

/// An axis-aligned grid line in displayed points. A horizontal rule is at `y = at` and spans
/// `from..to` in x; a vertical rule is at `x = at` and spans `from..to` in y.
#[derive(Clone, Copy, Debug)]
pub(super) struct Rule {
    pub horizontal: bool,
    pub at: f32,
    pub from: f32,
    pub to: f32,
}

/// The grid lines of a page, for keeping the text of different table cells apart.
#[derive(Default)]
pub(super) struct Rules {
    vertical: Vec<Rule>,
    horizontal: Vec<Rule>,
}

/// How far past a line's end a position still counts as on the line.
const RULE_SLACK_PT: f32 = 0.5;
/// How many rules `enclosing_cell` looks through on each side before giving up.
const RULE_SEARCH: usize = 256;

impl Rules {
    pub fn new(rules: Vec<Rule>) -> Self {
        let (mut horizontal, mut vertical): (Vec<_>, Vec<_>) =
            rules.into_iter().partition(|rule| rule.horizontal);
        horizontal.sort_by(|a, b| a.at.total_cmp(&b.at));
        vertical.sort_by(|a, b| a.at.total_cmp(&b.at));
        Self {
            vertical,
            horizontal,
        }
    }

    fn spans(rule: &Rule, along: f32) -> bool {
        rule.from - RULE_SLACK_PT <= along && along <= rule.to + RULE_SLACK_PT
    }

    /// A vertical rule strictly between `lo` and `hi` in x that reaches height `y`.
    fn vertical_between(&self, lo: f32, hi: f32, y: f32) -> bool {
        let start = self
            .vertical
            .partition_point(|rule| rule.at < lo - RULE_SLACK_PT);
        self.vertical[start..]
            .iter()
            .take_while(|rule| rule.at <= hi + RULE_SLACK_PT)
            .any(|rule| Self::spans(rule, y))
    }

    /// A horizontal rule strictly between `lo` and `hi` in y that reaches position `x`.
    fn horizontal_between(&self, lo: f32, hi: f32, x: f32) -> bool {
        let start = self
            .horizontal
            .partition_point(|rule| rule.at < lo - RULE_SLACK_PT);
        self.horizontal[start..]
            .iter()
            .take_while(|rule| rule.at <= hi + RULE_SLACK_PT)
            .any(|rule| Self::spans(rule, x))
    }

    /// The cell the grid lines draw around `rect`: the nearest line on each side that reaches the
    /// rect's middle. `None` when any side has no line, or the cell is as wide as the page.
    pub fn enclosing_cell(&self, rect: RectPt, page_width: f32) -> Option<RectPt> {
        let (cx, cy) = (rect.x + rect.w / 2.0, rect.y + rect.h / 2.0);
        let (right_edge, bottom_edge) = (rect.x + rect.w, rect.y + rect.h);
        let before = |rules: &[Rule], limit: f32, along: f32| {
            let end = rules.partition_point(|rule| rule.at <= limit);
            rules[..end]
                .iter()
                .rev()
                .take(RULE_SEARCH)
                .find(|rule| Self::spans(rule, along))
                .map(|rule| rule.at)
        };
        let after = |rules: &[Rule], limit: f32, along: f32| {
            let start = rules.partition_point(|rule| rule.at < limit);
            rules[start..]
                .iter()
                .take(RULE_SEARCH)
                .find(|rule| Self::spans(rule, along))
                .map(|rule| rule.at)
        };
        let left = before(&self.vertical, rect.x + 1.0, cy)?;
        let right = after(&self.vertical, right_edge - 1.0, cy)?;
        let top = before(&self.horizontal, rect.y + 1.0, cx)?;
        let bottom = after(&self.horizontal, bottom_edge - 1.0, cx)?;
        let cell = RectPt {
            x: left,
            y: top,
            w: right - left,
            h: bottom - top,
        };
        (cell.w > 0.0 && cell.h > 0.0 && cell.w < 0.9 * page_width).then_some(cell)
    }
}

struct Line {
    runs: Vec<usize>,
    rect: RectPt,
    baseline: f32,
    size: f32,
}

pub(super) struct Block {
    lines: Vec<Line>,
    align: Align,
    pub rect: RectPt,
    /// Set on a table cell: every cell of one table shares the value.
    pub table: Option<usize>,
    /// The cell the grid lines draw around this block, when they draw one.
    pub cell: Option<RectPt>,
}

fn union(a: RectPt, b: RectPt) -> RectPt {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    RectPt {
        x,
        y,
        w: (a.x + a.w).max(b.x + b.w) - x,
        h: (a.y + a.h).max(b.y + b.h) - y,
    }
}

fn horizontal_gap(a: RectPt, b: RectPt) -> f32 {
    (b.x - a.x - a.w).max(a.x - b.x - b.w)
}

fn group_lines(runs: &[RunIn], rules: &Rules) -> Vec<Line> {
    let mut order: Vec<_> = (0..runs.len()).collect();
    order.sort_by(|&a, &b| {
        runs[a]
            .baseline
            .total_cmp(&runs[b].baseline)
            .then_with(|| runs[a].rect.x.total_cmp(&runs[b].rect.x))
    });

    let mut lines: Vec<Line> = Vec::new();
    for index in order {
        let run = &runs[index];
        let size = run.run.style.size_pt;
        let line = lines
            .iter_mut()
            .rev()
            .take_while(|line| run.baseline - line.baseline <= BASELINE_TOLERANCE_EM * size)
            .filter(|line| {
                runs[line.runs[0]].reasons == run.reasons
                    && horizontal_gap(line.rect, run.rect) < COLUMN_GAP_EM * line.size.min(size)
                    && !separated_by_vertical_rule(rules, line.rect, run.rect)
            })
            .min_by(|a, b| {
                horizontal_gap(a.rect, run.rect).total_cmp(&horizontal_gap(b.rect, run.rect))
            });
        if let Some(line) = line {
            line.rect = union(line.rect, run.rect);
            line.size = line.size.max(size);
            line.runs.push(index);
        } else {
            lines.push(Line {
                runs: vec![index],
                rect: run.rect,
                baseline: run.baseline,
                size,
            });
        }
    }
    for line in &mut lines {
        line.runs
            .sort_by(|&a, &b| runs[a].rect.x.total_cmp(&runs[b].rect.x));
    }
    lines
}

/// True when a vertical grid line runs between two rects that sit side by side.
fn separated_by_vertical_rule(rules: &Rules, a: RectPt, b: RectPt) -> bool {
    let (left, right) = if a.x <= b.x { (a, b) } else { (b, a) };
    let (lo, hi) = (left.x + left.w, right.x);
    if hi <= lo {
        return false; // they overlap in x
    }
    let y = b.y + b.h / 2.0;
    rules.vertical_between(lo, hi, y)
}

/// True when a horizontal grid line runs between a line above and one below it.
fn separated_by_horizontal_rule(rules: &Rules, above: RectPt, below: RectPt) -> bool {
    let (lo, hi) = (above.y + above.h, below.y);
    if hi <= lo {
        return false;
    }
    rules.horizontal_between(lo, hi, below.x + below.w / 2.0)
}

/// Groups runs into blocks without grid lines. `page_width` is the displayed page width in points.
#[cfg(test)]
pub(super) fn group_blocks(runs: &[RunIn], page_width: f32) -> Vec<Block> {
    group_blocks_ruled(runs, &Rules::default(), page_width)
}

/// Groups runs into blocks. A grid line separates cells: text never joins across one. `page_width`
/// is the displayed page width in points.
pub(super) fn group_blocks_ruled(runs: &[RunIn], rules: &Rules, page_width: f32) -> Vec<Block> {
    let mut blocks: Vec<Block> = Vec::new();
    for line in group_lines(runs, rules) {
        let block = blocks
            .iter_mut()
            .filter(|block| {
                let last = block.lines.last().expect("a block contains a line");
                let step = line.baseline - last.baseline;
                let first_step = block
                    .lines
                    .get(1)
                    .map(|second| second.baseline - block.lines[0].baseline);
                runs[last.runs[0]].reasons == runs[line.runs[0]].reasons
                    && step > BASELINE_TOLERANCE_EM * line.size
                    && step <= MAX_LEADING_EM * line.size
                    && (line.size - last.size).abs() <= SIZE_TOLERANCE * last.size
                    && horizontal_gap(last.rect, line.rect) <= 0.0
                    && !separated_by_horizontal_rule(rules, last.rect, line.rect)
                    && first_step
                        .is_none_or(|leading| (step - leading).abs() <= LEADING_TOLERANCE * leading)
            })
            .min_by(|a, b| {
                horizontal_gap(a.rect, line.rect).total_cmp(&horizontal_gap(b.rect, line.rect))
            });
        if let Some(block) = block {
            block.rect = union(block.rect, line.rect);
            block.lines.push(line);
        } else {
            blocks.push(Block {
                rect: line.rect,
                lines: vec![line],
                align: Align::Left,
                table: None,
                cell: None,
            });
        }
    }
    for block in &mut blocks {
        block.align = alignment(&block.lines, page_width);
    }
    for block in &mut blocks {
        block.cell = rules.enclosing_cell(block.rect, page_width);
    }
    tag_ruled_tables(&mut blocks);
    let mut blocks = split_table_cells(blocks, runs, page_width);
    blocks.sort_by(|a, b| {
        a.rect
            .y
            .total_cmp(&b.rect.y)
            .then_with(|| a.rect.x.total_cmp(&b.rect.x))
    });
    blocks
}

/// Blocks whose grid-line cells touch belong to one table; a lone boxed block is not a table. Ruled
/// tables are numbered above the ids used for tables found from text positions alone.
fn tag_ruled_tables(blocks: &mut [Block]) {
    const RULED_TABLE_BASE: usize = 1 << 20;
    let ruled: Vec<(usize, RectPt)> = blocks
        .iter()
        .enumerate()
        .filter_map(|(index, block)| block.cell.map(|cell| (index, cell)))
        .collect();
    let mut parent: Vec<usize> = (0..blocks.len()).collect();
    fn root(parent: &mut [usize], mut index: usize) -> usize {
        while parent[index] != index {
            parent[index] = parent[parent[index]];
            index = parent[index];
        }
        index
    }
    let touches = |a: RectPt, b: RectPt| {
        a.x <= b.x + b.w + 1.5
            && b.x <= a.x + a.w + 1.5
            && a.y <= b.y + b.h + 1.5
            && b.y <= a.y + a.h + 1.5
    };
    for (i, &(a, cell_a)) in ruled.iter().enumerate() {
        for &(b, cell_b) in &ruled[i + 1..] {
            if touches(cell_a, cell_b) {
                let (ra, rb) = (root(&mut parent, a), root(&mut parent, b));
                parent[ra] = rb;
            }
        }
    }
    let mut sizes = std::collections::HashMap::new();
    for &(index, _) in &ruled {
        *sizes.entry(root(&mut parent, index)).or_insert(0usize) += 1;
    }
    for &(index, _) in &ruled {
        let top = root(&mut parent, index);
        if sizes[&top] >= 2 {
            blocks[index].table = Some(RULED_TABLE_BASE + top);
        }
    }
}

/// A column of a table is one tall block; each of its lines is a cell. Splits every table-like
/// block into one block per line and tags the cells with a table number, so a cell is edited
/// like any one-line block and `text_tables` can regroup them. Blocks that share a baseline
/// (their columns) belong to the same table.
fn split_table_cells(blocks: Vec<Block>, runs: &[RunIn], page_width: f32) -> Vec<Block> {
    // Only columns of short entries are cells. Columns of long lines are prose set on a grid
    // (newsletters, papers), whose lines continue one another: they stay whole, and complex.
    let table_like: Vec<bool> = blocks
        .iter()
        .map(|block| {
            block.cell.is_none() && block.is_table_like(&blocks) && block.lines_are_cells(runs)
        })
        .collect();
    if !table_like.contains(&true) {
        return blocks;
    }
    let mut parent: Vec<usize> = (0..blocks.len()).collect();
    fn root(parent: &mut [usize], mut index: usize) -> usize {
        while parent[index] != index {
            parent[index] = parent[parent[index]];
            index = parent[index];
        }
        index
    }
    for a in 0..blocks.len() {
        for b in a + 1..blocks.len() {
            let shares_row = table_like[a]
                && table_like[b]
                && blocks[a].lines.iter().any(|x| {
                    blocks[b]
                        .lines
                        .iter()
                        .any(|y| (x.baseline - y.baseline).abs() <= 1.0)
                });
            if shares_row {
                let (ra, rb) = (root(&mut parent, a), root(&mut parent, b));
                parent[ra] = rb;
            }
        }
    }
    let tables: Vec<Option<usize>> = (0..blocks.len())
        .map(|index| table_like[index].then(|| root(&mut parent, index)))
        .collect();
    let mut split = Vec::new();
    for (block, table) in blocks.into_iter().zip(tables) {
        let Some(table) = table else {
            split.push(block);
            continue;
        };
        for line in block.lines {
            let lines = vec![line];
            split.push(Block {
                rect: lines[0].rect,
                align: alignment(&lines, page_width),
                lines,
                table: Some(table),
                cell: None,
            });
        }
    }
    split
}

fn alignment(lines: &[Line], page_width: f32) -> Align {
    if let [line] = lines {
        // A lone line is trivially left-aligned; it reads as centred only on the page centre.
        let centre = line.rect.x + line.rect.w / 2.0;
        return if (centre - page_width / 2.0).abs() <= ALIGN_TOLERANCE_PT {
            Align::Center
        } else {
            Align::Left
        };
    }
    let consistent = |lines: &[Line], edge: fn(RectPt) -> f32| {
        let first = edge(lines[0].rect);
        lines
            .iter()
            .all(|line| (edge(line.rect) - first).abs() <= ALIGN_TOLERANCE_PT)
    };
    let left = |rect: RectPt| rect.x;
    let right = |rect: RectPt| rect.x + rect.w;
    if consistent(lines, left) {
        if lines.len() >= 3
            && consistent(&lines[..lines.len() - 1], right)
            && lines
                .last()
                .is_some_and(|last| right(last.rect) < right(lines[0].rect) - ALIGN_TOLERANCE_PT)
        {
            Align::Justify
        } else {
            Align::Left
        }
    } else if consistent(lines, |rect| rect.x + rect.w / 2.0) {
        Align::Center
    } else if consistent(lines, right) {
        Align::Right
    } else {
        Align::Left
    }
}

impl Block {
    pub(super) fn run_indices(&self) -> impl Iterator<Item = usize> + '_ {
        self.lines.iter().flat_map(|line| line.runs.iter().copied())
    }

    pub(super) fn text_slots(&self, runs: &[RunIn]) -> Option<Vec<(usize, &'static str)>> {
        let mut slots = Vec::new();
        for (line_index, line) in self.lines.iter().enumerate() {
            for (position, &index) in line.runs.iter().enumerate() {
                let separator = match line.runs.get(position + 1) {
                    Some(&next) => run_separator(&runs[index], &runs[next]),
                    None if line_index + 1 == self.lines.len() => "",
                    None if self.ends_paragraph(line_index, runs) => "\n",
                    None => wrapped_line_separator(&runs[index].run.text)?,
                };
                slots.push((index, separator));
            }
        }
        Some(slots)
    }

    /// A short line ends its paragraph unless the next line's first word would not have fit
    /// at its end, as with ragged-right text that wrapped normally.
    fn ends_paragraph(&self, line_index: usize, runs: &[RunIn]) -> bool {
        let line = &self.lines[line_index];
        let Some(next) = self.lines.get(line_index + 1) else {
            return true;
        };
        let first = &runs[next.runs[0]];
        let text = first.run.text.trim_start();
        let chars = first.run.text.chars().count().max(1) as f32;
        let word = text
            .split_whitespace()
            .next()
            .map_or(0, |word| word.chars().count()) as f32;
        let word_width = first.rect.w * word / chars;
        let space = self.rect.x + self.rect.w - (line.rect.x + line.rect.w);
        matches!(self.align, Align::Left | Align::Justify)
            && line.rect.w < SHORT_LINE_FRACTION * self.rect.w
            && word_width + PARAGRAPH_SPACE_EM * first.run.style.size_pt < space
    }

    /// The first line's baseline.
    pub(super) fn baseline(&self) -> f32 {
        self.lines[0].baseline
    }

    /// True when every line is short enough to be one table cell, not part of a sentence.
    fn lines_are_cells(&self, runs: &[RunIn]) -> bool {
        self.lines.iter().all(|line| {
            let text = line
                .runs
                .iter()
                .map(|&index| runs[index].run.text.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            text.split_whitespace().count() <= MAX_CELL_WORDS
                && text.chars().count() <= MAX_CELL_CHARS
        })
    }

    pub(super) fn line_count(&self) -> usize {
        self.lines.len()
    }

    pub(super) fn line_height(&self) -> f32 {
        let mut steps: Vec<_> = self
            .lines
            .windows(2)
            .map(|pair| pair[1].baseline - pair[0].baseline)
            .collect();
        steps.sort_by(f32::total_cmp);
        match steps.len() {
            0 => self.lines[0].size * 1.2,
            n if n % 2 == 0 => (steps[n / 2 - 1] + steps[n / 2]) / 2.0,
            n => steps[n / 2],
        }
    }

    pub(super) fn content(&self, runs: &[RunIn]) -> BlockContent {
        self.content_with_breaks(runs, |_| false)
    }

    pub(super) fn content_with_breaks(
        &self,
        runs: &[RunIn],
        starts_paragraph: impl Fn(&str) -> bool,
    ) -> BlockContent {
        let align = self.align;
        let mut paragraphs = Vec::new();
        let mut current: Vec<Run> = Vec::new();
        for (line_index, line) in self.lines.iter().enumerate() {
            for (position, &run_index) in line.runs.iter().enumerate() {
                let next = &runs[run_index].run;
                if position > 0 {
                    let prior = &runs[line.runs[position - 1]];
                    current
                        .last_mut()
                        .expect("a previous run exists")
                        .text
                        .push_str(run_separator(prior, &runs[run_index]));
                }
                if let Some(last) = current.last_mut() {
                    if last.style == next.style {
                        last.text.push_str(&next.text);
                        continue;
                    }
                }
                current.push(next.clone());
            }
            let last_line = line_index + 1 == self.lines.len();
            let next_starts_paragraph = self
                .lines
                .get(line_index + 1)
                .is_some_and(|line| starts_paragraph(&runs[line.runs[0]].run.text));
            if last_line || next_starts_paragraph || self.ends_paragraph(line_index, runs) {
                let mut runs = std::mem::take(&mut current);
                for run in &mut runs {
                    run.text = run.text.nfc().collect();
                }
                paragraphs.push(Paragraph {
                    align,
                    kind: ParaKind::Plain,
                    indent: 0,
                    runs,
                });
            } else if let Some(last) = current.last_mut() {
                // Keep visible hyphens. A discretionary soft hyphen is a line break marker.
                if let Some(separator) = wrapped_line_separator(&last.text) {
                    last.text.push_str(separator);
                } else {
                    last.text.pop();
                }
            }
        }
        BlockContent { paragraphs }
    }

    pub(super) fn score(&self, runs: &[RunIn], blocks: &[Block]) -> (f32, Vec<ComplexReason>) {
        let mut reasons = Vec::new();
        for index in self.run_indices() {
            for &reason in &runs[index].reasons {
                if !reasons.contains(&reason) {
                    reasons.push(reason);
                }
            }
        }
        if self.cell.is_none() && self.is_table_like(blocks) {
            reasons.push(ComplexReason::TableLike);
        }
        let penalties = reasons
            .iter()
            .map(|reason| match reason {
                ComplexReason::Clipped
                | ComplexReason::Covered
                | ComplexReason::ColumnGaps
                | ComplexReason::TableLike => 0.5,
                _ => 1.0,
            })
            .sum::<f32>();
        ((1.0 - penalties).max(0.0), reasons)
    }

    fn is_table_like(&self, blocks: &[Block]) -> bool {
        self.lines.windows(2).any(|pair| {
            blocks
                .iter()
                .filter(|other| {
                    horizontal_gap(self.rect, other.rect) > ALIGN_TOLERANCE_PT
                        && pair.iter().all(|anchor| {
                            other
                                .lines
                                .iter()
                                .any(|line| (line.baseline - anchor.baseline).abs() <= 1.0)
                        })
                })
                .take(2)
                .count()
                == 2
        })
    }
}

fn run_separator(prior: &RunIn, next: &RunIn) -> &'static str {
    if horizontal_gap(prior.rect, next.rect) > 0.15 * next.run.style.size_pt
        && !prior.run.text.ends_with(char::is_whitespace)
        && !next.run.text.starts_with(char::is_whitespace)
    {
        " "
    } else {
        ""
    }
}

fn wrapped_line_separator(text: &str) -> Option<&'static str> {
    if text.ends_with('\u{00ad}') {
        None
    } else if text.ends_with('-') || text.ends_with(char::is_whitespace) {
        Some("")
    } else {
        Some(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunStyle;

    fn run(text: &str, x: f32, baseline: f32, width: f32) -> RunIn {
        RunIn {
            object_index: 0,
            position: TextPosition {
                x,
                y: baseline,
                size: 11.0,
            },
            run: Run {
                text: text.into(),
                style: RunStyle {
                    family: "Helvetica".into(),
                    css_family: "sans-serif".into(),
                    size_pt: 11.0,
                    bold: false,
                    italic: false,
                    underline: false,
                    color: "#000000".into(),
                },
            },
            rect: RectPt {
                x,
                y: baseline - 8.0,
                w: width,
                h: 10.0,
            },
            baseline,
            reasons: Vec::new(),
        }
    }

    #[test]
    fn joins_split_text_and_preserves_a_paragraph_break() {
        let runs = [
            run("Hello", 72.0, 130.0, 24.0),
            run("world", 99.0, 130.0, 24.0),
            run("Short.", 72.0, 144.0, 26.0),
            run("Next paragraph", 72.0, 158.0, 52.0),
        ];
        let blocks = group_blocks(&runs, 612.0);
        assert_eq!(blocks.len(), 1);
        assert_eq!(blocks[0].line_height(), 14.0);
        let content = blocks[0].content(&runs);
        assert_eq!(content.paragraphs.len(), 2);
        assert_eq!(content.paragraphs[0].runs[0].text, "Hello world Short.");
        assert_eq!(content.paragraphs[1].runs[0].text, "Next paragraph");
    }

    #[test]
    fn aligned_columns_of_long_lines_are_prose_not_table_cells() {
        let runs: Vec<_> = [72.0, 200.0, 330.0]
            .into_iter()
            .flat_map(|x| {
                [100.0, 114.0]
                    .into_iter()
                    .map(move |y| run("one two three four five six seven eight", x, y, 60.0))
            })
            .collect();
        let columns = group_blocks(&runs, 612.0);
        assert_eq!(columns.len(), 3, "prose columns stay whole blocks");
        assert!(columns.iter().all(|block| block.table.is_none()));
        assert!(columns
            .iter()
            .all(|block| block.score(&runs, &columns).1 == vec![ComplexReason::TableLike]));
    }

    #[test]
    fn a_wide_line_in_one_column_keeps_that_column_whole_but_splits_the_short_ones() {
        let mut runs: Vec<_> = [72.0, 200.0]
            .into_iter()
            .flat_map(|x| {
                [100.0, 114.0]
                    .into_iter()
                    .map(move |y| run("cell", x, y, 20.0))
            })
            .collect();
        runs.extend([100.0, 114.0].into_iter().map(|y| {
            run(
                "this column is a long sentence of prose here",
                330.0,
                y,
                60.0,
            )
        }));
        let blocks = group_blocks(&runs, 612.0);
        assert_eq!(
            blocks.iter().filter(|block| block.table.is_some()).count(),
            4
        );
        assert_eq!(
            blocks.iter().filter(|block| block.table.is_none()).count(),
            1
        );
    }

    #[test]
    fn leaves_two_columns_separate_and_splits_three_aligned_columns_into_table_cells() {
        let runs: Vec<_> = [72.0, 200.0, 330.0]
            .into_iter()
            .flat_map(|x| {
                [100.0, 114.0]
                    .into_iter()
                    .map(move |y| run("cell", x, y, 20.0))
            })
            .collect();
        let columns = group_blocks(&runs[..4], 612.0);
        assert_eq!(columns.len(), 2);
        assert!(columns
            .iter()
            .all(|block| block.score(&runs, &columns).1.is_empty()));

        // Three aligned columns are a table: every line is its own cell block, all one table,
        // and a cell is an ordinary one-line block that scores as editable.
        let table = group_blocks(&runs, 612.0);
        assert_eq!(table.len(), 6);
        assert!(table.iter().all(|block| block.line_count() == 1));
        assert!(table
            .iter()
            .all(|block| block.table == table[0].table && block.table.is_some()));
        assert!(table
            .iter()
            .all(|block| block.score(&runs, &table).1.is_empty()));
    }
}
