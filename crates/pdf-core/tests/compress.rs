mod common;

use std::fs;
use std::io::Write;

use pdf_core::{CoreError, DocId, DocWorker, RectPt, SourceOrigin, TileRequest};

const READ_ONLY: &str = "the compressed preview can't be edited";

fn page_count(bytes: &[u8]) -> usize {
    lopdf::Document::load_mem(bytes)
        .expect("parses")
        .get_pages()
        .len()
}

fn tile(doc: DocId) -> TileRequest {
    TileRequest {
        doc,
        page: 0,
        scale: 1.0,
        x: 0,
        y: 0,
        w: 64,
        h: 64,
    }
}

/// Opens `three_pages.pdf` from a temp copy and a preview of its current bytes.
fn source_and_preview(w: &DocWorker) -> (tempfile::TempDir, std::path::PathBuf, DocId, DocId) {
    let (dir, path) = common::copy_to_temp("three_pages.pdf", "src.pdf");
    let src = w.open(path.clone(), None).unwrap().id;
    let s = w.compress_source(src).unwrap();
    let preview = w.open_preview(src, s.revision, s.bytes).unwrap().id;
    (dir, path, src, preview)
}

fn assert_read_only<T: std::fmt::Debug>(what: &str, result: Result<T, CoreError>) {
    match result {
        Err(CoreError::InvalidRequest(m)) => {
            assert!(m == READ_ONLY, "{what}: unexpected message {m}")
        }
        other => panic!("{what}: expected the read-only refusal, got {other:?}"),
    }
}

#[test]
fn clean_file_source_is_file_bytes() {
    let (_dir, path) = common::copy_to_temp("three_pages.pdf", "clean.pdf");
    let w = common::worker();
    let d = w.open(path.clone(), None).unwrap().id;
    let s = w.compress_source(d).unwrap();
    assert_eq!(s.origin, SourceOrigin::File);
    assert_eq!(s.bytes, fs::read(&path).unwrap());
    assert_eq!(s.revision, 0);
    assert_eq!(s.page_count, 3);
    assert!(!s.encrypted);
    assert_eq!(s.password, None);
}

#[test]
fn dirty_source_is_serialized() {
    let (_dir, path) = common::copy_to_temp("three_pages.pdf", "dirty.pdf");
    let w = common::worker();
    let d = w.open(path.clone(), None).unwrap().id;
    w.rotate_pages(d, vec![0], 1).unwrap();
    let s = w.compress_source(d).unwrap();
    assert_eq!(s.origin, SourceOrigin::UnsavedEdits);
    assert_eq!(s.revision, 1);
    assert_ne!(s.bytes, fs::read(&path).unwrap());
    assert_eq!(page_count(&s.bytes), 3);
}

#[test]
fn undo_back_to_saved_state_uses_file_bytes() {
    let (_dir, path) = common::copy_to_temp("three_pages.pdf", "undo.pdf");
    let w = common::worker();
    let d = w.open(path.clone(), None).unwrap().id;
    w.rotate_pages(d, vec![0], 1).unwrap();
    w.undo(d).unwrap();
    let s = w.compress_source(d).unwrap();
    assert_eq!(s.origin, SourceOrigin::File);
    assert_eq!(s.revision, 2);
    assert_eq!(s.bytes, fs::read(&path).unwrap());
}

#[test]
fn new_document_source() {
    let w = common::worker();
    let d = w.new_document(200.0, 300.0, 2).unwrap().id;
    let s = w.compress_source(d).unwrap();
    assert_eq!(s.origin, SourceOrigin::NewDocument);
    assert_eq!(s.page_count, 2);
    assert_eq!(page_count(&s.bytes), 2);
}

#[test]
fn changed_on_disk_uses_serialized_bytes() {
    let (_dir, path) = common::copy_to_temp("three_pages.pdf", "changed.pdf");
    let w = common::worker();
    let d = w.open(path.clone(), None).unwrap().id;
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .write_all(b"\n%x")
        .unwrap();
    let s = w.compress_source(d).unwrap();
    assert_eq!(s.origin, SourceOrigin::ChangedOnDisk);
    assert_ne!(s.bytes, fs::read(&path).unwrap());
    assert_eq!(page_count(&s.bytes), 3);
}

#[test]
fn removed_file_uses_serialized_bytes() {
    let (_dir, path) = common::copy_to_temp("three_pages.pdf", "gone.pdf");
    let w = common::worker();
    let d = w.open(path.clone(), None).unwrap().id;
    fs::remove_file(&path).unwrap();
    let s = w.compress_source(d).unwrap();
    assert_eq!(s.origin, SourceOrigin::ChangedOnDisk);
    assert_eq!(page_count(&s.bytes), 3);
}

