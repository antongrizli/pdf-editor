use std::collections::{BTreeSet, HashMap, HashSet};

use fonts::{FontClass, FontFace};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};
use unicode_normalization::UnicodeNormalization;
use unicode_segmentation::UnicodeSegmentation;

use crate::geometry::PageFrame;
use crate::images::prepare_image;
use crate::text::decimal;
use crate::text::embed::embed_subset;
use crate::text::emit::{emit_block, Encoder, WriteFont};
use crate::text::layout::{self, Grow, LayoutBox, LayoutParagraph, Measure, Placed};
use crate::{CoreError, CoreResult, RectPt, MAX_NEW_DOCUMENT_PAGES};

use super::parse::Block;
use super::PageLayout;

const LINE_RATIO: f32 = 1.4;

pub(super) fn render(
    mut blocks: Vec<Block>,
    layout: PageLayout,
    pngs: Vec<(String, Vec<u8>)>,
    image_indices: HashSet<usize>,
) -> CoreResult<Vec<u8>> {
    let mut doc = Document::with_version("1.7");
    let pages_id = doc.new_object_id();
    let first = make_page(&mut doc, pages_id, layout);

    let mut fonts = Faces::new();
    let mut image_resources = Dictionary::new();
    let mut images = HashMap::new();
    for (index, (_, png)) in pngs.into_iter().enumerate() {
        if !image_indices.contains(&index) {
            continue;
        }
        let mut image = prepare_image(&png)?;
        if let Some(mask) = image.mask {
            image.image.dict.set("SMask", doc.add_object(mask));
        }
        let name = format!("Im{index}");
        image_resources.set(name.as_bytes(), doc.add_object(image.image));
        images.insert(
            index,
            Image {
                name,
                width: image.width,
                height: image.height,
            },
        );
    }
    doc.get_dictionary_mut(first)
        .map_err(pdf_error)?
        .set("Resources", dictionary! { "XObject" => image_resources });

    let mut flow = Flow::new(layout);
    for block in &mut blocks {
        match block {
            Block::Text(para) => {
                fonts.prepare(para)?;
                flow.text(para, &fonts)?;
            }
            Block::Table(rows) => {
                for row in rows.iter_mut() {
                    for cell in row.iter_mut() {
                        fonts.prepare(cell)?;
                    }
                }
                flow.table(rows, &fonts)?;
            }
            Block::Image(index) => flow.image(*index, &images[index])?,
            Block::Rule => flow.rule()?,
        }
    }

    let font_resources = fonts.embed(&mut doc, first)?;
    let resources = doc
        .get_dictionary_mut(first)
        .map_err(pdf_error)?
        .remove(b"Resources")
        .expect("generated first page has resources");
    let frame = PageFrame::unrotated(layout.width, layout.height);

    let mut ids = Vec::with_capacity(flow.pages.len());
    let mut mark_id = 1;
    for (index, elements) in flow.pages.into_iter().enumerate() {
        let page = if index == 0 {
            first
        } else {
            make_page(&mut doc, pages_id, layout)
        };
        let mut content = Vec::new();
        for element in elements {
            match element {
                Draw::Text(placed) => {
                    content.extend(emit_block(&placed, &font_resources, frame, mark_id));
                    mark_id += 1;
                }
                Draw::Image(index, r) => {
                    let [w, h, x, y] = [r.w, r.h, r.x, layout.height - r.y - r.h].map(pdf_number);
                    let name = &images[&index].name;
                    content.extend_from_slice(
                        format!("q\n{w} 0 0 {h} {x} {y} cm\n/{name} Do\nQ\n").as_bytes(),
                    );
                }
                Draw::Box(r) => {
                    let [x, y, w, h] = [r.x, layout.height - r.y - r.h, r.w, r.h].map(pdf_number);
                    content.extend_from_slice(
                        format!("q\n0.72 G 0.4 w\n{x} {y} {w} {h} re S\nQ\n").as_bytes(),
                    );
                }
            }
        }
        let mut stream = Stream::new(Dictionary::new(), content);
        stream.compress().map_err(pdf_error)?;
        let stream = doc.add_object(stream);
        doc.get_dictionary_mut(page)
            .map_err(pdf_error)?
            .set("Contents", stream);
        ids.push(Object::Reference(page));
    }

    doc.objects.insert(
        pages_id,
        dictionary! {
            "Type" => "Pages",
            "Count" => ids.len() as i64,
            "Kids" => ids,
            "Resources" => resources,
        }
        .into(),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    let mut bytes = Vec::new();
    doc.save_to(&mut bytes).map_err(pdf_error)?;
    Ok(bytes)
}

fn make_page(doc: &mut Document, parent: ObjectId, layout: PageLayout) -> ObjectId {
    doc.add_object(dictionary! {
        "Type" => "Page",
        "Parent" => parent,
        "MediaBox" => vec![0.into(), 0.into(), layout.width.into(), layout.height.into()],
    })
}

fn pdf_number(value: f32) -> String {
    decimal(f64::from(value))
}

fn pdf_error(e: impl std::fmt::Display) -> CoreError {
    CoreError::InvalidPdf(format!("Could not build the Markdown PDF ({e})"))
}

struct Face {
    font: FontFace,
    chars: BTreeSet<char>,
    advance_em: HashMap<char, f32>,
    ascent_em: f32,
    descent_em: f32,
    space_em: f32,
}

impl Face {
    fn new(font: FontFace) -> Self {
        let metrics = font.metrics();
        let upem = f32::from(metrics.units_per_em);
        let space_em = font.advance_em(' ').unwrap_or(0.26);
        Self {
            font,
            chars: BTreeSet::new(),
            advance_em: HashMap::new(),
            ascent_em: f32::from(metrics.ascender) / upem,
            descent_em: -f32::from(metrics.descender) / upem,
            space_em,
        }
    }

    fn register_character(&mut self, ch: char) -> CoreResult<()> {
        if ch.is_whitespace() || self.chars.contains(&ch) {
            return Ok(());
        }
        let advance = self.font.advance_em(ch).ok_or_else(|| {
            CoreError::InvalidRequest(format!(
                "The PDF fonts cannot render ‘{ch}’ (U+{:04X}). Edit the Markdown or export it as a file to preserve the text.",
                ch as u32
            ))
        })?;
        self.advance_em
            .insert(ch, (advance * 1000.0).round() / 1000.0);
        self.chars.insert(ch);
        Ok(())
    }
}

struct Faces([Face; 5]);

impl Faces {
    fn new() -> Self {
        let font = |bold, italic| Face::new(fonts::bundled(FontClass::Sans, bold, italic));
        Self([
            font(false, false),
            font(true, false),
            font(false, true),
            font(true, true),
            Face::new(fonts::bundled(FontClass::Mono, false, false)),
        ])
    }

    fn prepare(&mut self, para: &mut LayoutParagraph) -> CoreResult<()> {
        if let Some(marker) = para.marker.as_mut() {
            let face = &mut self.0[marker.font];
            marker.text = marker.text.nfc().collect();
            for ch in marker.text.chars() {
                face.register_character(ch)?;
            }
        }
        // Match the layout engine's grapheme ownership at inline formatting
        // boundaries, so font selection sees each complete combining sequence.
        let mut text = String::new();
        let ends: Vec<_> = para
            .runs
            .iter_mut()
            .map(|run| {
                text.push_str(&run.text);
                run.text.clear();
                text.len()
            })
            .collect();
        let mut index = 0;
        for (offset, grapheme) in text.grapheme_indices(true) {
            while offset >= ends[index] {
                index += 1;
            }
            let run = &mut para.runs[index];
            let face = &mut self.0[run.font];
            for ch in grapheme.nfc() {
                face.register_character(ch)?;
                run.text.push(ch);
            }
        }
        Ok(())
    }

    fn embed(&self, doc: &mut Document, page: ObjectId) -> CoreResult<Vec<WriteFont>> {
        self.0
            .iter()
            .map(|face| {
                let embedded = embed_subset(doc, page, &face.font, &face.chars)?;
                Ok(WriteFont {
                    resource: embedded.resource,
                    encoder: Encoder::TwoByte(embedded.codes),
                    space_glyph: true,
                    space_em: face.space_em,
                })
            })
            .collect()
    }
}

impl Measure for Faces {
    fn advance(&self, font: usize, text: &str, size: f32) -> f32 {
        let face = &self.0[font];
        size * text
            .chars()
            .map(|ch| {
                if ch.is_whitespace() {
                    face.space_em
                } else {
                    face.advance_em[&ch]
                }
            })
            .sum::<f32>()
    }

    fn ascent(&self, font: usize, size: f32) -> f32 {
        self.0[font].ascent_em * size
    }

    fn descent(&self, font: usize, size: f32) -> f32 {
        self.0[font].descent_em * size
    }
}

struct Image {
    name: String,
    width: u32,
    height: u32,
}

enum Draw {
    Text(Vec<Placed>),
    Image(usize, RectPt),
    Box(RectPt),
}

struct Flow {
    layout: PageLayout,
    y: f32,
    pages: Vec<Vec<Draw>>,
}

impl Flow {
    fn new(layout: PageLayout) -> Self {
        Self {
            layout,
            y: layout.margin[2],
            pages: vec![Vec::new()],
        }
    }

    fn push(&mut self, draw: Draw) {
        self.pages
            .last_mut()
            .expect("flow always has a page")
            .push(draw);
    }

    fn fit(&mut self, height: f32) -> CoreResult<bool> {
        let top = self.layout.margin[2];
        if self.y <= top || self.y + height <= self.layout.height - self.layout.margin[3] {
            return Ok(false);
        }
        if self.pages.len() >= MAX_NEW_DOCUMENT_PAGES as usize {
            return Err(CoreError::InvalidRequest(format!(
                "Markdown produces more than {MAX_NEW_DOCUMENT_PAGES} pages"
            )));
        }
        self.pages.push(Vec::new());
        self.y = top;
        Ok(true)
    }

    fn text(&mut self, para: &LayoutParagraph, fonts: &Faces) -> CoreResult<()> {
        let x = self.layout.margin[0];
        let laid_out = measure(para, fonts, x, self.layout.content_width());
        let mut fragment = Vec::new();
        let mut shift = self.y;
        let mut previous_bottom = 0.0;
        for line in split_lines(laid_out) {
            let baseline = line[0].baseline;
            let ascent = line
                .iter()
                .map(|p| fonts.ascent(p.font, p.size))
                .fold(0.0, f32::max);
            let descent = line
                .iter()
                .map(|p| fonts.descent(p.font, p.size))
                .fold(0.0, f32::max);
            let top = baseline - ascent;
            let bottom = baseline + descent;
            // Place the completed portion on the old page before starting the
            // next line. At a page break reset the line's top, including its
            // ascent, to the next page's top margin.
            let required = if fragment.is_empty() {
                bottom
            } else {
                bottom - previous_bottom
            };
            self.y = shift + previous_bottom;
            let old_page = self.pages.len() - 1;
            if self.fit(required)? {
                if !fragment.is_empty() {
                    self.pages[old_page].push(Draw::Text(std::mem::take(&mut fragment)));
                }
                shift = self.y - top;
            }
            fragment.extend(line.into_iter().map(|p| shift_down(p, shift)));
            previous_bottom = bottom;
        }
        if !fragment.is_empty() {
            self.push(Draw::Text(fragment));
        }
        self.y = shift + previous_bottom + self.layout.body_size() * 0.52;
        Ok(())
    }

    fn image(&mut self, index: usize, image: &Image) -> CoreResult<()> {
        let iw = image.width as f32;
        let ih = image.height as f32;
        let scale = 0.75_f32
            .min(self.layout.content_width() / iw)
            .min(self.layout.content_height() * 0.9 / ih);
        let h = ih * scale;
        self.fit(h)?;
        self.push(Draw::Image(
            index,
            RectPt {
                x: self.layout.margin[0],
                y: self.y,
                w: iw * scale,
                h,
            },
        ));
        self.y += h + self.layout.body_size() * 0.52;
        Ok(())
    }

    fn rule(&mut self) -> CoreResult<()> {
        let gap = self.layout.body_size() * 0.5;
        self.fit(gap * 2.0)?;
        self.push(Draw::Box(RectPt {
            x: self.layout.margin[0],
            y: self.y + gap,
            w: self.layout.content_width(),
            h: 0.0,
        }));
        self.y += gap * 2.0;
        Ok(())
    }

    fn table(&mut self, rows: &mut [Vec<LayoutParagraph>], fonts: &Faces) -> CoreResult<()> {
        let size = self.layout.body_size();
        let columns = rows.first().map_or(0, Vec::len);
        if columns == 0 {
            return Ok(());
        }
        let width = self.layout.content_width() / columns as f32;
        let padding = (width * 0.16).min(size * 0.42);
        let cell_font_cap = (width - 2.0 * padding) * 0.7;
        for row in rows {
            let mut cells: Vec<_> = row
                .iter_mut()
                .enumerate()
                .map(|(column, cell)| {
                    for run in &mut cell.runs {
                        run.size = run.size.min(cell_font_cap);
                    }
                    let x = self.layout.margin[0] + column as f32 * width + padding;
                    split_lines(measure(cell, fonts, x, width - 2.0 * padding)).into_iter()
                })
                .collect();
            let lines = cells
                .iter()
                .map(ExactSizeIterator::len)
                .max()
                .unwrap_or(0)
                .max(1);
            let line_height = size.min(cell_font_cap) * LINE_RATIO;
            let mut remaining = lines;
            while remaining > 0 {
                self.fit(line_height + padding * 2.0)?;
                let space = self.layout.height - self.layout.margin[3] - self.y - padding * 2.0;
                let count = remaining.min(((space / line_height).floor() as usize).max(1));
                let h = count as f32 * line_height + 2.0 * padding;
                for (column, cell) in cells.iter_mut().enumerate() {
                    let draw = cell
                        .by_ref()
                        .take(count)
                        .enumerate()
                        .flat_map(|(line, placed)| {
                            let baseline = placed[0].baseline;
                            let ascent = placed
                                .iter()
                                .map(|p| fonts.ascent(p.font, p.size))
                                .fold(0.0, f32::max);
                            let y =
                                self.y + padding + line as f32 * line_height + ascent - baseline;
                            placed.into_iter().map(move |p| shift_down(p, y))
                        })
                        .collect::<Vec<_>>();
                    self.push(Draw::Box(RectPt {
                        x: self.layout.margin[0] + column as f32 * width,
                        y: self.y,
                        w: width,
                        h,
                    }));
                    if !draw.is_empty() {
                        self.push(Draw::Text(draw));
                    }
                }
                self.y += h;
                remaining -= count;
            }
        }
        self.y += size * 0.52;
        Ok(())
    }
}

fn measure(para: &LayoutParagraph, fonts: &Faces, x: f32, width: f32) -> Vec<Placed> {
    layout::layout(
        std::slice::from_ref(para),
        &LayoutBox {
            x,
            top: 0.0,
            width,
            page_bottom: f32::MAX,
            page_right: x + width,
            line_ratio: LINE_RATIO,
            grow: Grow::Fixed,
        },
        fonts,
    )
    .placed
}

fn split_lines(placed: Vec<Placed>) -> Vec<Vec<Placed>> {
    let mut lines: Vec<Vec<Placed>> = Vec::new();
    for item in placed {
        if let Some(line) = lines
            .last_mut()
            .filter(|last| last[0].baseline == item.baseline)
        {
            line.push(item);
        } else {
            lines.push(vec![item]);
        }
    }
    lines
}

fn shift_down(mut placed: Placed, dy: f32) -> Placed {
    placed.baseline += dy;
    if let Some((_, _, y, _)) = placed.underline.as_mut() {
        *y += dy;
    }
    placed
}
