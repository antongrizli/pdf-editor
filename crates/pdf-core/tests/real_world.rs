mod common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use common::worker;
use pdf_core::{BlockContent, CoreError, DocInfo, DocWorker, ParaKind, RectPt, Run, TileRequest};
use serde_json::{json, Value};

#[derive(Default)]
struct Report {
    blocks: usize,
    editable: usize,
    swap_ok: usize,
    append_ok: usize,
    refusals: BTreeMap<String, usize>,
}

impl Report {
    fn refused(&mut self, reason: impl Into<String>) {
        *self.refusals.entry(reason.into()).or_default() += 1;
    }
}

fn run_nodes(run: &Run) -> Vec<Value> {
    let style = &run.style;
    let mut marks = vec![json!({"type": "textStyle", "attrs": {
        "fontFamily": style.css_family,
        "fontSize": format!("{}pt", style.size_pt),
        "color": style.color,
        "bold": style.bold,
        "italic": style.italic
    }})];
    if style.underline {
        marks.push(json!({"type": "underline"}));
    }
    let mut nodes = Vec::new();
    for (index, line) in run.text.split('\n').enumerate() {
        if index > 0 {
            nodes.push(json!({"type": "hardBreak", "marks": marks}));
        }
        if !line.is_empty() {
            nodes.push(json!({"type": "text", "text": line, "marks": marks}));
        }
    }
    nodes
}

fn editor_doc(content: &BlockContent) -> Value {
    let paragraphs: Vec<_> = content
        .paragraphs
        .iter()
        .map(|paragraph| {
            let nodes: Vec<_> = paragraph.runs.iter().flat_map(run_nodes).collect();
            let plain = json!({
                "type": "paragraph", "attrs": {"textAlign": paragraph.align}, "content": nodes
            });
            let items = json!([{"type": "listItem", "content": [plain]}]);
            match paragraph.kind {
                ParaKind::Plain => plain,
                ParaKind::Heading { level } => {
                    let mut heading = plain;
                    heading["type"] = json!("heading");
                    heading["attrs"]["level"] = json!(level);
                    heading
                }
                ParaKind::Bullet => json!({"type": "bulletList", "content": items}),
                ParaKind::Ordered { number } => {
                    json!({"type": "orderedList", "attrs": {"start": number}, "content": items})
                }
            }
        })
        .collect();
    json!({"type": "doc", "content": paragraphs})
}

fn swap_letters(content: &mut BlockContent) -> bool {
    for run in content.paragraphs.iter_mut().flat_map(|p| &mut p.runs) {
        let mut previous = None;
        for (offset, letter) in run.text.char_indices() {
            if let Some((start, first)) = previous {
                if letter.is_alphabetic() && letter != first {
                    let end = offset + letter.len_utf8();
                    run.text
                        .replace_range(start..end, &format!("{letter}{first}"));
                    return true;
                }
            }
            previous = letter.is_alphabetic().then_some((offset, letter));
        }
    }
    false
}

fn history(info: &DocInfo) -> (u64, bool, bool, bool) {
    (info.revision, info.dirty, info.can_undo, info.can_redo)
}

fn exercise(worker: &DocWorker, path: &Path, report: &mut Report, unexpected: &mut Vec<String>) {
    let mut doc = match worker.open(path.to_owned(), None) {
        Ok(doc) => doc,
        Err(error @ (CoreError::InvalidPdf(_) | CoreError::PasswordRequired)) => {
            report.refused(error.to_string());
            return;
        }
        Err(error) => {
            unexpected.push(format!("{}: {error}", path.display()));
            return;
        }
    };
    let blocks = match worker.text_blocks(doc.id, 0) {
        Ok(blocks) => blocks,
        Err(CoreError::PageOutOfRange { .. }) => Vec::new(),
        Err(error) => {
            unexpected.push(format!("{} text_blocks: {error}", path.display()));
            worker.close(doc.id).unwrap();
            return;
        }
    };
    report.blocks = blocks.len();
    for block in blocks.into_iter().filter(|block| block.editable) {
        report.editable += 1;
        let mut swapped = block.content.clone();
        let can_swap = swap_letters(&mut swapped);
        let mut appended = block.content.clone();
        let last_run = appended
            .paragraphs
            .iter_mut()
            .rev()
            .find_map(|p| p.runs.last_mut())
            .expect("editable text block must have a run");
        last_run.text.push_str(" edited");
        for (variant, content) in [("swap", swapped), ("append", appended)] {
            if variant == "swap" && !can_swap {
                report.refused("no adjacent distinct letter pair");
                continue;
            }
            match worker.edit_text_block(doc.id, 0, block.id, doc.revision, editor_doc(&content)) {
                Ok(outcome) => {
                    assert_eq!(outcome.info.revision, doc.revision + 1);
                    if variant == "swap" {
                        report.swap_ok += 1;
                    } else {
                        report.append_ok += 1;
                    }
                    doc = worker.undo(doc.id).unwrap();
                }
                Err(error) => {
                    let after = worker.info(doc.id).unwrap();
                    assert_eq!(
                        history(&after),
                        history(&doc),
                        "{} block {} {variant} changed history after {error}",
                        path.display(),
                        block.id
                    );
                    if !matches!(
                        error,
                        CoreError::InvalidRequest(_) | CoreError::TextReadBack
                    ) {
                        unexpected.push(format!(
                            "{} block {} {variant}: {error}",
                            path.display(),
                            block.id
                        ));
                    }
                    report.refused(error.to_string());
                }
            }
        }
    }
    worker.close(doc.id).unwrap();
}