#[test]
fn save_refreshes_disk_stamp() {
    let (dir, path) = common::copy_to_temp("three_pages.pdf", "saved.pdf");
    let w = common::worker();
    let d = w.open(path, None).unwrap().id;
    w.rotate_pages(d, vec![1], 1).unwrap();
    let dest = dir.path().join("saved-as.pdf");
    w.save_as(d, dest.clone()).unwrap();
    let s = w.compress_source(d).unwrap();
    assert_eq!(s.origin, SourceOrigin::File);
    assert_eq!(s.bytes, fs::read(&dest).unwrap());
}

#[test]
fn preview_opens_and_is_read_only() {
    let w = common::worker();
    let (dir, _path, src, preview) = source_and_preview(&w);
    let info = w.info(preview).unwrap();
    assert_eq!(info.title, "Compressed preview");
    assert_eq!(info.pages, w.info(src).unwrap().pages);
    assert!(!info.dirty);
    assert!(w.render_tile(tile(preview)).is_ok());
    assert!(w.render_thumbnail(preview, 0, 64).is_ok());
    assert_eq!(w.search(preview, "beta".into()).unwrap().len(), 2);
    assert!(w.outline(preview).is_ok());

    let content = serde_json::json!({"type": "doc", "content": [{"type": "paragraph"}]});
    let rect = RectPt {
        x: 10.0,
        y: 10.0,
        w: 100.0,
        h: 40.0,
    };
    let other = common::fixture("three_pages.pdf");
    assert_read_only("delete_pages", w.delete_pages(preview, vec![0]));
    assert_read_only("rotate_pages", w.rotate_pages(preview, vec![0], 1));
    assert_read_only("move_pages", w.move_pages(preview, vec![0], 2));
    assert_read_only(
        "insert_blank_page",
        w.insert_blank_page(preview, 0, 200.0, 200.0),
    );
    assert_read_only(
        "insert_pages_from_file",
        w.insert_pages_from_file(preview, 0, other, None),
    );
    assert_read_only(
        "replace_text_show",
        w.replace_text_show(preview, 0, 0, "alpha".into(), "omega".into()),
    );
    assert_read_only(
        "replace_text_block",
        w.replace_text_block(preview, 0, 0, 0, "omega".into()),
    );
    assert_read_only(
        "edit_text_block",
        w.edit_text_block(preview, 0, 0, 0, content.clone()),
    );
    assert_read_only(
        "insert_text_block",
        w.insert_text_block(preview, 0, 0, rect, content.clone()),
    );
    assert_read_only(
        "preview_text_box",
        w.preview_text_box(preview, 0, 0, rect, content.clone()),
    );
    assert_read_only(
        "preview_text_layout",
        w.preview_text_layout(preview, 0, 0, 0, content),
    );
    assert_read_only("text_blocks", w.text_blocks(preview, 0));
    assert_read_only("save", w.save(preview));
    let dest = dir.path().join("as.pdf");
    assert_read_only("save_as", w.save_as(preview, dest.clone()));
    let extracted = dir.path().join("ex.pdf");
    assert_read_only(
        "extract_pages",
        w.extract_pages(preview, vec![0], extracted.clone()),
    );
    assert_read_only("undo", w.undo(preview));
    assert_read_only("redo", w.redo(preview));
    assert_read_only("set_undo_budget", w.set_undo_budget(preview, 1));
    assert_read_only("compress_source", w.compress_source(preview));
    assert_read_only(
        "open_preview of a preview",
        w.open_preview(
            preview,
            0,
            fs::read(common::fixture("three_pages.pdf")).unwrap(),
        ),
    );
    assert!(!dest.exists());
    assert!(!extracted.exists());

    // Nothing changed on either document.
    let after = w.info(preview).unwrap();
    assert_eq!(
        (after.revision, after.dirty, after.can_undo),
        (0, false, false)
    );
    assert_eq!(after.pages, info.pages);
    let source = w.info(src).unwrap();
    assert_eq!(
        (source.revision, source.dirty, source.can_undo),
        (0, false, false)
    );
    // The source stays editable.
    w.rotate_pages(src, vec![0], 1).unwrap();
}

