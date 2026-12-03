#![cfg(target_os = "macos")]

use std::path::PathBuf;

use ocr::{OcrEngine, OcrError, OcrOptions, OcrRecognitionLevel, ProcessEngine};

#[test]
fn ocr_worker_binary_handles_warm_unsupported_language_without_respawn() {
    let worker = PathBuf::from(env!("CARGO_BIN_EXE_ocr-worker"));
    let engine = ProcessEngine::with_program(worker);
    let image = image::RgbImage::new(4, 4);
    for _ in 0..2 {
        let err = engine
            .recognize(&image, &["invalid-test-language".into()])
            .unwrap_err();
        assert!(matches!(err, OcrError::NoSupportedLanguages), "{err}");
    }
}

#[test]
fn default_process_engine_resolves_ocr_worker_and_handles_options() {
    // Ensure Cargo builds `ocr-worker` in the target directory for `ProcessEngine::new()`.
    let _ = env!("CARGO_BIN_EXE_ocr-worker");
    let engine = ProcessEngine::new();
    let image = image::RgbImage::new(4, 4);
    for level in [OcrRecognitionLevel::Accurate, OcrRecognitionLevel::Fast] {
        let err = engine
            .recognize_with_options(
                &image,
                &["invalid-test-language".into()],
                &OcrOptions {
                    recognition_level: level,
                    max_dpi: Some(150),
                },
            )
            .unwrap_err();
        assert!(matches!(err, OcrError::NoSupportedLanguages), "{err}");
    }
}

#[test]
#[ignore = "runs Apple Vision across warm worker calls; first `cargo build -p ocr --example ocr_worker`"]
fn every_recognition_gets_a_working_process() {
    // `cargo test` builds the example next to the test binary's `deps` directory.
    let worker = std::env::current_exe()
        .unwrap()
        .parent()
        .and_then(|deps| deps.parent())
        .unwrap()
        .join("examples/ocr_worker");
    let engine = ProcessEngine::with_program(worker);
    let image = image::load_from_memory(include_bytes!("fixtures/mixed.png"))
        .unwrap()
        .into_rgb8();
    let languages = ["en-US", "ru-RU", "uk-UA"].map(str::to_owned);
    for attempt in 0..2 {
        let lines = engine
            .recognize(&image, &languages)
            .unwrap_or_else(|error| panic!("recognition {attempt} failed: {error}"));
        assert_eq!(lines.len(), 3, "recognition {attempt}: {lines:?}");
    }
}

#[test]
#[ignore = "runs Apple Vision through default ProcessEngine::new() (ocr-worker binary)"]
fn default_process_engine_warm_pool_preserves_accurate_parity_and_supports_fast() {
    let engine = ProcessEngine::new();
    let image = image::load_from_memory(include_bytes!("fixtures/mixed.png"))
        .unwrap()
        .into_rgb8();
    let languages = ["en-US", "ru-RU", "uk-UA"].map(str::to_owned);

    for attempt in 0..2 {
        let lines = engine
            .recognize(&image, &languages)
            .unwrap_or_else(|error| panic!("accurate call {attempt} failed: {error}"));
        assert_eq!(lines.len(), 3, "accurate call {attempt}: {lines:?}");
        let total_words: usize = lines.iter().map(|line| line.words.len()).sum();
        assert_eq!(total_words, 13, "accurate call {attempt}: {lines:?}");
        for expected in [
            ["Invoice number 0417", "Invoice number 0417"],
            ["Счёт за услуги № 0417", "Счёт за услуги Nº 0417"],
            ["Рахунок за послуги № 0417", "Рахунок за послуги Nº 0417"],
        ] {
            assert!(
                lines.iter().any(|l| expected.contains(&l.text.as_str())),
                "missing {:?} in {lines:?}",
                expected[0]
            );
        }
    }

    let fast_lines = engine
        .recognize_with_options(
            &image,
            &languages,
            &OcrOptions {
                recognition_level: OcrRecognitionLevel::Fast,
                max_dpi: None,
            },
        )
        .expect("fast call on warm worker");
    assert_eq!(fast_lines.len(), 3, "{fast_lines:?}");

    // Empty language list on the same warm worker must reset explicit languages & auto-detect.
    let auto_lines = engine
        .recognize(&image, &[])
        .expect("empty languages on warm worker");
    assert_eq!(auto_lines.len(), 3, "{auto_lines:?}");

    // Switching back to Accurate on the same warm worker must restore exact Cyrillic parity.
    let accurate_again = engine
        .recognize_with_options(
            &image,
            &languages,
            &OcrOptions {
                recognition_level: OcrRecognitionLevel::Accurate,
                max_dpi: None,
            },
        )
        .expect("accurate after fast/auto on warm worker");
    assert_eq!(accurate_again.len(), 3, "{accurate_again:?}");
    let total_words: usize = accurate_again.iter().map(|line| line.words.len()).sum();
    assert_eq!(total_words, 13, "{accurate_again:?}");
    assert!(
        accurate_again
            .iter()
            .any(|l| ["Счёт за услуги № 0417", "Счёт за услуги Nº 0417"].contains(&l.text.as_str())),
        "Accurate mode did not reset properly on warm worker: {accurate_again:?}"
    );
}