#[test]
#[ignore = "set PDF_EDITOR_SAMPLES to a directory of sample PDFs"]
fn real_world_corpus() {
    let Some(dir) = std::env::var_os("PDF_EDITOR_SAMPLES") else {
        println!("PDF_EDITOR_SAMPLES is unset; skipped the real-world corpus.");
        return;
    };
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("read PDF_EDITOR_SAMPLES")
        .map(|entry| entry.expect("read corpus entry").path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        })
        .collect();
    paths.sort();
    assert!(
        !paths.is_empty(),
        "no sample PDFs in {}",
        Path::new(&dir).display()
    );

    let worker = worker();
    let mut unexpected = Vec::new();
    let mut total = Report::default();
    println!("| File | Blocks | Editable | Letter swaps | Appends | Refusals |");
    println!("|---|---:|---:|---:|---:|---|");
    for path in paths {
        let mut report = Report::default();
        exercise(&worker, &path, &mut report, &mut unexpected);
        let reasons: Vec<_> = report
            .refusals
            .iter()
            .map(|(reason, count)| format!("{count} × {}", reason.replace('|', "\\|")))
            .collect();
        println!(
            "| {} | {} | {} | {} | {} | {} |",
            path.file_name()
                .unwrap()
                .to_string_lossy()
                .replace('|', "\\|"),
            report.blocks,
            report.editable,
            report.swap_ok,
            report.append_ok,
            reasons.join(", ")
        );
        total.blocks += report.blocks;
        total.editable += report.editable;
        total.swap_ok += report.swap_ok;
        total.append_ok += report.append_ok;
        for (reason, count) in report.refusals {
            *total.refusals.entry(reason).or_default() += count;
        }
    }
    println!(
        "| **Total** | {} | {} | {} | {} | {} |",
        total.blocks,
        total.editable,
        total.swap_ok,
        total.append_ok,
        total.refusals.values().sum::<usize>()
    );
    assert!(
        unexpected.is_empty(),
        "unexpected corpus errors:\n{}",
        unexpected.join("\n")
    );
}

fn stamp_png() -> Vec<u8> {
    let image = image::RgbaImage::from_pixel(60, 24, image::Rgba([200, 0, 0, 255]));
    let mut out = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    out
}

fn render_first_page(worker: &DocWorker, doc: &DocInfo) -> Option<(image::RgbaImage, f32)> {
    const SCALE: f32 = 1.0;
    let size = doc.pages.first()?;
    let (w, h) = (
        (size.width_pt * SCALE).ceil(),
        (size.height_pt * SCALE).ceil(),
    );
    if w < 1.0 || h < 1.0 || w * h > 40_000_000.0 {
        return None;
    }
    let png = worker
        .render_tile(TileRequest {
            doc: doc.id,
            page: 0,
            scale: SCALE,
            x: 0,
            y: 0,
            w: w as u32,
            h: h as u32,
        })
        .ok()?;
    Some((image::load_from_memory(&png).ok()?.to_rgba8(), SCALE))
}