#[test]
fn preview_with_wrong_page_count_is_refused() {
    let w = common::worker();
    let (_dir, path) = common::copy_to_temp("three_pages.pdf", "count.pdf");
    let src = w.open(path, None).unwrap().id;
    let one_page = compress::fixtures::text_pdf(1);
    assert!(matches!(
        w.open_preview(src, 0, one_page),
        Err(CoreError::InvalidPdf(m)) if m == "the compressed result could not be opened"
    ));
}

#[test]
fn preview_of_garbage_is_refused() {
    let w = common::worker();
    let (_dir, path) = common::copy_to_temp("three_pages.pdf", "garbage.pdf");
    let src = w.open(path, None).unwrap().id;
    assert!(matches!(
        w.open_preview(src, 0, b"not a pdf".to_vec()),
        Err(CoreError::InvalidPdf(m)) if m == "the compressed result could not be opened"
    ));
}

#[test]
fn preview_of_stale_revision_is_refused() {
    let w = common::worker();
    let (_dir, path) = common::copy_to_temp("three_pages.pdf", "stalepreview.pdf");
    let src = w.open(path, None).unwrap().id;
    let s = w.compress_source(src).unwrap();
    w.rotate_pages(src, vec![0], 1).unwrap();
    assert!(matches!(
        w.open_preview(src, s.revision, s.bytes),
        Err(CoreError::Stale)
    ));
}

#[test]
fn save_preview_writes_exact_bytes() {
    let w = common::worker();
    let (dir, path) = common::copy_to_temp("three_pages.pdf", "exact.pdf");
    let src = w.open(path.clone(), None).unwrap().id;
    w.rotate_pages(src, vec![2], 1).unwrap();
    let before_file = fs::read(&path).unwrap();
    let before = w.info(src).unwrap();
    let s = w.compress_source(src).unwrap();
    let bytes = s.bytes.clone();
    let preview = w.open_preview(src, s.revision, s.bytes).unwrap().id;

    let dest = dir.path().join("copy.pdf");
    let out = w.save_preview(preview, dest.clone()).unwrap();
    assert_eq!(out.path, dest);
    assert_eq!(out.backup, None);
    assert!(!out.encryption_dropped);
    assert_eq!(fs::read(&dest).unwrap(), bytes);
    assert_eq!(fs::read(&path).unwrap(), before_file);

    let after = w.info(src).unwrap();
    assert_eq!(
        (after.revision, after.dirty, after.can_undo, after.path),
        (before.revision, before.dirty, before.can_undo, before.path)
    );
    // The written copy is not any document's path.
    assert_eq!(w.info(preview).unwrap().path, None);
}

#[test]
fn save_preview_refuses_stale_revision() {
    let w = common::worker();
    let (dir, _path, src, preview) = source_and_preview(&w);
    w.rotate_pages(src, vec![0], 1).unwrap();
    let dest = dir.path().join("stale.pdf");
    assert!(matches!(
        w.save_preview(preview, dest.clone()),
        Err(CoreError::Stale)
    ));
    assert!(!dest.exists());
}

#[test]
fn save_preview_refuses_open_document_path() {
    let w = common::worker();
    let (_dir, path, _src, preview) = source_and_preview(&w);
    let before = fs::read(&path).unwrap();
    assert!(matches!(
        w.save_preview(preview, path.clone()),
        Err(CoreError::InvalidRequest(m)) if m.contains("can't replace an open document")
    ));
    assert_eq!(fs::read(&path).unwrap(), before);
}

#[test]
fn save_preview_needs_a_preview() {
    let w = common::worker();
    let (dir, _path, src, _preview) = source_and_preview(&w);
    let dest = dir.path().join("not-a-preview.pdf");
    assert!(matches!(
        w.save_preview(src, dest.clone()),
        Err(CoreError::InvalidRequest(_))
    ));
    assert!(!dest.exists());
}

#[test]
fn closing_the_source_closes_its_preview() {
    let w = common::worker();
    let (dir, _path, src, preview) = source_and_preview(&w);
    w.close(src).unwrap();
    assert!(matches!(w.info(preview), Err(CoreError::UnknownDoc(_))));
    assert!(matches!(
        w.save_preview(preview, dir.path().join("x.pdf")),
        Err(CoreError::UnknownDoc(_))
    ));
}

#[test]
fn closing_the_preview_keeps_the_source() {
    let w = common::worker();
    let (_dir, _path, src, preview) = source_and_preview(&w);
    w.close(preview).unwrap();
    assert_eq!(w.info(src).unwrap().pages.len(), 3);
}

