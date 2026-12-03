use pdfium_render::prelude::*;

use crate::document::OpenDoc;
use crate::geometry::PageFrame;
use crate::{CoreError, CoreResult, RectPt};

use fonts::FontClass;

use super::commit::replacement_box;
use super::group::{group_blocks_ruled, Block, Rule, Rules, RunIn, COLUMN_GAP_EM};
use super::model::{ComplexReason, Run, RunStyle, TextBlock, TextTable};
use super::source_index::{self, index_page, shows_for_runs, PageSource, Unmapped};
use super::source_position::TextPosition;

const COVERED_FRACTION: f32 = 0.1;
const ANGLE_TOLERANCE_DEG: f32 = 0.5;
const MAX_FORM_DEPTH: usize = 16;
const EDITABLE_MIN_CONFIDENCE: f32 = 0.6;
/// How far (in ems of the block's show) an equal-text copy's pen origin may be from the
/// block's own origin, in x and in y, to count as an overprinted copy.
const DUPLICATE_OFFSET_EM: f32 = 0.25;
/// How much an overprinted copy's font size may differ from the block's show.
const DUPLICATE_SIZE_TOLERANCE_PT: f32 = 0.05;
/// Why a block flagged [`ComplexReason::DuplicatedText`] is refused by every edit path.
pub(super) const DUPLICATED_TEXT_REFUSAL: &str =
    "This text is drawn more than once at the same place, so it can't be edited in place.";

fn pdfium_error(error: PdfiumError) -> CoreError {
    CoreError::Pdfium(format!("{error:?}"))
}

fn detect_open_page(open: &mut OpenDoc, page_index: u32) -> CoreResult<Detection> {
    let count = open.doc.pages().len() as u32;
    if page_index >= count {
        return Err(CoreError::PageOutOfRange {
            page: page_index,
            count,
        });
    }
    // Without a readable source snapshot, text cannot be mapped to a stream instruction.
    let source = open
        .source()
        .and_then(|source| index_page(&source.doc, page_index))
        .ok();
    let page = open
        .doc
        .pages()
        .get(page_index as PdfPageIndex)
        .map_err(pdfium_error)?;
    detect(&page, page_index, open.revision, source.as_ref())
}

pub(crate) fn text_blocks(open: &mut OpenDoc, page_index: u32) -> CoreResult<Vec<TextBlock>> {
    Ok(detect_open_page(open, page_index)?.blocks)
}

/// The grids of text cells on one page. Their cell blocks are the page's ordinary blocks.
pub(crate) fn text_tables(open: &mut OpenDoc, page_index: u32) -> CoreResult<Vec<TextTable>> {
    let detection = detect_open_page(open, page_index)?;
    Ok(super::table::build_tables(
        page_index,
        open.revision,
        &detection.groups,
        &detection.blocks,
        &detection.rules,
        detection.page_width,
    ))
}

/// Read-only conversion needs geometry and formatting without indexing editable source shows.
pub(crate) fn conversion_blocks(
    page: &PdfPage,
    page_index: u32,
    revision: u64,
    starts_paragraph: impl Fn(&str) -> bool,
) -> CoreResult<(Vec<TextBlock>, Vec<TextTable>)> {
    let mut detection = detect(page, page_index, revision, None)?;
    let tables = super::table::build_tables(
        page_index,
        revision,
        &detection.groups,
        &detection.blocks,
        &detection.rules,
        detection.page_width,
    );
    for (block, group) in detection.blocks.iter_mut().zip(&detection.groups) {
        block.content = group.content_with_breaks(&detection.runs, &starts_paragraph);
    }
    Ok((detection.blocks, tables))
}

/// The blocks detected on one page, with the runs and groups they were built from.
pub(super) struct Detection {
    pub runs: Vec<RunIn>,
    pub groups: Vec<Block>,
    pub blocks: Vec<TextBlock>,
    rules: Rules,
    page_width: f32,
}