/// A stamp placed on page 1 of a real document changes no pixel outside its rectangle, and Undo
/// restores the page exactly.
#[test]
#[ignore = "set PDF_EDITOR_SAMPLES to a directory of sample PDFs"]
fn real_world_stamp_changes_only_its_rect() {
    let Some(dir) = std::env::var_os("PDF_EDITOR_SAMPLES") else {
        println!("PDF_EDITOR_SAMPLES is unset; skipped the real-world stamp check.");
        return;
    };
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("read PDF_EDITOR_SAMPLES")
        .map(|entry| entry.expect("read corpus entry").path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        })
        .collect();
    paths.sort();
    let worker = worker();
    let mut failures = Vec::new();
    let mut checked = 0;
    for path in paths {
        let Ok(info) = worker.open(path.clone(), None) else {
            continue;
        };
        let Some((before, scale)) = render_first_page(&worker, &info) else {
            worker.close(info.id).unwrap();
            continue;
        };
        let size = &info.pages[0];
        let rect = RectPt {
            x: size.width_pt * 0.3,
            y: size.height_pt * 0.3,
            w: size.width_pt * 0.25,
            h: size.width_pt * 0.25 * 0.4,
        };
        match worker.place_signature(info.id, 0, info.revision, rect, stamp_png()) {
            Ok(_) => {
                checked += 1;
                let (after, _) = render_first_page(&worker, &worker.info(info.id).unwrap())
                    .expect("page renders after the stamp");
                let margin = 2.0;
                let (x0, y0) = ((rect.x - margin) * scale, (rect.y - margin) * scale);
                let (x1, y1) = (
                    (rect.x + rect.w + margin) * scale,
                    (rect.y + rect.h + margin) * scale,
                );
                let outside_changed = before
                    .enumerate_pixels()
                    .filter(|(x, y, _)| {
                        let (x, y) = (*x as f32, *y as f32);
                        x < x0 || x >= x1 || y < y0 || y >= y1
                    })
                    .any(|(x, y, pixel)| after.get_pixel(x, y) != pixel);
                if outside_changed {
                    failures.push(format!(
                        "{}: pixels changed outside the stamp",
                        path.display()
                    ));
                }
                let undone = worker.undo(info.id).unwrap();
                let (restored, _) = render_first_page(&worker, &undone).unwrap();
                if restored != before {
                    failures.push(format!("{}: Undo did not restore the page", path.display()));
                }
            }
            Err(CoreError::InvalidRequest(_) | CoreError::Pdfium(_)) => {}
            Err(error) => failures.push(format!("{}: {error}", path.display())),
        }
        worker.close(info.id).unwrap();
    }
    println!("stamp checked on {checked} documents");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A highlight over the first text found on page 1 of a real document changes no pixel outside
/// its rectangles, and Undo restores the page exactly.
#[test]
#[ignore = "set PDF_EDITOR_SAMPLES to a directory of sample PDFs"]
fn real_world_markup_changes_only_its_rect() {
    let Some(dir) = std::env::var_os("PDF_EDITOR_SAMPLES") else {
        println!("PDF_EDITOR_SAMPLES is unset; skipped the real-world markup check.");
        return;
    };
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("read PDF_EDITOR_SAMPLES")
        .map(|entry| entry.expect("read corpus entry").path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        })
        .collect();
    paths.sort();
    let worker = worker();
    let mut failures = Vec::new();
    let mut checked = 0;
    for path in paths {
        let Ok(info) = worker.open(path.clone(), None) else {
            continue;
        };
        let Some((before, scale)) = render_first_page(&worker, &info) else {
            worker.close(info.id).unwrap();
            continue;
        };
        let target = worker
            .text_blocks(info.id, 0)
            .unwrap_or_default()
            .into_iter()
            .find(|block| block.rect.w > 10.0);
        let selection = target.and_then(|block| {
            let y = block.rect.y + block.rect.h / 2.0;
            worker
                .select_text(
                    info.id,
                    0,
                    (block.rect.x + 1.0, y),
                    (block.rect.x + block.rect.w - 1.0, y),
                )
                .ok()
        });
        let Some(selection) = selection.filter(|s| !s.rects.is_empty()) else {
            worker.close(info.id).unwrap();
            continue;
        };
        let spec = pdf_core::MarkupSpec {
            kind: pdf_core::MarkupKind::Highlight,
            color: [255, 235, 0],
            rects: selection.rects.clone(),
        };
        match worker.add_markup(info.id, 0, info.revision, spec) {
            Ok(_) => {
                checked += 1;
                let (after, _) = render_first_page(&worker, &worker.info(info.id).unwrap())
                    .expect("page renders after the markup");
                let margin = 3.0;
                let bounds = |r: &pdf_core::RectPt| {
                    (
                        (r.x - margin) * scale,
                        (r.y - margin) * scale,
                        (r.x + r.w + margin) * scale,
                        (r.y + r.h + margin) * scale,
                    )
                };
                let boxes: Vec<_> = selection.rects.iter().map(bounds).collect();
                let outside_changed = before.enumerate_pixels().any(|(x, y, pixel)| {
                    let (x, y) = (x as f32, y as f32);
                    let inside = boxes
                        .iter()
                        .any(|&(x0, y0, x1, y1)| x >= x0 && x < x1 && y >= y0 && y < y1);
                    !inside && after.get_pixel(x as u32, y as u32) != pixel
                });
                if outside_changed {
                    failures.push(format!(
                        "{}: pixels changed outside the markup",
                        path.display()
                    ));
                }
                let undone = worker.undo(info.id).unwrap();
                let (restored, _) = render_first_page(&worker, &undone).unwrap();
                if restored != before {
                    failures.push(format!("{}: Undo did not restore the page", path.display()));
                }
            }
            Err(CoreError::InvalidRequest(_) | CoreError::Pdfium(_)) => {}
            Err(error) => failures.push(format!("{}: {error}", path.display())),
        }
        worker.close(info.id).unwrap();
    }
    println!("markup checked on {checked} documents");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A note, a free-text box and an ink stroke on page 1 of a real document change no pixel outside