#[test]
fn encrypted_source_password_is_passed() {
    let w = common::worker();
    let d = w
        .open(common::fixture("encrypted.pdf"), Some("secret".into()))
        .unwrap()
        .id;
    let s = w.compress_source(d).unwrap();
    assert_eq!(s.password.as_deref(), Some("secret"));
    assert!(s.encrypted);
    assert_eq!(s.origin, SourceOrigin::File);
    assert_eq!(s.bytes, fs::read(common::fixture("encrypted.pdf")).unwrap());
}

#[test]
fn encrypted_source_preview_reports_encryption_dropped() {
    let w = common::worker();
    let d = w.open(common::fixture("owner_only.pdf"), None).unwrap().id;
    let s = w.compress_source(d).unwrap();
    assert!(s.encrypted);
    assert_eq!(s.password, None);
    // An unencrypted stand-in with the same page count plays the compressed result.
    let pages = s.page_count;
    let stand_in = compress::fixtures::text_pdf(pages);
    let preview = w.open_preview(d, s.revision, stand_in).unwrap();
    assert!(!preview.encrypted);
    let dir = tempfile::TempDir::new().unwrap();
    let out = w
        .save_preview(preview.id, dir.path().join("copy.pdf"))
        .unwrap();
    assert!(out.encryption_dropped);
}

/// The file swapped for a FIFO after opening: the worker must not block reading it.
#[cfg(unix)]
#[test]
fn file_swapped_for_fifo_is_not_read() {
    let (_dir, path) = common::copy_to_temp("three_pages.pdf", "fifo.pdf");
    let w = common::worker();
    let d = w.open(path.clone(), None).unwrap().id;
    fs::remove_file(&path).unwrap();
    assert!(std::process::Command::new("mkfifo")
        .arg(&path)
        .status()
        .unwrap()
        .success());
    let (tx, rx) = std::sync::mpsc::channel();
    let w2 = w.clone();
    std::thread::spawn(move || {
        let _ = tx.send(w2.compress_source(d).map(|s| s.origin));
    });
    let origin = rx
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("compress_source blocked on a FIFO");
    assert_eq!(origin.unwrap(), SourceOrigin::ChangedOnDisk);
}

fn run_compress(w: &DocWorker, doc: DocId, target: pdf_core::Target) -> pdf_core::CompressPreview {
    w.compress(
        doc,
        target,
        &std::sync::atomic::AtomicBool::new(false),
        &|_| {},
    )
    .unwrap()
}

fn open_fixture(w: &DocWorker, bytes: Vec<u8>) -> (tempfile::TempDir, std::path::PathBuf, DocId) {
    let dir = tempfile::TempDir::new().unwrap();
    let path = dir.path().join("fixture.pdf");
    fs::write(&path, bytes).unwrap();
    let id = w.open(path.clone(), None).unwrap().id;
    (dir, path, id)
}

#[test]
fn photo_meets_percent_target() {
    let w = common::worker();
    let (_dir, _, id) = open_fixture(&w, compress::fixtures::photo_pdf(3, 3000));
    let result = run_compress(&w, id, pdf_core::Target::Percent(50));
    assert!(result.target_met && result.report.bytes_after <= result.target);
    assert_eq!(result.preview.pages.len(), 3);
}

#[test]
fn scan_meets_max_size() {
    let w = common::worker();
    let (_dir, path, id) = open_fixture(&w, compress::fixtures::scan_pdf(10, 300));
    let result = run_compress(
        &w,
        id,
        pdf_core::Target::MaxBytes(fs::metadata(path).unwrap().len() / 4),
    );
    assert!(result.target_met);
    assert_eq!(
        w.search(result.preview.id, "Scan page".into())
            .unwrap()
            .len(),
        10
    );
}

#[test]
fn mixed_keeps_text_searchable() {
    let w = common::worker();
    let (_dir, _, id) = open_fixture(&w, compress::fixtures::mixed_pdf());
    let result = run_compress(&w, id, pdf_core::Target::Percent(50));
    let original = w.search(id, "Quarterly".into()).unwrap();
    assert!(!original.is_empty());
    assert_eq!(
        w.search(result.preview.id, "Quarterly".into())
            .unwrap()
            .len(),
        original.len()
    );
}

#[test]
fn text_only_unreachable_target() {
    let w = common::worker();
    let (_dir, _, id) = open_fixture(&w, compress::fixtures::text_pdf(5));
    assert!(!run_compress(&w, id, pdf_core::Target::MaxBytes(1)).target_met);
}