/// Detects the page's blocks. Without a `source` nothing is editable.
pub(super) fn detect(
    page: &PdfPage,
    page_index: u32,
    revision: u64,
    source: Option<&PageSource>,
) -> CoreResult<Detection> {
    let (mut runs, width, rules) = page_runs(page)?;
    let groups = group_blocks_ruled(&runs, &rules, width);
    let mut blocks: Vec<TextBlock> = groups
        .iter()
        .enumerate()
        .map(|(id, block)| {
            let (mut confidence, mut reasons) = block.score(&runs, &groups);
            if confidence >= EDITABLE_MIN_CONFIDENCE {
                let block_runs: Vec<_> = block.run_indices().map(|index| &runs[index]).collect();
                let mapped = source.map_or(Err(Unmapped::Unsupported), |source| {
                    shows_for_runs(source, &block_runs)
                });
                let mapped_ok = mapped.is_ok();
                let mut duplicated = false;
                match mapped {
                    Ok(shows) => {
                        if let Some(source) = source {
                            duplicated = has_overprinted_copy(source, &shows);
                            for (run, show) in block.run_indices().zip(shows) {
                                runs[run].run.style.underline =
                                    source.shows[show].editor_underline.is_some();
                            }
                        }
                    }
                    Err(Unmapped::Type3) => reasons.push(ComplexReason::Type3Font),
                    Err(_) => reasons.push(ComplexReason::SourceUnmapped),
                }
                if duplicated {
                    reasons.push(ComplexReason::DuplicatedText);
                }
                if !mapped_ok || duplicated {
                    // The writer cannot rewrite this block, so it is never offered for editing.
                    confidence = 0.0;
                }
            }
            TextBlock {
                id: id as u32,
                page: page_index,
                revision,
                rect: block.rect,
                confidence,
                editable: confidence >= EDITABLE_MIN_CONFIDENCE,
                reasons,
                content: block.content(&runs),
                line_height_pt: block.line_height(),
                replace_rect: None,
                scan_patch: None,
            }
        })
        .collect();
    // Offer a replacement box for unmapped blocks and ordinary invisible OCR text.
    let rects: Vec<RectPt> = blocks.iter().map(|block| block.rect).collect();
    let mut image_bounds = Vec::new();
    if blocks
        .iter()
        .any(|block| block.reasons.contains(&ComplexReason::InvisibleText))
    {
        let frame = PageFrame::of(page)?;
        image_bounds.extend(
            page.objects()
                .iter()
                .filter(|object| {
                    object.as_image_object().is_some() || object.as_x_object_form_object().is_some()
                })
                .filter_map(|object| {
                    object
                        .bounds()
                        .ok()
                        .map(|bounds| frame.to_displayed_rect(&bounds.to_rect()))
                }),
        );
    }
    for (index, block) in blocks.iter_mut().enumerate() {
        let ocr = matches!(
            block.reasons.as_slice(),
            [ComplexReason::InvisibleText] | [ComplexReason::InvisibleText, ComplexReason::Covered]
        );
        if source.is_none() || !(ocr || block.reasons == [ComplexReason::SourceUnmapped]) {
            continue;
        }
        let others: Vec<RectPt> = rects
            .iter()
            .enumerate()
            .filter_map(|(other, &rect)| (other != index).then_some(rect))
            .collect();
        if ocr && image_bounds.iter().any(|&image| covers(image, block.rect)) {
            let cover = block.rect;
            if others.iter().any(|other| {
                cover.x < other.x + other.w
                    && other.x < cover.x + cover.w
                    && cover.y < other.y + other.h
                    && other.y < cover.y + cover.h
            }) {
                continue;
            }
            block.scan_patch = Some(cover);
        }
        block.replace_rect = Some(replacement_box(
            block.rect,
            groups[index].line_count(),
            &others,
            width,
        ));
    }
    Ok(Detection {
        runs,
        groups,
        blocks,
        rules,
        page_width: width,
    })
}