/// their own rectangles, and three Undos restore the page exactly.
#[test]
#[ignore = "set PDF_EDITOR_SAMPLES to a directory of sample PDFs"]
fn real_world_marks_change_only_their_rect() {
    let Some(dir) = std::env::var_os("PDF_EDITOR_SAMPLES") else {
        println!("PDF_EDITOR_SAMPLES is unset; skipped the real-world marks check.");
        return;
    };
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("read PDF_EDITOR_SAMPLES")
        .map(|entry| entry.expect("read corpus entry").path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        })
        .collect();
    paths.sort();
    let worker = worker();
    let mut failures = Vec::new();
    let mut checked = 0;
    for path in paths {
        let Ok(info) = worker.open(path.clone(), None) else {
            continue;
        };
        let size = info.pages.first().map(|p| (p.width_pt, p.height_pt));
        let Some((before, scale)) = render_first_page(&worker, &info) else {
            worker.close(info.id).unwrap();
            continue;
        };
        if !size.is_some_and(|(w, h)| w > 320.0 && h > 320.0) {
            worker.close(info.id).unwrap();
            continue;
        }
        let note_rect = pdf_core::RectPt {
            x: 50.0,
            y: 50.0,
            w: 20.0,
            h: 20.0,
        };
        let free_rect = pdf_core::RectPt {
            x: 100.0,
            y: 100.0,
            w: 150.0,
            h: 30.0,
        };
        let ink_rect = pdf_core::RectPt {
            x: 200.0,
            y: 200.0,
            w: 60.0,
            h: 30.0,
        };
        let added = (|| -> pdf_core::CoreResult<()> {
            let mut revision = info.revision;
            revision = worker
                .add_note(
                    info.id,
                    0,
                    revision,
                    pdf_core::NoteSpec {
                        point: (50.0, 50.0),
                        contents: "n".into(),
                        color: [255, 235, 0],
                    },
                )?
                .info
                .revision;
            revision = worker
                .add_free_text(
                    info.id,
                    0,
                    revision,
                    pdf_core::FreeTextSpec {
                        rect: free_rect,
                        contents: "Regression".into(),
                        color: [0, 0, 0],
                        font_size: 12.0,
                    },
                )?
                .info
                .revision;
            worker.add_ink(
                info.id,
                0,
                revision,
                pdf_core::InkSpec {
                    strokes: vec![vec![(200.0, 200.0), (260.0, 230.0)]],
                    color: [220, 0, 0],
                    width: 2.0,
                },
            )?;
            Ok(())
        })();
        match added {
            Ok(()) => {
                checked += 1;
                let (after, _) = render_first_page(&worker, &worker.info(info.id).unwrap())
                    .expect("page renders after the marks");
                let boxes: Vec<_> = [note_rect, free_rect, ink_rect]
                    .iter()
                    .map(|r| {
                        (
                            (r.x - 4.0) * scale,
                            (r.y - 4.0) * scale,
                            (r.x + r.w + 4.0) * scale,
                            (r.y + r.h + 4.0) * scale,
                        )
                    })
                    .collect();
                let outside_changed = before.enumerate_pixels().any(|(x, y, pixel)| {
                    let (xf, yf) = (x as f32, y as f32);
                    let inside = boxes
                        .iter()
                        .any(|&(x0, y0, x1, y1)| xf >= x0 && xf < x1 && yf >= y0 && yf < y1);
                    !inside && after.get_pixel(x, y) != pixel
                });
                if outside_changed {
                    failures.push(format!(
                        "{}: pixels changed outside the marks",
                        path.display()
                    ));
                }
                let mut restored = worker.info(info.id).unwrap();
                for _ in 0..3 {
                    restored = worker.undo(info.id).unwrap();
                }
                let (again, _) = render_first_page(&worker, &restored).unwrap();
                if again != before {
                    failures.push(format!(
                        "{}: three Undos did not restore the page",
                        path.display()
                    ));
                }
            }
            Err(CoreError::InvalidRequest(_) | CoreError::Pdfium(_)) => {}
            Err(error) => failures.push(format!("{}: {error}", path.display())),
        }
        worker.close(info.id).unwrap();
    }
    println!("marks checked on {checked} documents");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Filling the first text, checkbox and choice widget on page 1 of a real form changes no pixel