#[test]
fn before_is_disk_size_and_compress_does_not_touch_source() {
    let w = common::worker();
    let (_dir, path, id) = open_fixture(&w, compress::fixtures::text_pdf(3));
    let bytes = fs::read(&path).unwrap();
    let before = w.info(id).unwrap();
    let result = run_compress(&w, id, pdf_core::Target::Percent(10));
    assert_eq!(result.report.bytes_before, bytes.len() as u64);
    assert_eq!(fs::read(path).unwrap(), bytes);
    let after = w.info(id).unwrap();
    assert_eq!(
        (after.revision, after.dirty, after.can_undo),
        (before.revision, before.dirty, before.can_undo)
    );
}

#[test]
fn rendering_is_not_blocked_during_compress() {
    let w = common::worker();
    let (_dir, _, id) = open_fixture(&w, compress::fixtures::text_pdf(3));
    let (_other_dir, _, other) = open_fixture(&w, compress::fixtures::text_pdf(1));
    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let release_rx = std::sync::Mutex::new(release_rx);
    let w = &w;
    std::thread::scope(|scope| {
        let compress = scope.spawn(|| {
            w.compress(
                id,
                pdf_core::Target::Percent(10),
                &std::sync::atomic::AtomicBool::new(false),
                &|p| {
                    if matches!(p, pdf_core::Progress::Lossless) {
                        started_tx.send(()).unwrap();
                        release_rx
                            .lock()
                            .unwrap()
                            .recv_timeout(std::time::Duration::from_secs(5))
                            .unwrap();
                    }
                },
            )
        });
        started_rx
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
        let (render_tx, render_rx) = std::sync::mpsc::channel();
        scope.spawn(move || render_tx.send(w.render_tile(tile(other))).unwrap());
        let rendered = render_rx.recv_timeout(std::time::Duration::from_secs(2));
        release_tx.send(()).unwrap();
        assert!(!rendered.unwrap().unwrap().is_empty());
        compress.join().unwrap().unwrap();
    });
}

#[test]
fn encrypted_source_round_trip() {
    let w = common::worker();
    for (name, password) in [("encrypted.pdf", Some("secret")), ("owner_only.pdf", None)] {
        let (dir, path) = common::copy_to_temp(name, "source.pdf");
        let id = w.open(path, password.map(str::to_owned)).unwrap().id;
        let result = run_compress(&w, id, pdf_core::Target::Percent(10));
        let dest = dir.path().join("copy.pdf");
        assert!(
            w.save_preview(result.preview.id, dest.clone())
                .unwrap()
                .encryption_dropped
        );
        assert!(w.open(dest, None).is_ok());
    }
}

#[test]
fn cancelled_compress_leaves_no_preview() {
    let w = common::worker();
    let (_dir, _, id) = open_fixture(&w, compress::fixtures::text_pdf(3));
    assert!(matches!(
        w.compress(
            id,
            pdf_core::Target::Percent(10),
            &std::sync::atomic::AtomicBool::new(true),
            &|_| {}
        ),
        Err(CoreError::Cancelled)
    ));
}

#[test]
fn save_preview_refuses_a_source_saved_without_a_revision_change() {
    let w = common::worker();
    let (dir, _, source, preview) = source_and_preview(&w);
    let revision = w.info(source).unwrap().revision;
    w.save(source).unwrap();
    assert_eq!(w.info(source).unwrap().revision, revision);
    let dest = dir.path().join("stale.pdf");
    assert!(matches!(
        w.save_preview(preview, dest.clone()),
        Err(CoreError::Stale)
    ));
    assert!(!dest.exists());
}

#[test]
fn save_preview_refuses_a_source_changed_on_disk_after_the_preview() {
    let w = common::worker();
    let (dir, path, _, preview) = source_and_preview(&w);
    fs::OpenOptions::new()
        .append(true)
        .open(path)
        .unwrap()
        .write_all(b"\n% changed")
        .unwrap();
    let dest = dir.path().join("stale.pdf");
    assert!(matches!(
        w.save_preview(preview, dest.clone()),
        Err(CoreError::Stale)
    ));
    assert!(!dest.exists());
}

#[test]
fn source_saved_while_compression_runs_refuses_the_old_result() {
    let w = common::worker();
    let (_dir, _, id) = open_fixture(&w, compress::fixtures::text_pdf(3));
    let result = w.compress(
        id,
        pdf_core::Target::Percent(10),
        &std::sync::atomic::AtomicBool::new(false),
        &|progress| {
            if matches!(progress, pdf_core::Progress::Lossless) {
                w.save(id).unwrap();
            }
        },
    );
    assert!(matches!(result, Err(CoreError::Stale)));
}

