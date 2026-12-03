use std::collections::{HashMap, HashSet};

use pulldown_cmark::{Alignment, Event, Tag, TagEnd};

use crate::text::layout::{LayoutParagraph, StyledRun};
use crate::Align;

use super::{parser, PageLayout};

pub(super) enum Block {
    Text(LayoutParagraph),
    Table(Vec<Vec<LayoutParagraph>>),
    Image(usize),
    Rule,
}

// The two low bits select bold and italic faces. Monospaced code uses a
// separate face.
pub(super) const BOLD: usize = 1;
pub(super) const ITALIC: usize = 2;
pub(super) const MONO: usize = 4;

struct List {
    next_number: Option<u64>,
    pending_marker: Option<String>,
}

struct Table {
    alignments: Vec<Alignment>,
    rows: Vec<Vec<LayoutParagraph>>,
    cells: Vec<LayoutParagraph>,
    header: bool,
}

#[derive(Default)]
struct FlowParser {
    blocks: Vec<Block>,
    lists: Vec<List>,
    table: Option<Table>,
    runs: Vec<StyledRun>,
    heading: Option<u8>,
    bold: usize,
    italic: usize,
    link: usize,
    quote: usize,
    code_block: bool,
}

impl FlowParser {
    fn text(&mut self, value: &str, code: bool, body_size: f32) {
        let code = self.code_block || code;
        let bold = self.bold > 0
            || self.heading.is_some()
            || self.table.as_ref().is_some_and(|table| table.header);
        let italic = self.italic > 0;
        let font = if code {
            MONO
        } else {
            usize::from(bold) * BOLD + usize::from(italic) * ITALIC
        };
        let size = self.heading.map_or(body_size, |level| {
            body_size * [2.0, 1.55, 1.3, 1.15, 1.05, 1.0][usize::from(level) - 1]
        });
        let color = if self.link > 0 {
            [28, 77, 135]
        } else if self.quote > 0 {
            [63, 68, 75]
        } else {
            [26, 28, 31]
        };
        self.runs.push(StyledRun {
            text: value.replace('\t', if code { "    " } else { " " }),
            font,
            size,
            color,
            underline: self.link > 0,
        });
    }

    fn finish_text(&mut self, layout: PageLayout) {
        if self.runs.is_empty() {
            return;
        }
        let size = layout.body_size();
        let depth = self.lists.len();
        let marker = self
            .lists
            .last_mut()
            .and_then(|list| list.pending_marker.take());
        let max_indent = layout.content_width() * 0.28;
        let level_offset =
            ((depth.saturating_sub(1) + self.quote) as f32 * (size * 1.35)).min(max_indent);
        let list_indent = if depth > 0 { size * 1.6 } else { 0.0 };
        self.blocks.push(Block::Text(LayoutParagraph {
            align: Align::Left,
            left_indent: (level_offset + list_indent).min(max_indent),
            level_offset,
            marker: marker.map(|text| StyledRun {
                text,
                font: 0,
                size,
                color: [26, 28, 31],
                underline: false,
            }),
            runs: std::mem::take(&mut self.runs),
        }));
    }

    fn finish_cell(&mut self) {
        let table = self.table.as_mut().expect("table cell has a table");
        let align = match table.alignments[table.cells.len()] {
            Alignment::None | Alignment::Left => Align::Left,
            Alignment::Center => Align::Center,
            Alignment::Right => Align::Right,
        };
        table.cells.push(LayoutParagraph {
            align,
            left_indent: 0.0,
            level_offset: 0.0,
            marker: None,
            runs: std::mem::take(&mut self.runs),
        });
    }
}