/// outside those widgets, and three Undos restore the page exactly.
#[test]
#[ignore = "set PDF_EDITOR_SAMPLES to a directory of sample PDFs"]
fn real_world_forms_change_only_their_widgets() {
    let Some(dir) = std::env::var_os("PDF_EDITOR_SAMPLES") else {
        println!("PDF_EDITOR_SAMPLES is unset; skipped the real-world forms check.");
        return;
    };
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("read PDF_EDITOR_SAMPLES")
        .map(|entry| entry.expect("read corpus entry").path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        })
        .collect();
    paths.sort();
    let worker = worker();
    let mut failures = Vec::new();
    let mut checked = 0;
    for path in paths {
        let Ok(info) = worker.open(path.clone(), None) else {
            continue;
        };
        let fields = worker
            .list_form_fields(info.id, 0, info.revision)
            .unwrap_or_default();
        let Some((before, scale)) = render_first_page(&worker, &info) else {
            worker.close(info.id).unwrap();
            continue;
        };
        let pick = |kind: pdf_core::FieldKind| {
            fields
                .iter()
                .find(|f| f.kind == kind && !f.read_only && f.rect.w >= 4.0 && f.rect.h >= 4.0)
        };
        let mut fills: Vec<(&pdf_core::FormFieldInfo, pdf_core::FieldValue)> = Vec::new();
        if let Some(f) = pick(pdf_core::FieldKind::Text) {
            fills.push((
                f,
                pdf_core::FieldValue::Text {
                    text: "Regression".into(),
                },
            ));
        }
        if let Some(f) = pick(pdf_core::FieldKind::Checkbox) {
            fills.push((f, pdf_core::FieldValue::Checked { on: true }));
        }
        if let Some(f) = pick(pdf_core::FieldKind::Combo).filter(|f| !f.options.is_empty()) {
            fills.push((
                f,
                pdf_core::FieldValue::Choice {
                    values: vec![f.options[0].export.clone()],
                },
            ));
        }
        if fills.is_empty() {
            worker.close(info.id).unwrap();
            continue;
        }
        let mut revision = info.revision;
        let mut applied = 0;
        let mut regions = Vec::new();
        for (field, value) in &fills {
            match worker.set_field_value(
                info.id,
                0,
                revision,
                pdf_core::FieldPatch {
                    field: field.field,
                    value: value.clone(),
                },
            ) {
                Ok(outcome) => {
                    revision = outcome.info.revision;
                    applied += 1;
                    regions.push(field.rect);
                }
                Err(CoreError::InvalidRequest(_) | CoreError::Pdfium(_)) => {}
                Err(error) => failures.push(format!("{}: {error}", path.display())),
            }
        }
        if applied > 0 {
            checked += 1;
            let (after, _) = render_first_page(&worker, &worker.info(info.id).unwrap())
                .expect("page renders after the fills");
            let boxes: Vec<_> = regions
                .iter()
                .map(|r| {
                    (
                        (r.x - 3.0) * scale,
                        (r.y - 3.0) * scale,
                        (r.x + r.w + 3.0) * scale,
                        (r.y + r.h + 3.0) * scale,
                    )
                })
                .collect();
            let outside_changed = before.enumerate_pixels().any(|(x, y, pixel)| {
                let (xf, yf) = (x as f32, y as f32);
                let inside = boxes
                    .iter()
                    .any(|&(x0, y0, x1, y1)| xf >= x0 && xf < x1 && yf >= y0 && yf < y1);
                !inside && after.get_pixel(x, y) != pixel
            });
            if outside_changed {
                failures.push(format!(
                    "{}: pixels changed outside the widgets",
                    path.display()
                ));
            }
            let mut restored = worker.info(info.id).unwrap();
            for _ in 0..applied {
                restored = worker.undo(info.id).unwrap();
            }
            let (again, _) = render_first_page(&worker, &restored).unwrap();
            if again != before {
                failures.push(format!("{}: Undo did not restore the page", path.display()));
            }
        }
        worker.close(info.id).unwrap();
    }
    println!("forms checked on {checked} documents");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// Placing an image on page 1 of a real document, moving it, replacing it and deleting it changes no