/// True when the block's text is drawn more than once at its place: some show that is not
/// one of the block's own `shows` has, once normalised (NFC, whitespace collapsed), exactly the
/// non-blank text of one of the block's shows, the same font size (within
/// [`DUPLICATE_SIZE_TOLERANCE_PT`]) and a pen origin within [`DUPLICATE_OFFSET_EM`] of that
/// show's origin in both x and y. Overprinted and fake-bold text (the same line drawn again a
/// fraction of a point away) looks like this; PDFium merges such copies into one run, so only
/// one of them maps to the block and blanking it would leave the others visible under the new
/// text. The test is deliberately narrow: equal text, not a prefix or a fragment, at the same
/// size and next to one of the block's own origins, so repeated words elsewhere on the page and
/// the same word on an adjacent line (of any size) never trigger it. Copies split across
/// several shows, or offset by more than a quarter em, are not detected.
fn has_overprinted_copy(source: &PageSource, shows: &[usize]) -> bool {
    let own: Vec<(String, TextPosition)> = shows
        .iter()
        .filter_map(|&index| {
            let show = &source.shows[index];
            let text = source_index::normalised(&show.text);
            let position = show.position.filter(|_| !text.is_empty())?;
            Some((text, position))
        })
        .collect();
    if own.is_empty() {
        return false;
    }
    source.shows.iter().enumerate().any(|(index, show)| {
        let Some(other) = show.position else {
            return false;
        };
        if shows.contains(&index) {
            return false;
        }
        // Normalising is the costly part, so it waits until a copy sits close enough to matter.
        let mut text = None;
        own.iter().any(|(own_text, position)| {
            let reach = position.size.abs() * DUPLICATE_OFFSET_EM;
            (other.size.abs() - position.size.abs()).abs() <= DUPLICATE_SIZE_TOLERANCE_PT
                && (other.x - position.x).abs() <= reach
                && (other.y - position.y).abs() <= reach
                && *own_text == *text.get_or_insert_with(|| source_index::normalised(&show.text))
        })
    })
}

pub(super) struct RunEdit<'a> {
    pub before: RunIn,
    pub display: &'a str,
    pub expected: String,
    pub replacement: String,
    pub separator: &'static str,
}

pub(super) fn resolve_block<'a>(
    page: &PdfPage,
    block_id: u32,
    mut replacement: &'a str,
) -> CoreResult<Vec<RunEdit<'a>>> {
    let (runs, width, rules) = page_runs(page)?;
    let blocks = group_blocks_ruled(&runs, &rules, width);
    let block = blocks.get(block_id as usize).ok_or_else(|| {
        CoreError::InvalidRequest("The selected text block no longer exists".into())
    })?;
    let (confidence, _) = block.score(&runs, &blocks);
    if confidence < EDITABLE_MIN_CONFIDENCE {
        return Err(CoreError::InvalidRequest(
            "The selected block has a complex layout".into(),
        ));
    }
    if block
        .run_indices()
        .any(|index| !source_index::is_editable_text(&runs[index].run.text))
    {
        return Err(CoreError::InvalidRequest(
            "This block uses ligatures or combining marks that the editor cannot rewrite yet"
                .into(),
        ));
    }
    let slots = block.text_slots(&runs).ok_or_else(|| {
        CoreError::InvalidRequest("Cannot map a line break with a soft hyphen to the source".into())
    })?;
    let incompatible = || {
        CoreError::InvalidRequest(
            "The replacement must preserve each text run's length and the block's separators"
                .into(),
        )
    };
    let mut edits = Vec::with_capacity(slots.len());
    let page_text = page.text().map_err(pdfium_error)?;
    let page_chars = page_text.chars();
    for (index, separator) in slots {
        let before = &runs[index];
        let count = before.run.text.chars().count();
        let (offset, last) = replacement
            .char_indices()
            .nth(count - 1)
            .ok_or_else(incompatible)?;
        let (text, rest) = replacement.split_at(offset + last.len_utf8());
        replacement = rest.strip_prefix(separator).ok_or_else(incompatible)?;
        let (expected, replacement) = glyph_text(page, &page_text, &page_chars, before, text)?;
        edits.push(RunEdit {
            before: before.clone(),
            display: text,
            expected,
            replacement,
            separator,
        });
    }
    if !replacement.is_empty() {
        return Err(incompatible());
    }
    Ok(edits)
}

