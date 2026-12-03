mod common;

use common::worker;
use pdf_core::CoreError;

#[test]
fn rebuild_new_document_uses_source_size_and_keeps_markdown_text_searchable() {
    let w = worker();
    let source = w.new_document(450.0, 550.0, 1).unwrap();
    let markdown = "# Café heading\n\nA **bold** sentence.\n\n1. A list item\n\n| First | Second |\n| --- | --- |\n| Table value<br>Next line | Two |\n\n`#panic(\"unexpected\")`\n\n![Offline image](https://example.invalid/asset.png)\n\n<iframe src=\"file:///etc/passwd\"></iframe>";
    let rebuilt = w
        .rebuild_markdown(source.id, source.revision, vec![0], markdown.into(), false)
        .unwrap();

    assert_ne!(source.id, rebuilt.id);
    assert!(rebuilt.path.is_none() && rebuilt.dirty);
    assert_eq!(rebuilt.pages.len(), 1);
    assert!((rebuilt.pages[0].width_pt - 450.0).abs() < 0.01);
    assert!((rebuilt.pages[0].height_pt - 550.0).abs() < 0.01);
    for text in [
        "Café heading",
        "bold",
        "A list item",
        "Table value",
        "Next line",
        "#panic",
        "Offline image",
    ] {
        assert!(
            !w.search(rebuilt.id, text.into()).unwrap().is_empty(),
            "{text}"
        );
    }
    assert!(w.search(rebuilt.id, "<br>".into()).unwrap().is_empty());
    assert_eq!(w.info(source.id).unwrap().revision, source.revision);
    w.close(rebuilt.id).unwrap();
    w.close(source.id).unwrap();
}

#[test]
fn rebuild_replaces_selected_pages_and_undo_restores_them() {
    let w = worker();
    let source = w.new_document(450.0, 550.0, 3).unwrap();
    let rebuilt = w
        .rebuild_markdown(
            source.id,
            source.revision,
            vec![2, 0],
            "# Rebuilt".into(),
            true,
        )
        .unwrap();

    assert_eq!(rebuilt.id, source.id);
    assert_eq!(rebuilt.pages.len(), 2);
    assert_eq!(rebuilt.revision, source.revision + 1);
    assert!(rebuilt.can_undo);
    let hits = w.search(source.id, "Rebuilt".into()).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].page, 0);

    assert!(matches!(
        w.rebuild_markdown(source.id, source.revision, vec![0], "Stale".into(), true),
        Err(CoreError::Stale)
    ));
    assert_eq!(w.undo(source.id).unwrap().pages.len(), 3);
    assert!(w.search(source.id, "Rebuilt".into()).unwrap().is_empty());
    assert_eq!(w.redo(source.id).unwrap().pages.len(), 2);
    w.close(source.id).unwrap();
}

#[test]
fn rebuild_refuses_unsupported_glyphs_without_replacing_the_source() {
    let w = worker();
    let source = w.new_document(450.0, 550.0, 1).unwrap();
    let error = w
        .rebuild_markdown(source.id, source.revision, vec![0], "日本語".into(), true)
        .unwrap_err();
    assert!(matches!(error, CoreError::InvalidRequest(message) if message.contains("U+65E5")));
    let unchanged = w.info(source.id).unwrap();
    assert_eq!(unchanged.revision, source.revision);
    assert!(!unchanged.can_undo);
    w.close(source.id).unwrap();
}

#[test]
fn rebuild_flows_across_pages_with_the_displayed_source_orientation() {
    let w = worker();
    let source = w.new_document(200.0, 290.0, 1).unwrap();
    let source = w.rotate_pages(source.id, vec![0], 1).unwrap();
    let markdown = format!(
        "{}\n\nLast readable sentence",
        "One paragraph of text.\n\n".repeat(120)
    );
    let rebuilt = w
        .rebuild_markdown(source.id, source.revision, vec![0], markdown, false)
        .unwrap();

    assert!(rebuilt.pages.len() > 3);
    assert!(rebuilt.pages.iter().all(|page| {
        (page.width_pt - 290.0).abs() < 0.01 && (page.height_pt - 200.0).abs() < 0.01
    }));
    let hits = w
        .search(rebuilt.id, "Last readable sentence".into())
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].page as usize, rebuilt.pages.len() - 1);
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("reflowed.pdf");
    w.save_as(rebuilt.id, path.clone()).unwrap();
    let reopened = w.open(path, None).unwrap();
    assert_eq!(reopened.pages.len(), rebuilt.pages.len());
    assert_eq!(
        w.search(reopened.id, "Last readable sentence".into())
            .unwrap()
            .len(),
        1
    );
    w.close(reopened.id).unwrap();
    w.close(rebuilt.id).unwrap();
    w.close(source.id).unwrap();
}

#[test]
fn rebuild_reuses_source_images_without_loading_arbitrary_references() {
    let w = worker();
    let source = w.new_document(450.0, 550.0, 1).unwrap();
    let pixels = image::RgbImage::from_pixel(8, 8, image::Rgb([240, 10, 40]));
    let mut png = std::io::Cursor::new(Vec::new());
    pixels.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let source = w
        .place_image(
            source.id,
            0,
            source.revision,
            pdf_core::RectPt {
                x: 72.0,
                y: 72.0,
                w: 100.0,
                h: 100.0,
            },
            png.into_inner(),
        )
        .unwrap()
        .info;
    let mut markdown = w
        .prepare_markdown(source.id, source.revision, vec![0])
        .unwrap();
    assert!(markdown.contains("pdf-editor-assets/image-1.png"));
    markdown.push_str("\n\n![Unexpected file](file:///etc/passwd)\n\n![Unexpected network](https://example.invalid/file.png)");
    let rebuilt = w
        .rebuild_markdown(source.id, source.revision, vec![0], markdown, false)
        .unwrap();

    let images = w
        .list_page_objects(rebuilt.id, 0, rebuilt.revision)
        .unwrap()
        .into_iter()
        .filter(|object| object.kind == pdf_core::PageObjectKind::Image)
        .count();
    assert_eq!(images, 1);
    for alt_text in ["Unexpected file", "Unexpected network"] {
        assert_eq!(w.search(rebuilt.id, alt_text.into()).unwrap().len(), 1);
    }
    w.close(rebuilt.id).unwrap();
    w.close(source.id).unwrap();
}