/// pixel outside the rectangles involved, and four Undos restore the page exactly.
#[test]
#[ignore = "set PDF_EDITOR_SAMPLES to a directory of sample PDFs"]
fn real_world_images_change_only_their_rect() {
    let Some(dir) = std::env::var_os("PDF_EDITOR_SAMPLES") else {
        println!("PDF_EDITOR_SAMPLES is unset; skipped the real-world images check.");
        return;
    };
    let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
        .expect("read PDF_EDITOR_SAMPLES")
        .map(|entry| entry.expect("read corpus entry").path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        })
        .collect();
    paths.sort();
    let png = |w: u32, h: u32, colour: [u8; 4]| {
        let image = image::RgbaImage::from_pixel(w, h, image::Rgba(colour));
        let mut out = Vec::new();
        image
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
            .unwrap();
        out
    };
    let worker = worker();
    let mut failures = Vec::new();
    let mut checked = 0;
    for path in paths {
        let Ok(info) = worker.open(path.clone(), None) else {
            continue;
        };
        let large = info
            .pages
            .first()
            .is_some_and(|p| p.width_pt > 400.0 && p.height_pt > 400.0);
        let Some((before, _)) = render_first_page(&worker, &info).filter(|_| large) else {
            worker.close(info.id).unwrap();
            continue;
        };
        let first = pdf_core::RectPt {
            x: 60.0,
            y: 60.0,
            w: 120.0,
            h: 60.0,
        };
        let second = pdf_core::RectPt {
            x: 220.0,
            y: 200.0,
            w: 120.0,
            h: 60.0,
        };
        let run = (|| -> pdf_core::CoreResult<()> {
            let mut revision = info.revision;
            revision = worker
                .place_image(info.id, 0, revision, first, png(40, 20, [200, 0, 0, 255]))?
                .info
                .revision;
            let id = worker.list_images(info.id, 0, revision)?.remove(0).id;
            revision = worker
                .revise_image(info.id, 0, revision, id.clone(), Some(second))?
                .info
                .revision;
            let replaced = worker.replace_image(
                info.id,
                0,
                revision,
                id.clone(),
                png(20, 20, [0, 120, 0, 255]),
            )?;
            worker.revise_image(info.id, 0, replaced.info.revision, id, None)?;
            Ok(())
        })();
        match run {
            Ok(()) => {
                checked += 1;
                let (after, _) = render_first_page(&worker, &worker.info(info.id).unwrap())
                    .expect("page renders after the edits");
                // The image was deleted again: the page is back to the original.
                if after != before {
                    failures.push(format!(
                        "{}: deleting the image did not restore the page",
                        path.display()
                    ));
                }
                let mut restored = worker.info(info.id).unwrap();
                for _ in 0..4 {
                    restored = worker.undo(info.id).unwrap();
                }
                let (again, _) = render_first_page(&worker, &restored).unwrap();
                if again != before {
                    failures.push(format!(
                        "{}: four Undos did not restore the page",
                        path.display()
                    ));
                }
            }
            Err(CoreError::InvalidRequest(_) | CoreError::Pdfium(_)) => {}
            Err(error) => failures.push(format!("{}: {error}", path.display())),
        }
        worker.close(info.id).unwrap();
    }
    println!("images checked on {checked} documents");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
