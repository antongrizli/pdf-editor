mod common;

use std::fs;
use std::io::Read;

use pdf_core::{ConversionFormat, CoreError};

#[test]
fn recognized_scan_text_becomes_markdown_without_modifying_the_pdf() {
    use ocr::{OcrLine, OcrQuad};
    use pdf_core::OcrPageResult;

    let worker = common::worker();
    let doc = worker.new_document(612.0, 792.0, 1).unwrap();
    let line = |text: &str, y: f32| OcrLine {
        text: text.into(),
        confidence: 1.0,
        quad: OcrQuad {
            top_left: [0.1, y],
            top_right: [0.9, y],
            bottom_left: [0.1, y + 0.05],
            bottom_right: [0.9, y + 0.05],
        },
        words: Vec::new(),
    };
    let draft = worker
        .prepare_markdown_with_ocr(
            doc.id,
            doc.revision,
            vec![0],
            vec![OcrPageResult {
                page: 0,
                lines: vec![line("Straße", 0.4), line("Wohnungsgeberbestätigung", 0.1)],
            }],
        )
        .unwrap();
    assert_eq!(draft, "Wohnungsgeberbestätigung\n\nStraße\n");
    assert_eq!(worker.info(doc.id).unwrap().revision, doc.revision);
    assert!(worker.search(doc.id, "Straße".into()).unwrap().is_empty());
    worker.close(doc.id).unwrap();
}

#[test]
fn conversion_respects_selection_revision_and_edited_markdown() {
    let dir = tempfile::tempdir().unwrap();
    let source = common::text_lines_fixture(dir.path(), 0, None);
    let worker = common::worker();
    let doc = worker.open(source.clone(), None).unwrap();
    let preview = worker
        .prepare_markdown(doc.id, doc.revision, vec![0])
        .unwrap();
    assert!(preview.contains("Hello world"));
    assert!(preview.contains("Second line"));
    assert!(matches!(
        worker.prepare_markdown(doc.id, doc.revision + 1, vec![0]),
        Err(CoreError::Stale),
    ));
    assert!(worker
        .prepare_markdown(doc.id, doc.revision, vec![1])
        .is_err());

    let markdown = dir.path().join("edited.md");
    assert!(worker
        .export_conversion(
            doc.id,
            doc.revision + 1,
            vec![0],
            ConversionFormat::Markdown,
            markdown.clone(),
            Some("# Edited output\n".into()),
        )
        .is_err());
    assert!(!markdown.exists());
    worker
        .export_conversion(
            doc.id,
            doc.revision,
            vec![0],
            ConversionFormat::Markdown,
            markdown.clone(),
            Some("# Edited output\n".into()),
        )
        .unwrap();
    assert_eq!(fs::read_to_string(markdown).unwrap(), "# Edited output\n");

    let docx = dir.path().join("export.docx");
    worker
        .export_conversion(
            doc.id,
            doc.revision,
            vec![0],
            ConversionFormat::Docx,
            docx.clone(),
            None,
        )
        .unwrap();
    let mut output = zip::ZipArchive::new(fs::File::open(&docx).unwrap()).unwrap();
    assert!(output.by_name("[Content_Types].xml").is_ok());
    assert!(output.by_name("_rels/.rels").is_ok());
    let mut xml = String::new();
    output
        .by_name("word/document.xml")
        .unwrap()
        .read_to_string(&mut xml)
        .unwrap();
    assert!(xml.contains("Hello world"));
    assert!(xml.contains("Second line"));
    #[cfg(target_os = "macos")]
    {
        let output = std::process::Command::new("/usr/bin/textutil")
            .args(["-convert", "txt", "-stdout"])
            .arg(&docx)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.contains("Hello world"));
        assert!(text.contains("Second line"));
    }

    worker.close(doc.id).unwrap();
}

