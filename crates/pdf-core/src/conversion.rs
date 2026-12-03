//! Flowing document exports from the current PDF revision.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io::Cursor;
use std::io::Write;
use std::path::Path;

use pdfium_render::prelude::*;
use pulldown_cmark::{Event, LinkType, Options, Parser, Tag};
use serde::Deserialize;

use crate::document::OpenDoc;
use crate::geometry::PageFrame;
use crate::pages::validate_pages;
use crate::text::conversion_blocks;
use crate::{
    Align, CoreError, CoreResult, OcrPageResult, ParaKind, Paragraph, RectPt, Run, RunStyle,
};

mod docx;
mod scan_grid;

const ASSET_PREFIX: &str = "pdf-editor-assets";
const MAX_IMAGE_DIMENSION: i32 = 2400;
const MAX_IMAGE_SOURCE_PIXELS: f64 = 40_000_000.0;
const MAX_IMAGE_BYTES: usize = 64 * 1024 * 1024;
const MAX_IMAGES: usize = 512;
const MAX_MARKDOWN_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConversionFormat {
    Markdown,
    Docx,
}

impl ConversionFormat {
    pub fn dialog_filter(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::Markdown => ("Markdown", &["md", "markdown"]),
            Self::Docx => ("Word document", &["docx"]),
        }
    }
}

#[derive(Default)]
struct Document {
    blocks: Vec<Block>,
    images: Images,
}

#[derive(Default)]
struct Images {
    entries: Vec<Image>,
    bytes: usize,
}

enum Block {
    Paragraphs(Vec<Paragraph>),
    Table(Vec<Vec<Vec<Paragraph>>>),
    Image(usize),
}

struct Image {
    png: Vec<u8>,
    pixel_width: u32,
    pixel_height: u32,
    width_pt: f32,
}

struct Positioned {
    rect: RectPt,
    block: Block,
}

pub(crate) fn markdown(
    pdfium: &'static Pdfium,
    open: &OpenDoc,
    revision: u64,
    pages: Vec<u32>,
    recognized: Vec<OcrPageResult>,
) -> CoreResult<String> {
    Ok(extract(pdfium, open, revision, pages, recognized)?.markdown())
}

pub(crate) fn markdown_assets(
    pdfium: &'static Pdfium,
    open: &OpenDoc,
    revision: u64,
    pages: Vec<u32>,
) -> CoreResult<Vec<(String, Vec<u8>)>> {
    Ok(extract(pdfium, open, revision, pages, Vec::new())?
        .images
        .entries
        .into_iter()
        .enumerate()
        .map(|(index, image)| (asset_reference(index), image.png))
        .collect())
}

pub(crate) fn export(
    pdfium: &'static Pdfium,
    open: &OpenDoc,
    revision: u64,
    pages: Vec<u32>,
    format: ConversionFormat,
    dest: &Path,
    markdown: Option<String>,
) -> CoreResult<()> {
    if matches!(format, ConversionFormat::Docx) && markdown.is_some() {
        return Err(CoreError::InvalidRequest(
            "Edited Markdown can only be saved as Markdown.".into(),
        ));
    }
    let format_extensions = format.dialog_filter().1;
    if !dest
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            format_extensions
                .iter()
                .any(|expected| ext.eq_ignore_ascii_case(expected))
        })
    {
        return Err(CoreError::InvalidRequest(format!(
            "Choose a destination with a .{} extension.",
            format_extensions[0]
        )));
    }
    if markdown
        .as_ref()
        .is_some_and(|value| value.len() > MAX_MARKDOWN_BYTES)
    {
        return Err(CoreError::InvalidRequest(
            "The edited Markdown exceeds the 8 MiB export limit.".into(),
        ));
    }
    let document = extract(pdfium, open, revision, pages, Vec::new())?;
    match format {
        ConversionFormat::Markdown => {
            let markdown = markdown.unwrap_or_else(|| document.markdown());
            write_markdown(dest, markdown, &document.images.entries)
        }
        ConversionFormat::Docx => {
            let bytes = docx::package(&document)?;
            crate::save::write_atomic(dest, &bytes, false)?;
            Ok(())
        }
    }
}

pub(crate) fn same_path(source: &Path, destination: &Path) -> bool {
    if source == destination
        || match (source.canonicalize(), destination.canonicalize()) {
            (Ok(source), Ok(destination)) => source == destination,
            _ => false,
        }
    {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;

        if let (Ok(source), Ok(destination)) = (source.metadata(), destination.metadata()) {
            return source.dev() == destination.dev() && source.ino() == destination.ino();
        }
    }
    false
}

