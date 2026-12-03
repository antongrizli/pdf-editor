//! CommonMark flows into the existing PDF text layout and font embedder.

mod parse;
mod write_pdf;

use pulldown_cmark::{Event, Options, Parser, Tag};

use crate::{CoreError, CoreResult, RectPt};

const MAX_MARKDOWN_BYTES: usize = 1024 * 1024;
const MAX_NESTING: usize = 32;

fn parser(markdown: &str) -> Parser<'_> {
    Parser::new_ext(
        markdown,
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS,
    )
}

pub(crate) fn validate(markdown: &str) -> CoreResult<bool> {
    if markdown.len() > MAX_MARKDOWN_BYTES {
        return Err(CoreError::InvalidRequest("Markdown exceeds 1 MiB".into()));
    }
    let mut depth = 0;
    let mut wants_assets = false;
    for event in parser(markdown) {
        match event {
            Event::Start(tag) => {
                depth += 1;
                if depth > MAX_NESTING {
                    return Err(CoreError::InvalidRequest(
                        "Markdown is nested too deeply".into(),
                    ));
                }
                if let Tag::Image { dest_url, .. } = tag {
                    wants_assets |= dest_url.starts_with("pdf-editor-assets/");
                }
            }
            Event::End(_) => depth -= 1,
            _ => {}
        }
    }
    Ok(wants_assets)
}

#[derive(Clone, Copy)]
pub(crate) struct PageLayout {
    width: f32,
    height: f32,
    margin: [f32; 4],
}

impl PageLayout {
    pub(crate) fn new(width: f32, height: f32, bounds: impl Iterator<Item = RectPt>) -> Self {
        let mut measured = [f32::INFINITY; 4];
        for r in bounds {
            let inset = [r.x, width - (r.x + r.w), r.y, height - (r.y + r.h)];
            for (m, i) in measured.iter_mut().zip(inset) {
                *m = m.min(i);
            }
        }
        // Content extents approximate source margins. Clamp them so headers,
        // footers, and sparsely populated pages still leave room for flowing text.
        let caps = [width, width, height, height].map(|side| (side * 0.2).min(72.0));
        let margin = std::array::from_fn(|i| {
            let value = if measured[i].is_finite() {
                measured[i]
            } else {
                48.0
            };
            value.clamp(18.0_f32.min(caps[i]), caps[i])
        });
        Self {
            width,
            height,
            margin,
        }
    }

    fn body_size(self) -> f32 {
        11.0_f32.min(self.width / 36.0).min(self.height / 10.0)
    }

    fn content_width(self) -> f32 {
        self.width - self.margin[0] - self.margin[1]
    }

    fn content_height(self) -> f32 {
        self.height - self.margin[2] - self.margin[3]
    }
}

pub(crate) fn render(
    markdown: &str,
    layout: PageLayout,
    pngs: Vec<(String, Vec<u8>)>,
) -> CoreResult<Vec<u8>> {
    let (blocks, image_indices) = parse::blocks(markdown, layout, &pngs);
    write_pdf::render(blocks, layout, pngs, image_indices)
}