#[test]
fn links_extracted_images_in_markdown_and_embeds_them_in_docx() {
    let dir = tempfile::tempdir().unwrap();
    let worker = common::worker();
    let doc = worker.new_document(612.0, 792.0, 1).unwrap();
    let pixels = image::RgbImage::from_pixel(8, 8, image::Rgb([240, 10, 40]));
    let mut png = std::io::Cursor::new(Vec::new());
    pixels.write_to(&mut png, image::ImageFormat::Png).unwrap();
    let doc = worker
        .place_image(
            doc.id,
            0,
            doc.revision,
            pdf_core::RectPt {
                x: 72.0,
                y: 72.0,
                w: 80.0,
                h: 80.0,
            },
            png.into_inner(),
        )
        .unwrap()
        .info;
    let render_tile = || {
        worker
            .render_tile(pdf_core::TileRequest {
                doc: doc.id,
                page: 0,
                scale: 2.0,
                x: 100,
                y: 100,
                w: 256,
                h: 256,
            })
            .unwrap()
    };
    let before = render_tile();
    let preview = worker
        .prepare_markdown(doc.id, doc.revision, vec![0])
        .unwrap();
    assert!(preview.contains("![Image 1](pdf-editor-assets/image-1.png)"));
    assert!(
        render_tile() == before,
        "Markdown preview changed the source page pixels"
    );
    let literal = "`![Literal](pdf-editor-assets/image-1.png)`";
    let unrelated_link = "[Ordinary link](pdf-editor-assets/image-1.png)";
    let edited = format!("{literal}\n\n{unrelated_link}\n\n![Embedded][asset]\n\n[asset]: <pdf-editor-assets/image-1.png> \"Image title\"\n");
    let markdown_path = dir.path().join("export.md");
    worker
        .export_conversion(
            doc.id,
            doc.revision,
            vec![0],
            ConversionFormat::Markdown,
            markdown_path.clone(),
            Some(edited),
        )
        .unwrap();
    assert!(
        render_tile() == before,
        "Markdown export changed the source page pixels"
    );
    let markdown = fs::read_to_string(markdown_path).unwrap();
    assert!(markdown.contains(literal));
    assert!(markdown.contains(unrelated_link));
    let path = markdown
        .lines()
        .find_map(|line| line.strip_prefix("[asset]: <"))
        .unwrap()
        .split_once('>')
        .unwrap()
        .0;
    assert!(path.starts_with("pdf-editor-assets-"));
    let image = fs::read(dir.path().join(path)).unwrap();
    assert_eq!(image::load_from_memory(&image).unwrap().width(), 8);
    let docx_path = dir.path().join("export.docx");
    worker
        .export_conversion(
            doc.id,
            doc.revision,
            vec![0],
            ConversionFormat::Docx,
            docx_path.clone(),
            None,
        )
        .unwrap();
    assert!(
        render_tile() == before,
        "DOCX export changed the source page pixels"
    );
    let mut archive = zip::ZipArchive::new(fs::File::open(docx_path).unwrap()).unwrap();
    let mut image = Vec::new();
    archive
        .by_name("word/media/image-1.png")
        .unwrap()
        .read_to_end(&mut image)
        .unwrap();
    assert_eq!(image::load_from_memory(&image).unwrap().width(), 8);
    worker.close(doc.id).unwrap();
}

#[cfg(unix)]
#[test]
fn refuses_export_over_an_alias_to_the_open_pdf() {
    let dir = tempfile::tempdir().unwrap();
    let source = common::text_lines_fixture(dir.path(), 0, None);
    let worker = common::worker();
    let doc = worker.open(source.clone(), None).unwrap();
    let alias = dir.path().join("hardlink.md");
    fs::hard_link(&source, &alias).unwrap();
    let symlink = dir.path().join("symlink.md");
    std::os::unix::fs::symlink(&source, &symlink).unwrap();
    let original = fs::read(&source).unwrap();
    for dest in [alias, symlink] {
        let error = worker
            .export_conversion(
                doc.id,
                doc.revision,
                vec![0],
                ConversionFormat::Markdown,
                dest.clone(),
                None,
            )
            .unwrap_err();
        assert!(
            matches!(error, CoreError::InvalidRequest(reason) if reason.contains("open document"))
        );
        assert_eq!(fs::read(dest).unwrap(), original);
    }
    worker.close(doc.id).unwrap();
}