fn glyph_text(
    page: &PdfPage,
    page_text: &PdfPageText,
    page_chars: &PdfPageTextChars,
    run: &RunIn,
    edit: &str,
) -> CoreResult<(String, String)> {
    let visible = &run.run.text;
    if !visible.chars().any(char::is_whitespace) {
        return Ok((visible.clone(), edit.into()));
    }
    let error = || {
        CoreError::InvalidRequest(
            "Cannot map the visible spacing to the original PDF glyphs".into(),
        )
    };
    let object = page.objects().get(run.object_index).map_err(pdfium_error)?;
    let object = object.as_text_object().ok_or_else(error)?;
    let chars = page_text.chars_for_object(object).map_err(pdfium_error)?;
    let start = chars.first().map_err(|_| error())?.index();
    let mut owned = chars.iter().peekable();
    let mut original = String::new();
    let mut replacement = String::new();
    for (offset, (visible, next)) in visible.chars().zip(edit.chars()).enumerate() {
        let index = start + offset;
        let pdf_char = page_chars.get(index).map_err(|_| error())?;
        if pdf_char.unicode_char() != Some(visible) {
            return Err(error());
        }
        let belongs_to_run = owned
            .next_if(|pdf_char| pdf_char.index() == index)
            .is_some();
        if pdf_char.is_generated().map_err(pdfium_error)? {
            if visible != ' ' || next != visible {
                return Err(error());
            }
        } else if belongs_to_run {
            original.push(visible);
            replacement.push(next);
        } else {
            return Err(error());
        }
    }
    if owned.next().is_some() {
        return Err(error());
    }
    Ok((original, replacement))
}