fn extract(
    pdfium: &'static Pdfium,
    open: &OpenDoc,
    revision: u64,
    pages: Vec<u32>,
    recognized: Vec<OcrPageResult>,
) -> CoreResult<Document> {
    if revision != open.revision {
        return Err(CoreError::Stale);
    }
    let pages = validate_pages(&pages, open.doc.pages().len() as u32)?;
    // PDFium's processed image extraction temporarily transforms page objects.
    // Restoring their matrices does not restore PDFium's live rendering state.
    let extraction_doc = open.reload(pdfium, crate::save::serialize(&open.doc)?)?;
    let mut document = Document::default();
    let mut recognized: HashMap<_, _> = recognized
        .into_iter()
        .map(|result| (result.page, result.lines))
        .collect();
    for index in pages {
        let scan_lines = recognized.remove(&index).filter(|lines| !lines.is_empty());
        let grids = if scan_lines.is_some() {
            crate::ocr::raster_for_recognition(open, index)
                .map(|raster| scan_grid::detect(&raster.pixels))
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let page = extraction_doc
            .pages()
            .get(index as PdfPageIndex)
            .map_err(|error| CoreError::Pdfium(format!("{error:?}")))?;
        let (blocks, tables) =
            conversion_blocks(&page, index, revision, |text| list_prefix(text).is_some())?;
        let body_size = body_size(&blocks);
        let mut blocks: HashMap<_, _> = blocks.into_iter().map(|block| (block.id, block)).collect();
        let mut positioned = Vec::new();
        for table in tables {
            if u64::from(table.rows) * u64::from(table.cols) > 100_000 {
                continue;
            }
            let mut rows = vec![vec![Vec::new(); table.cols as usize]; table.rows as usize];
            for cell in table.cells {
                if let Some(block) = blocks.remove(&cell.block) {
                    rows[cell.row as usize][cell.col as usize].extend(block.content.paragraphs);
                }
            }
            positioned.push(Positioned {
                rect: table.rect,
                block: Block::Table(rows),
            });
        }
        let mut blocks: Vec<_> = blocks.into_values().collect();
        blocks.sort_by_key(|block| block.id);
        for block in blocks {
            let mut paragraphs = block.content.paragraphs;
            paragraphs
                .retain(|paragraph| paragraph.runs.iter().any(|run| !run.text.trim().is_empty()));
            for paragraph in &mut paragraphs {
                classify(paragraph, body_size);
            }
            if !paragraphs.is_empty() {
                positioned.push(Positioned {
                    rect: block.rect,
                    block: Block::Paragraphs(paragraphs),
                });
            }
        }
        let frame = PageFrame::of(&page)?;
        for object in page.objects().iter() {
            collect_images(
                &extraction_doc,
                &object,
                frame,
                PdfMatrix::IDENTITY,
                0,
                &mut document.images,
                &mut positioned,
            )?;
        }
        if let Some(lines) = scan_lines {
            // Keep asset numbering consistent with the source export.
            document.blocks.extend(recognized_blocks(lines, grids));
            continue;
        }
        reading_order(&mut positioned, 0);
        document
            .blocks
            .extend(positioned.into_iter().map(|item| item.block));
    }
    Ok(document)
}

fn recognized_blocks(mut lines: Vec<::ocr::OcrLine>, grids: Vec<scan_grid::Grid>) -> Vec<Block> {
    lines.sort_by(|a, b| {
        a.quad.top_left[1]
            .total_cmp(&b.quad.top_left[1])
            .then_with(|| a.quad.top_left[0].total_cmp(&b.quad.top_left[0]))
    });
    let style = RunStyle {
        family: "Noto Sans".into(),
        css_family: "Noto Sans".into(),
        size_pt: 12.0,
        bold: false,
        italic: false,
        underline: false,
        color: "#000000".into(),
    };
    let paragraph = |text: String| Paragraph {
        align: Align::Left,
        kind: ParaKind::Plain,
        indent: 0,
        runs: vec![Run {
            text,
            style: style.clone(),
        }],
    };
    let mut blocks = Vec::new();
    for grid in grids {
        let mut rows = vec![vec![Vec::new(); grid.xs.len() - 1]; grid.ys.len() - 1];
        let mut preceding = Vec::new();
        let mut following = Vec::new();
        for line in lines {
            let y = (line.quad.top_left[1] + line.quad.bottom_left[1]) / 2.0;
            let x = (line.quad.top_left[0] + line.quad.top_right[0]) / 2.0;
            let index = |edges: &[f32], v| {
                edges
                    .windows(2)
                    .position(|edge| edge[0] <= v && v < edge[1])
            };
            if let (Some(row), Some(col)) = (index(&grid.ys, y), index(&grid.xs, x)) {
                let words: Option<Vec<_>> = line
                    .words
                    .iter()
                    .map(|word| {
                        let x = (word.quad.top_left[0] + word.quad.top_right[0]) / 2.0;
                        Some((index(&grid.xs, x)?, line.text.get(word.byte_range.clone())?))
                    })
                    .collect();
                if let Some(words) =
                    words.filter(|words| words.windows(2).any(|p| p[0].0 != p[1].0))
                {
                    for chunk in words.chunk_by(|a, b| a.0 == b.0) {
                        let text = chunk
                            .iter()
                            .map(|(_, text)| *text)
                            .collect::<Vec<_>>()
                            .join(" ");
                        rows[row][chunk[0].0].push(paragraph(text));
                    }
                } else {
                    rows[row][col].push(paragraph(line.text));
                }
            } else if y < grid.ys[0] {
                preceding.push(line);
            } else {
                following.push(line);
            }
        }
        if rows.iter().flatten().all(Vec::is_empty) {
            preceding.extend(following);
            lines = preceding;
            continue;
        }
        blocks.push(Block::Paragraphs(scan_paragraphs(preceding, paragraph)));
        blocks.push(Block::Table(rows));
        lines = following;
    }
    blocks.push(Block::Paragraphs(scan_paragraphs(lines, paragraph)));
    blocks
}

fn scan_paragraphs(
    lines: Vec<::ocr::OcrLine>,
    paragraph: impl Fn(String) -> Paragraph,
) -> Vec<Paragraph> {
    lines
        .into_iter()
        .filter(|line| !line.text.trim().is_empty())
        .map(|line| {
            let mut p = paragraph(line.text);
            classify(&mut p, 12.0);
            p
        })
        .collect()
}

fn body_size(blocks: &[crate::TextBlock]) -> f32 {
    // Count characters so a short title or emphasized word can't outweigh body text.
    let mut counts = HashMap::new();
    for run in blocks
        .iter()
        .flat_map(|block| &block.content.paragraphs)
        .flat_map(|p| &p.runs)
    {
        let half_points = (run.style.size_pt * 2.0).round() as u32;
        *counts.entry(half_points).or_insert(0usize) += run.text.chars().count();
    }
    counts
        .into_iter()
        .max_by_key(|&(size, count)| (count, std::cmp::Reverse(size)))
        .map_or(12.0, |(size, _)| size as f32 / 2.0)
}

fn list_prefix(text: &str) -> Option<(ParaKind, usize)> {
    let trimmed = text.trim_start();
    let leading = text.len() - trimmed.len();
    let first = trimmed.chars().next()?;
    let (marker_len, kind) = if matches!(first, '•' | '◦' | '▪' | '‣' | '⁃' | '-' | '*' | '+' | '–')
    {
        (first.len_utf8(), ParaKind::Bullet)
    } else {
        let digits = trimmed.bytes().take_while(u8::is_ascii_digit).count();
        if !(1..=9).contains(&digits)
            || !matches!(trimmed.as_bytes().get(digits), Some(b'.' | b')'))
        {
            return None;
        }
        let number = trimmed[..digits].parse().ok()?;
        (digits + 1, ParaKind::Ordered { number })
    };
    let after_marker = &trimmed[marker_len..];
    if !matches!(first, '•' | '◦' | '▪' | '‣' | '⁃')
        && !after_marker.starts_with(char::is_whitespace)
    {
        return None;
    }
    Some((
        kind,
        leading + trimmed.len() - after_marker.trim_start().len(),
    ))
}

fn classify(paragraph: &mut Paragraph, body_size: f32) {
    let text: String = paragraph.runs.iter().map(|run| run.text.as_str()).collect();
    if let Some((kind, mut bytes)) = list_prefix(&text) {
        paragraph.kind = kind;
        for run in &mut paragraph.runs {
            let remove = bytes.min(run.text.len());
            run.text.drain(..remove);
            bytes -= remove;
        }
        paragraph.runs.retain(|run| !run.text.is_empty());
        return;
    }
    let styled = paragraph
        .runs
        .iter()
        .filter(|run| !run.text.trim().is_empty());
    let size = styled
        .clone()
        .map(|run| run.style.size_pt)
        .reduce(f32::min)
        .unwrap_or(0.0);
    let bold = styled.clone().all(|run| run.style.bold);
    if text.chars().count() <= 180 && size >= body_size * if bold { 1.15 } else { 1.3 } {
        let level = if size >= body_size * 1.75 {
            1
        } else if size >= body_size * 1.4 {
            2
        } else {
            3
        };
        paragraph.kind = ParaKind::Heading { level };
    }
}

// Partition on a column gutter when the regions overlap vertically. Otherwise use
// horizontal gaps to separate a spanning title, table, or footer from the columns.
fn reading_order(items: &mut [Positioned], depth: usize) {
    if items.len() < 2 {
        return;
    }
    if depth < 16 {
        items.sort_by(|a, b| a.rect.x.total_cmp(&b.rect.x));
        if let Some(split) = gutter(items, |rect| (rect.x, rect.w), 12.0) {
            let y_span = |items: &[Positioned]| {
                items
                    .iter()
                    .fold((f32::INFINITY, f32::NEG_INFINITY), |(top, bottom), item| {
                        (top.min(item.rect.y), bottom.max(item.rect.y + item.rect.h))
                    })
            };
            let (left, right) = items.split_at_mut(split);
            let (left_top, left_bottom) = y_span(left);
            let (right_top, right_bottom) = y_span(right);
            if left_bottom.min(right_bottom) > left_top.max(right_top) {
                reading_order(left, depth + 1);
                reading_order(right, depth + 1);
                return;
            }
        }
    }
    items.sort_by(|a, b| {
        a.rect
            .y
            .total_cmp(&b.rect.y)
            .then_with(|| a.rect.x.total_cmp(&b.rect.x))
    });
    if depth < 16 {
        if let Some(split) = gutter(items, |rect| (rect.y, rect.h), 8.0) {
            let (above, below) = items.split_at_mut(split);
            reading_order(above, depth + 1);
            reading_order(below, depth + 1);
        }
    }
}

fn gutter(
    items: &[Positioned],
    axis: impl Fn(RectPt) -> (f32, f32),
    minimum: f32,
) -> Option<usize> {
    let (mut edge, mut widest, mut split) = (f32::NEG_INFINITY, minimum, None);
    for (index, item) in items.iter().enumerate() {
        let (start, extent) = axis(item.rect);
        if index > 0 && start - edge > widest {
            widest = start - edge;
            split = Some(index);
        }
        edge = edge.max(start + extent);
    }
    split
}

fn collect_images(
    pdf: &PdfDocument,
    object: &PdfPageObject,
    frame: PageFrame,
    parent: PdfMatrix,
    depth: usize,
    images: &mut Images,
    positioned: &mut Vec<Positioned>,
) -> CoreResult<()> {
    if let Some(image) = object.as_image_object() {
        let Some((local, rect, width, height)) = (|| {
            let local = object.bounds().ok()?;
            let bounds = local.transform(parent).to_rect();
            let rect = frame.to_displayed_rect(&bounds);
            if rect.w <= 0.0
                || rect.h <= 0.0
                || rect.x >= frame.displayed_width()
                || rect.y >= frame.displayed_height()
                || rect.x + rect.w <= 0.0
                || rect.y + rect.h <= 0.0
            {
                return None;
            }
            let width = image.width().ok()?;
            let height = image.height().ok()?;
            (width > 0 && height > 0).then_some((local.to_rect(), rect, width, height))
        })() else {
            return Ok(());
        };
        // PDFium renders at the original size before applying the requested downscale.
        let fits = |w: f64, h: f64| {
            w.is_finite()
                && h.is_finite()
                && w <= 32_768.0
                && h <= 32_768.0
                && w.max(1.0) * h.max(1.0) <= MAX_IMAGE_SOURCE_PIXELS
        };
        if !fits(f64::from(width), f64::from(height))
            || !fits(
                f64::from(local.width().value),
                f64::from(local.height().value),
            )
            || !fits(f64::from(rect.w), f64::from(rect.h))
        {
            return Err(CoreError::InvalidRequest(
                "An image on the selected pages is too large to convert.".into(),
            ));
        }
        let decoded = if width.max(height) <= MAX_IMAGE_DIMENSION {
            image.get_processed_image(pdf)
        } else if width >= height {
            image.get_processed_image_with_width(pdf, MAX_IMAGE_DIMENSION)
        } else {
            image.get_processed_image_with_height(pdf, MAX_IMAGE_DIMENSION)
        };
        let Ok(decoded) = decoded else {
            return Ok(());
        };
        let mut png = Cursor::new(Vec::new());
        if decoded.write_to(&mut png, image::ImageFormat::Png).is_ok() {
            images.bytes += png.get_ref().len();
            if images.entries.len() >= MAX_IMAGES || images.bytes > MAX_IMAGE_BYTES {
                return Err(CoreError::InvalidRequest(
                    "The selected pages have too many images to convert at once. Select fewer pages.".into(),
                ));
            }
            positioned.push(Positioned {
                rect,
                block: Block::Image(images.entries.len()),
            });
            images.entries.push(Image {
                png: png.into_inner(),
                pixel_width: decoded.width(),
                pixel_height: decoded.height(),
                width_pt: rect.w,
            });
        }
    } else if let Some(form) = object.as_x_object_form_object() {
        if depth < 16 {
            if let Ok(matrix) = form.matrix() {
                let transform = matrix.multiply(parent);
                for child in form.iter() {
                    collect_images(pdf, &child, frame, transform, depth + 1, images, positioned)?;
                }
            }
        }
    }
    Ok(())
}

fn asset_name(index: usize) -> String {
    format!("image-{}.png", index + 1)
}

fn asset_reference(index: usize) -> String {
    format!("{ASSET_PREFIX}/{}", asset_name(index))
}

fn write_markdown(dest: &Path, mut markdown: String, images: &[Image]) -> CoreResult<()> {
    if images.is_empty() || !markdown.contains(ASSET_PREFIX) {
        crate::save::write_atomic(dest, markdown.as_bytes(), false)?;
        return Ok(());
    }
    let paths: HashMap<_, _> = (0..images.len())
        .map(|index| (asset_reference(index), index))
        .collect();
    let mut parser = Parser::new_ext(&markdown, Options::ENABLE_TABLES).into_offset_iter();
    let mut replacements = BTreeMap::new();
    let mut referenced = HashSet::new();
    // Ignore ordinary strings and code containing the internal names. Reference-style
    // links share one definition, so replacing that definition once updates every use.
    while let Some((event, range)) = parser.next() {
        let Event::Start(Tag::Image {
            link_type,
            dest_url,
            id,
            ..
        }) = event
        else {
            continue;
        };
        let Some(&index) = paths.get(dest_url.as_ref()) else {
            continue;
        };
        let destination_span = if link_type == LinkType::Inline {
            let Some(start) = markdown[range.clone()].rfind("](") else {
                continue;
            };
            (range.start + start + 2)..range.end
        } else {
            let Some(definition) = parser.reference_definitions().get(&id) else {
                continue;
            };
            let Some(start) = markdown[definition.span.clone()].find("]:") else {
                continue;
            };
            (definition.span.start + start + 2)..definition.span.end
        };
        let destination = &markdown[destination_span.clone()];
        let leading = destination.len() - destination.trim_start().len();
        let unwrapped = destination.trim_start();
        let angled = usize::from(unwrapped.starts_with('<'));
        if unwrapped[angled..].starts_with(dest_url.as_ref()) {
            let start = destination_span.start + leading + angled;
            replacements.insert(start, (start + dest_url.len(), index));
            referenced.insert(index);
        }
    }
    if referenced.is_empty() {
        crate::save::write_atomic(dest, markdown.as_bytes(), false)?;
        return Ok(());
    }
    let error = |err: std::io::Error| CoreError::Io(format!("{}: {err}", dest.display()));
    // A fresh directory keeps earlier exports usable. A failed Markdown write removes this
    // directory and its new image files through the TempDir guard.
    let directory = tempfile::Builder::new()
        .prefix("pdf-editor-assets-")
        .tempdir_in(
            dest.parent()
                .filter(|path| !path.as_os_str().is_empty())
                .unwrap_or(Path::new(".")),
        )
        .map_err(error)?;
    for index in referenced {
        let mut file = fs::File::create(directory.path().join(asset_name(index))).map_err(error)?;
        file.write_all(&images[index].png).map_err(error)?;
        file.sync_all().map_err(error)?;
    }
    let folder = directory
        .path()
        .file_name()
        .expect("temporary folder name")
        .to_string_lossy();
    for (start, (end, index)) in replacements.into_iter().rev() {
        markdown.replace_range(start..end, &format!("{folder}/{}", asset_name(index)));
    }
    crate::save::write_atomic(dest, markdown.as_bytes(), false)?;
    let _ = directory.keep();
    Ok(())
}

impl Document {
    fn markdown(&self) -> String {
        let mut markdown = String::new();
        let mut previous_list = None;
        for block in &self.blocks {
            match block {
                Block::Paragraphs(paragraphs) => {
                    for paragraph in paragraphs {
                        let list = match paragraph.kind {
                            ParaKind::Bullet => Some(false),
                            ParaKind::Ordered { .. } => Some(true),
                            _ => None,
                        };
                        if !markdown.is_empty() && (list.is_none() || list != previous_list) {
                            markdown.push('\n');
                        }
                        match paragraph.kind {
                            ParaKind::Heading { level } => {
                                markdown.push_str(&"#".repeat(level as usize));
                                markdown.push(' ');
                            }
                            ParaKind::Bullet => markdown.push_str("- "),
                            ParaKind::Ordered { number } => {
                                markdown.push_str(&format!("{number}. "))
                            }
                            ParaKind::Plain => {}
                        }
                        markdown.push_str(&markdown_runs(&paragraph.runs));
                        markdown.push('\n');
                        previous_list = list;
                    }
                }
                Block::Table(rows) => {
                    if !markdown.is_empty() {
                        markdown.push('\n');
                    }
                    previous_list = None;
                    for (index, row) in rows.iter().enumerate() {
                        markdown.push('|');
                        for cell in row {
                            let value = cell
                                .iter()
                                .map(|p| markdown_runs(&p.runs))
                                .collect::<Vec<_>>()
                                .join("<br>");
                            markdown.push_str(&format!(" {value} |"));
                        }
                        markdown.push('\n');
                        if index == 0 {
                            markdown.push('|');
                            markdown.push_str(&" --- |".repeat(row.len()));
                            markdown.push('\n');
                        }
                    }
                }
                Block::Image(index) => {
                    if !markdown.is_empty() {
                        markdown.push('\n');
                    }
                    previous_list = None;
                    markdown.push_str(&format!(
                        "![Image {}]({})\n",
                        index + 1,
                        asset_reference(*index)
                    ));
                }
            }
        }
        markdown
    }
}

fn markdown_runs(runs: &[Run]) -> String {
    let mut markdown = String::new();
    for run in runs {
        let leading = run.text.len() - run.text.trim_start().len();
        let core = run.text.trim();
        if core.is_empty() {
            markdown.extend(run.text.chars().map(plain_space));
            continue;
        }
        let marker = match (run.style.bold, run.style.italic) {
            (true, true) => "***",
            (true, false) => "**",
            (false, true) => "*",
            (false, false) => "",
        };
        markdown.extend(run.text[..leading].chars().map(plain_space));
        markdown.push_str(marker);
        for ch in core.chars().map(plain_space) {
            if matches!(
                ch,
                '\\' | '`'
                    | '*'
                    | '_'
                    | '{'
                    | '}'
                    | '['
                    | ']'
                    | '<'
                    | '>'
                    | '#'
                    | '+'
                    | '-'
                    | '!'
                    | '|'
                    | '~'
                    | '&'
            ) {
                markdown.push('\\');
            }
            markdown.push(ch);
        }
        markdown.push_str(marker);
        markdown.extend(run.text[leading + core.len()..].chars().map(plain_space));
    }
    markdown
}

fn plain_space(ch: char) -> char {
    if matches!(ch, '\n' | '\r' | '\t') {
        ' '
    } else {
        ch
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::ocr::{OcrLine, OcrQuad};

    #[test]
    fn scan_markdown_puts_headings_in_cells_and_keeps_blank_rows() {
        let line = |text: &str, x: f32| OcrLine {
            text: text.into(),
            confidence: 1.0,
            quad: OcrQuad {
                top_left: [x, 0.22],
                top_right: [x + 0.15, 0.22],
                bottom_left: [x, 0.26],
                bottom_right: [x + 0.15, 0.26],
            },
            words: Vec::new(),
        };
        let document = Document {
            blocks: recognized_blocks(
                vec![line("Vorname", 0.6), line("Familienname", 0.2)],
                vec![scan_grid::Grid {
                    xs: vec![0.1, 0.5, 0.9],
                    ys: vec![0.2, 0.3, 0.4, 0.5],
                }],
            ),
            ..Document::default()
        };
        assert_eq!(
            document.markdown(),
            "| Familienname | Vorname |\n| --- | --- |\n|  |  |\n|  |  |\n"
        );
    }
}
