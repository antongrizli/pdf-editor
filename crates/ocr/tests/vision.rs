#![cfg(target_os = "macos")]

use ocr::{
    probe_vision_availability, OcrEngine, OcrError, OcrOptions, OcrQuad, OcrRecognitionLevel,
    VisionEngine,
};

#[test]
fn vision_availability_reports_supported_on_macos_14_plus() {
    let avail = probe_vision_availability();
    assert!(avail.platform_supported);
    assert!(avail.os_supported);
    assert!(avail.compute_supported);
    assert!(avail.available, "{avail:?}");
    assert_eq!(VisionEngine.availability(), avail);
}

#[test]
#[ignore = "requires a host with English, Russian, and Ukrainian Vision models"]
fn recognizes_mixed_language_scan_on_worker() {
    let lines = std::thread::spawn(|| {
        let engine = VisionEngine;
        let supported = engine
            .supported_languages()
            .expect("query Vision revision 3");
        let languages = ["en-US", "ru-RU", "uk-UA"].map(str::to_owned);
        assert!(
            languages.iter().all(|lang| supported.contains(lang)),
            "Vision revision 3 languages on this host: {supported:?}"
        );
        let image = image::load_from_memory(include_bytes!("fixtures/mixed.png"))
            .expect("decode mixed-language fixture")
            .into_rgb8();
        engine
            .recognize(&image, &languages)
            .expect("recognize scan with Vision")
    })
    .join()
    .expect("OCR worker");

    assert_eq!(lines.len(), 3, "{lines:?}");
    for alternatives in [
        ["Invoice number 0417", "Invoice number 0417"],
        ["Счёт за услуги № 0417", "Счёт за услуги Nº 0417"],
        ["Рахунок за послуги № 0417", "Рахунок за послуги Nº 0417"],
    ] {
        let line = lines
            .iter()
            .find(|line| alternatives.contains(&line.text.as_str()))
            .unwrap_or_else(|| panic!("expected one of {alternatives:?}, got {lines:?}"));
        assert!((0.0..=1.0).contains(&line.confidence));
        assert_normalized(line.quad);
        assert_eq!(line.words.len(), alternatives[0].split_whitespace().count());
        let words: Vec<_> = line
            .words
            .iter()
            .map(|word| {
                assert_normalized(word.quad);
                &line.text[word.byte_range.clone()]
            })
            .collect();
        assert_eq!(words.join(" "), line.text);
    }

    // Opt-in Fast recognition level also succeeds cleanly on the same fixture.
    let image = image::load_from_memory(include_bytes!("fixtures/mixed.png"))
        .unwrap()
        .into_rgb8();
    let languages = ["en-US", "ru-RU", "uk-UA"].map(str::to_owned);
    let fast_lines = VisionEngine
        .recognize_with_options(
            &image,
            &languages,
            &OcrOptions {
                recognition_level: OcrRecognitionLevel::Fast,
                max_dpi: None,
            },
        )
        .expect("fast recognition");
    assert_eq!(fast_lines.len(), 3, "{fast_lines:?}");
}

#[test]
fn unsupported_requested_language_returns_explicit_error() {
    let img = image::RgbImage::new(1, 1);
    let result = VisionEngine.recognize(&img, &["invalid-test-language".into()]);
    assert!(matches!(result, Err(OcrError::NoSupportedLanguages)));

    let fast_result = VisionEngine.recognize_with_options(
        &img,
        &["invalid-test-language".into()],
        &OcrOptions {
            recognition_level: OcrRecognitionLevel::Fast,
            max_dpi: Some(150),
        },
    );
    assert!(matches!(fast_result, Err(OcrError::NoSupportedLanguages)));
}

fn assert_normalized(quad: OcrQuad) {
    for point in [
        quad.top_left,
        quad.top_right,
        quad.bottom_left,
        quad.bottom_right,
    ] {
        assert!(
            point
                .iter()
                .all(|coordinate| (0.0..=1.0).contains(coordinate)),
            "{quad:?}"
        );
    }
}