#[test]
fn smaller_copy_respects_the_byte_target_and_keeps_other_pages_searchable() {
    let worker = common::worker();
    let mut pdf = lopdf::Document::load_mem(&compress::fixtures::text_pdf(2)).unwrap();
    let first = pdf.get_pages()[&1];
    let id = pdf.get_page_contents(first)[0];
    let mut marks = pdf.get_page_content(first);
    marks.extend_from_slice(b"\nq 0 0 1 rg 140 320 100 140 re f Q\n");
    let page = pdf.get_dictionary_mut(first).unwrap();
    page.set(
        "CropBox",
        vec![90.into(), 170.into(), 540.into(), 710.into()],
    );
    page.set("Rotate", 90);
    let mut seed = 42u32;
    for _ in 0..50_000 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        let x = seed % 10000;
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        writeln!(
            marks,
            "{}.{} {}.{} m 0 0 l n",
            x / 100,
            x % 100,
            seed % 100,
            seed % 71
        )
        .unwrap();
    }
    let stream = pdf.get_object_mut(id).unwrap().as_stream_mut().unwrap();
    stream.set_plain_content(marks);
    stream.compress().unwrap();
    let mut bytes = Vec::new();
    pdf.save_to(&mut bytes).unwrap();
    let (_dir, _, source) = open_fixture(&worker, bytes);
    let result = worker
        .compress_smaller_copy(
            source,
            pdf_core::Target::MaxBytes(175_000),
            &std::sync::atomic::AtomicBool::new(false),
            &|_| {},
        )
        .unwrap();
    assert!(
        result.target_met,
        "before={} after={} pages={:?}",
        result.report.bytes_before, result.report.bytes_after, result.rasterized_pages
    );
    assert_eq!(result.rasterized_pages, [0]);
    assert_eq!(result.preview.pages.len(), 2);
    let source_thumb = worker.render_thumbnail(source, 0, 360).unwrap();
    let result_thumb = worker.render_thumbnail(result.preview.id, 0, 360).unwrap();
    let blue_mask = |png: &[u8]| {
        let rgb = image::load_from_memory(png).unwrap().into_rgb8();
        let mask = rgb
            .pixels()
            .map(|c| c[2] > 190 && c[0] < 60 && c[1] < 60)
            .collect::<Vec<_>>();
        (rgb.dimensions(), mask)
    };
    let (size, a) = blue_mask(&source_thumb);
    let (other_size, b) = blue_mask(&result_thumb);
    assert_eq!(size, other_size);
    let common_blue = a.iter().zip(b).filter(|(a, b)| **a && *b).count();
    let source_blue = a.into_iter().filter(|p| *p).count();
    assert!(source_blue > 1_000);
    assert!(
        common_blue * 100 > source_blue * 98,
        "rotated, cropped image moved or lost its blue patch"
    );
    let hits = worker
        .search(result.preview.id, "Quarterly".into())
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].page, 1);
}

#[test]
fn smaller_copy_respects_pre_cancel() {
    let worker = common::worker();
    let (_dir, _, source) = open_fixture(&worker, compress::fixtures::text_pdf(1));
    assert!(matches!(
        worker.compress_smaller_copy(
            source,
            pdf_core::Target::MaxBytes(1),
            &std::sync::atomic::AtomicBool::new(true),
            &|_| {},
        ),
        Err(CoreError::Cancelled)
    ));
}

#[test]
fn smaller_copy_reports_an_unreachable_target_without_failing() {
    let worker = common::worker();
    let (_dir, _, source) = open_fixture(&worker, compress::fixtures::text_pdf(2));
    let result = worker
        .compress_smaller_copy(
            source,
            pdf_core::Target::MaxBytes(1),
            &std::sync::atomic::AtomicBool::new(false),
            &|_| {},
        )
        .unwrap();
    assert!(!result.target_met);
    assert_eq!(result.preview.pages.len(), 2);
}

#[test]
fn smaller_copy_requires_a_maximum_size() {
    let worker = common::worker();
    let (_dir, _, source) = open_fixture(&worker, compress::fixtures::text_pdf(1));
    let result = worker.compress_smaller_copy(
        source,
        pdf_core::Target::Percent(50),
        &std::sync::atomic::AtomicBool::new(false),
        &|_| {},
    );
    assert!(matches!(result, Err(CoreError::InvalidRequest(_))));
}