/// An image can only refer to the bytes already extracted from the selected PDF.
/// Unmatched references keep their Markdown alt text in the document.
pub(super) fn blocks(
    markdown: &str,
    layout: PageLayout,
    pngs: &[(String, Vec<u8>)],
) -> (Vec<Block>, HashSet<usize>) {
    let assets: HashMap<_, _> = pngs
        .iter()
        .enumerate()
        .map(|(i, (name, _))| (name.as_str(), i))
        .collect();
    let mut used_images = HashSet::new();
    let mut flow = FlowParser::default();
    let mut events = parser(markdown);
    let body_size = layout.body_size();
    while let Some(event) = events.next() {
        match event {
            Event::Start(Tag::Heading { level, .. }) => flow.heading = Some(level as u8),
            Event::Start(Tag::BlockQuote(_)) => {
                flow.finish_text(layout);
                flow.quote += 1;
            }
            Event::Start(Tag::CodeBlock(_)) => {
                flow.finish_text(layout);
                flow.code_block = true;
            }
            Event::Start(Tag::List(next_number)) => {
                flow.finish_text(layout);
                flow.lists.push(List {
                    next_number,
                    pending_marker: None,
                });
            }
            Event::Start(Tag::Item) => {
                let list = flow.lists.last_mut().expect("item has a list");
                list.pending_marker = Some(match &mut list.next_number {
                    Some(number) => {
                        let marker = format!("{number}.");
                        *number = number.saturating_add(1);
                        marker
                    }
                    None => "•".into(),
                });
            }
            Event::Start(Tag::Table(alignments)) => {
                flow.finish_text(layout);
                flow.table = Some(Table {
                    alignments,
                    rows: Vec::new(),
                    cells: Vec::new(),
                    header: false,
                });
            }
            Event::Start(Tag::TableHead) => flow.table.as_mut().unwrap().header = true,
            Event::Start(Tag::Emphasis) => flow.italic += 1,
            Event::Start(Tag::Strong) => flow.bold += 1,
            Event::Start(Tag::Link { .. }) => flow.link += 1,
            Event::Start(Tag::Image { dest_url, .. }) => {
                let label = image_label(&mut events);
                if let Some(&index) = assets
                    .get(dest_url.as_ref())
                    .filter(|_| flow.table.is_none())
                {
                    flow.finish_text(layout);
                    flow.blocks.push(Block::Image(index));
                    used_images.insert(index);
                } else {
                    flow.text(&label, false, body_size);
                }
            }
            Event::End(TagEnd::Paragraph | TagEnd::Item | TagEnd::HtmlBlock) => {
                flow.finish_text(layout)
            }
            Event::End(TagEnd::Heading(_)) => {
                flow.finish_text(layout);
                flow.heading = None;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                flow.finish_text(layout);
                flow.quote -= 1;
            }
            Event::End(TagEnd::List(_)) => {
                flow.lists.pop();
            }
            Event::End(TagEnd::CodeBlock) => {
                if let Some(last) = flow.runs.last_mut() {
                    last.text.truncate(last.text.trim_end_matches('\n').len());
                }
                flow.finish_text(layout);
                flow.code_block = false;
            }
            Event::End(TagEnd::Table) => {
                let table = flow.table.take().expect("table end has a table");
                flow.blocks.push(Block::Table(table.rows));
            }
            Event::End(TagEnd::TableHead | TagEnd::TableRow) => {
                let table = flow.table.as_mut().unwrap();
                table.rows.push(std::mem::take(&mut table.cells));
                table.header = false;
            }
            Event::End(TagEnd::TableCell) => flow.finish_cell(),
            Event::End(TagEnd::Emphasis) => flow.italic -= 1,
            Event::End(TagEnd::Strong) => flow.bold -= 1,
            Event::End(TagEnd::Link) => flow.link -= 1,
            Event::InlineHtml(html) if flow.table.is_some() && html.as_ref() == "<br>" => {
                flow.text("\n", false, body_size);
            }
            // HTML markup is rendered literally.
            Event::Text(text) | Event::Html(text) | Event::InlineHtml(text) => {
                flow.text(&text, false, body_size)
            }
            Event::Code(code) => flow.text(&code, true, body_size),
            Event::SoftBreak => flow.text(" ", false, body_size),
            Event::HardBreak => flow.text("\n", false, body_size),
            Event::Rule => {
                flow.finish_text(layout);
                flow.blocks.push(Block::Rule);
            }
            Event::TaskListMarker(checked) => {
                flow.text(if checked { "[x] " } else { "[ ] " }, false, body_size)
            }
            _ => {}
        }
    }
    flow.finish_text(layout);
    (flow.blocks, used_images)
}

fn image_label(events: &mut pulldown_cmark::Parser<'_>) -> String {
    let mut label = String::new();
    let mut depth = 1;
    for event in events {
        match event {
            Event::Text(text) | Event::Code(text) => label.push_str(&text),
            Event::SoftBreak | Event::HardBreak => label.push(' '),
            Event::Start(Tag::Image { .. }) => depth += 1,
            Event::End(TagEnd::Image) => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
    }
    label
}