pub(super) fn verify_replaced_block(
    page: &PdfPage,
    edits: &[RunEdit<'_>],
) -> CoreResult<Vec<RectPt>> {
    let error = || {
        CoreError::InvalidRequest(
            "The edited source did not produce the expected text at the selected block".into(),
        )
    };
    let (runs, width, rules) = page_runs(page)?;
    let page_text = page.text().map_err(pdfium_error)?;
    let page_chars = page_text.chars();
    let mut indices = Vec::with_capacity(edits.len());
    let mut bounds = Vec::with_capacity(edits.len());
    for edit in edits {
        let (index, run) = runs
            .iter()
            .enumerate()
            .find(|(_, run)| run.object_index == edit.before.object_index)
            .ok_or_else(error)?;
        if !run.reasons.is_empty()
            || !run.position.matches(edit.before.position)
            || run.run.style != edit.before.run.style
            || run.run.text != edit.display
            || glyph_text(page, &page_text, &page_chars, run, edit.display)?.0 != edit.replacement
        {
            return Err(error());
        }
        indices.push((index, edit.separator));
        bounds.push(run.rect);
    }
    if edits.len() > 1
        && !group_blocks_ruled(&runs, &rules, width)
            .iter()
            .any(|block| {
                block
                    .text_slots(&runs)
                    .is_some_and(|slots| slots == indices)
            })
    {
        return Err(error());
    }
    Ok(bounds)
}

/// The page's runs and its displayed width.
fn page_runs(page: &PdfPage) -> CoreResult<(Vec<RunIn>, f32, Rules)> {
    let frame = PageFrame::of(page)?;
    let page_text = page.text().map_err(pdfium_error)?;
    let mut runs = Vec::new();
    let mut cover = Vec::new();
    for (index, object) in page.objects().iter().enumerate() {
        let first = runs.len();
        collect(
            &object,
            &page_text,
            frame,
            PdfMatrix::IDENTITY,
            0,
            &mut runs,
        );
        if paint_can_cover(&object) {
            if let Ok(bounds) = object.bounds() {
                cover.push((index, frame.to_displayed_rect(&bounds.to_rect())));
            }
        }
        for run in &mut runs[first..] {
            // The ranges are stored separately so covers can be applied in a reverse pass.
            run.object_index = index;
        }
    }

    for run in &mut runs {
        if cover
            .iter()
            .any(|&(index, rect)| index > run.object_index && covers(rect, run.rect))
        {
            run.reasons.push(ComplexReason::Covered);
        }
    }

    Ok((runs, frame.displayed_width(), page_rules(page, frame)))
}

/// The most grid lines read from one page; more than this is not a table.
const MAX_RULES: usize = 20_000;
/// The most path segments read from one object.
const MAX_PATH_SEGMENTS: u32 = 512;
/// Shorter than this is not a grid line.
const MIN_RULE_PT: f32 = 3.0;
/// A line this far off the axis is not horizontal or vertical.
const AXIS_TOLERANCE_PT: f32 = 0.5;

/// The horizontal and vertical lines the page's paths draw: stroked lines, the edges of stroked
/// or filled rectangles (a thin filled rectangle is two close lines) and the sides of polygons.
fn page_rules(page: &PdfPage, frame: PageFrame) -> Rules {
    let mut rules = Vec::new();
    for object in page.objects().iter() {
        if rules.len() >= MAX_RULES {
            break;
        }
        let Some(path) = object.as_path_object() else {
            continue;
        };
        let Ok(matrix) = path.matrix() else {
            continue;
        };
        let segments = path.segments().transform(matrix);
        let count = segments.len();
        if count == 0 || count > MAX_PATH_SEGMENTS {
            continue;
        }
        let point = |segment: &PdfPathSegment| {
            let (x, y) = segment.point();
            frame.to_displayed_point(x.value, y.value)
        };
        let mut start = None;
        let mut current = None;
        let mut edge = |from: (f32, f32), to: (f32, f32)| {
            let (dx, dy) = ((to.0 - from.0).abs(), (to.1 - from.1).abs());
            if dx <= AXIS_TOLERANCE_PT && dy >= MIN_RULE_PT {
                rules.push(Rule {
                    horizontal: false,
                    at: (from.0 + to.0) / 2.0,
                    from: from.1.min(to.1),
                    to: from.1.max(to.1),
                });
            } else if dy <= AXIS_TOLERANCE_PT && dx >= MIN_RULE_PT {
                rules.push(Rule {
                    horizontal: true,
                    at: (from.1 + to.1) / 2.0,
                    from: from.0.min(to.0),
                    to: from.0.max(to.0),
                });
            }
        };
        for index in 0..count {
            let Ok(segment) = segments.get(index) else {
                continue;
            };
            match segment.segment_type() {
                PdfPathSegmentType::MoveTo => {
                    let at = point(&segment);
                    start = Some(at);
                    current = Some(at);
                }
                PdfPathSegmentType::LineTo => {
                    let to = point(&segment);
                    if let Some(from) = current {
                        edge(from, to);
                    }
                    current = Some(to);
                    if segment.is_close() {
                        if let Some(first) = start {
                            edge(to, first);
                            current = Some(first);
                        }
                    }
                }
                PdfPathSegmentType::BezierTo => current = Some(point(&segment)),
                PdfPathSegmentType::Unknown => {}
            }
        }
    }
    Rules::new(rules)
}

fn paint_can_cover(object: &PdfPageObject) -> bool {
    if let Some(path) = object.as_path_object() {
        return path
            .fill_mode()
            .is_ok_and(|mode| mode != PdfPathFillMode::None)
            && object.fill_color().is_ok_and(|color| color.alpha() != 0);
    }
    object.as_image_object().is_some()
        || object.as_shading_object().is_some()
        || object.as_x_object_form_object().is_some()
}

fn covers(cover: RectPt, target: RectPt) -> bool {
    let w = (cover.x + cover.w).min(target.x + target.w) - cover.x.max(target.x);
    let h = (cover.y + cover.h).min(target.y + target.h) - cover.y.max(target.y);
    w > 0.0 && h > 0.0 && w * h >= COVERED_FRACTION * target.w * target.h
}

fn collect(
    object: &PdfPageObject,
    page_text: &PdfPageText,
    frame: PageFrame,
    parent: PdfMatrix,
    depth: usize,
    runs: &mut Vec<RunIn>,
) {
    if let Some(text) = object.as_text_object() {
        if let Some(run) = extract_run(object, text, page_text, frame, parent, depth > 0) {
            runs.push(run);
        }
    } else if let Some(form) = object.as_x_object_form_object() {
        if depth < MAX_FORM_DEPTH {
            if let Ok(matrix) = form.matrix() {
                let transform = matrix.multiply(parent);
                for child in form.iter() {
                    collect(&child, page_text, frame, transform, depth + 1, runs);
                }
            }
        }
    }
}

fn extract_run(
    object: &PdfPageObject,
    text: &PdfPageTextObject,
    page_text: &PdfPageText,
    frame: PageFrame,
    parent: PdfMatrix,
    nested: bool,
) -> Option<RunIn> {
    let content = page_text.for_object(text);
    if content.trim().is_empty() {
        return None;
    }

    let matrix = text.matrix().ok()?.multiply(parent);
    let bounds = object.bounds().ok()?.to_rect();
    let rect = displayed_bounds(frame, &bounds, parent);
    let (x, baseline) = frame.to_displayed_point(matrix.e(), matrix.f());
    let (next_x, next_y) =
        frame.to_displayed_point(matrix.e() + matrix.a(), matrix.f() + matrix.b());
    let angle = (next_y - baseline).atan2(next_x - x).to_degrees();
    let axis_product = matrix.a().hypot(matrix.b()) * matrix.c().hypot(matrix.d());
    let dot = matrix.a() * matrix.c() + matrix.b() * matrix.d();
    let size = text.unscaled_font_size().value * matrix.c().hypot(matrix.d());
    if ![rect.x, rect.y, rect.w, rect.h, baseline, size, angle]
        .iter()
        .all(|v| v.is_finite())
        || size <= 0.0
        || rect.w <= 0.0
        || rect.h <= 0.0
    {
        return None;
    }

    let mut reasons = Vec::new();
    if nested {
        reasons.push(ComplexReason::InFormXObject);
    }
    if angle.abs() > ANGLE_TOLERANCE_DEG {
        reasons.push(ComplexReason::Rotated);
    }
    if axis_product == 0.0
        || matrix.determinant() <= 0.0
        || (dot / axis_product).abs() > ANGLE_TOLERANCE_DEG.to_radians().sin()
    {
        reasons.push(ComplexReason::Skewed);
    }
    // Until clipping contours are classified, an explicit path is treated conservatively.
    if object.get_clip_path().is_some_and(|clip| !clip.is_empty()) {
        reasons.push(ComplexReason::Clipped);
    }
    let color = object.fill_color().unwrap_or(PdfColor::BLACK);
    let mode = text.render_mode();
    let invisible = mode == PdfPageTextRenderMode::Invisible || color.alpha() == 0;
    if invisible {
        reasons.push(ComplexReason::InvisibleText);
    } else if mode != PdfPageTextRenderMode::FilledUnstroked || color.alpha() != 255 {
        reasons.push(ComplexReason::NonFillRender);
    }

    if has_column_gap(text, page_text, frame, size) {
        reasons.push(ComplexReason::ColumnGaps);
    }

    let font = text.font();
    let name = font.name();
    let family = font.family();
    // PDFium reports a substitute's family (e.g. Arial for Helvetica) for fonts it does not
    // embed, so those keep the family named by /BaseFont.
    let family = if font.is_embedded().unwrap_or(false) && !family.is_empty() {
        strip_subset_prefix(&family).to_owned()
    } else if !name.is_empty() {
        fonts::parse_base_font(&name).family
    } else {
        family
    };
    let class = if font.is_fixed_pitch() {
        FontClass::Mono
    } else if font.is_serif() {
        FontClass::Serif
    } else {
        fonts::classify(&family)
    };
    let css_family = fonts::css_stack(&family, class);
    let name = name.to_ascii_lowercase();
    let bold = matches!(
        font.weight(),
        Ok(PdfFontWeight::Weight700Bold | PdfFontWeight::Weight800 | PdfFontWeight::Weight900)
    ) || font.is_bold_reenforced()
        || name.contains("bold");
    let italic = font.is_italic() || name.contains("italic") || name.contains("oblique");

    Some(RunIn {
        object_index: 0,
        position: TextPosition {
            x: matrix.e(),
            y: matrix.f(),
            size,
        },
        run: Run {
            text: content,
            style: RunStyle {
                family,
                css_family,
                size_pt: size,
                bold,
                italic,
                underline: false,
                color: if invisible {
                    "#000000".into()
                } else {
                    format!("#{}", color.to_hex().to_ascii_lowercase())
                },
            },
        },
        rect,
        baseline,
        reasons,
    })
}

/// True when two consecutive visible characters of one text object on the same baseline are
/// further apart than a column gap, as when a PDF lays out columns with runs of spaces.
fn has_column_gap(
    text: &PdfPageTextObject,
    page_text: &PdfPageText,
    frame: PageFrame,
    size: f32,
) -> bool {
    let Ok(chars) = page_text.chars_for_object(text) else {
        return false;
    };
    let mut previous: Option<(RectPt, f32)> = None;
    for pdf_char in chars.iter() {
        if pdf_char.unicode_char().is_none_or(char::is_whitespace)
            || pdf_char.is_generated().unwrap_or(true)
        {
            continue;
        }
        let (Ok(bounds), Ok((x, y))) = (pdf_char.loose_bounds(), pdf_char.origin()) else {
            continue;
        };
        let rect = frame.to_displayed_rect(&bounds);
        let (_, baseline) = frame.to_displayed_point(x.value, y.value);
        if let Some((prior, prior_baseline)) = previous {
            let gap = rect.x - (prior.x + prior.w);
            if (baseline - prior_baseline).abs() <= 0.1 * size && gap > COLUMN_GAP_EM * size {
                return true;
            }
        }
        previous = Some((rect, baseline));
    }
    false
}

pub(super) fn displayed_bounds(frame: PageFrame, rect: &PdfRect, parent: PdfMatrix) -> RectPt {
    let mut x0 = f32::INFINITY;
    let mut y0 = f32::INFINITY;
    let mut x1 = f32::NEG_INFINITY;
    let mut y1 = f32::NEG_INFINITY;
    for x in [rect.left(), rect.right()] {
        for y in [rect.bottom(), rect.top()] {
            let (x, y) = parent.apply_to_points(x, y);
            let (x, y) = frame.to_displayed_point(x.value, y.value);
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    RectPt {
        x: x0,
        y: y0,
        w: x1 - x0,
        h: y1 - y0,
    }
}

fn strip_subset_prefix(name: &str) -> &str {
    if let Some((prefix, family)) = name.split_once('+') {
        if prefix.len() == 6 && prefix.bytes().all(|byte| byte.is_ascii_uppercase()) {
            return family;
        }
    }
    name
}
