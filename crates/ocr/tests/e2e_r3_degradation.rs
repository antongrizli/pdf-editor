use ocr::{
    run_worker_if_requested, OcrError, OcrLine, OcrQuad, OcrWord, ProcessEngine, VisionEngine,
};

fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn f15_t1_ocr_error_display_and_traits_are_well_formed() {
    assert_send_sync::<VisionEngine>();
    assert_send_sync::<ProcessEngine>();
    assert_send_sync::<OcrLine>();
    assert_send_sync::<OcrError>();

    let encode_err = image::load_from_memory(b"not-a-valid-image").unwrap_err();
    let cases = [
        (OcrError::UnsupportedPlatform, "macOS"),
        (OcrError::NoSupportedLanguages, "supported"),
        (
            OcrError::InvalidImageSize {
                width: 0,
                height: 42,
            },
            "0 × 42",
        ),
        (OcrError::Encode(encode_err), "encode"),
        (
            OcrError::Vision("simulated backend failure".into()),
            "simulated backend failure",
        ),
    ];

    for (err, expected_substr) in cases {
        let display = err.to_string();
        assert!(
            display.contains(expected_substr),
            "Display '{display}' did not contain '{expected_substr}'"
        );
        let debug = format!("{err:?}");
        assert!(!debug.is_empty());
    }
}

#[test]
fn f15_t1_run_worker_if_requested_returns_false_without_worker_flag() {
    assert!(!run_worker_if_requested());
}

#[test]
fn f15_t1_ocr_line_serde_roundtrip_preserves_multilingual_words_and_quads() {
    let text = "Invoice № 0417 Рахунок 東京".to_owned();
    let w1_end = "Invoice".len();
    let w2_start = "Invoice № 0417 ".len();
    let w2_end = w2_start + "Рахунок".len();
    let w3_start = w2_end + 1;
    let w3_end = text.len();

    let quad = OcrQuad {
        top_left: [0.05, 0.10],
        top_right: [0.95, 0.11],
        bottom_left: [0.05, 0.22],
        bottom_right: [0.95, 0.23],
    };

    let line = OcrLine {
        text: text.clone(),
        confidence: 0.92,
        quad,
        words: vec![
            OcrWord {
                byte_range: 0..w1_end,
                quad,
            },
            OcrWord {
                byte_range: w2_start..w2_end,
                quad,
            },
            OcrWord {
                byte_range: w3_start..w3_end,
                quad,
            },
        ],
    };

    let json = serde_json::to_string(&line).expect("serialize OcrLine");
    let roundtrip: OcrLine = serde_json::from_str(&json).expect("deserialize OcrLine");
    assert_eq!(roundtrip, line);
    assert_eq!(
        &roundtrip.text[roundtrip.words[0].byte_range.clone()],
        "Invoice"
    );
    assert_eq!(
        &roundtrip.text[roundtrip.words[1].byte_range.clone()],
        "Рахунок"
    );
    assert_eq!(
        &roundtrip.text[roundtrip.words[2].byte_range.clone()],
        "東京"
    );
}

#[cfg(not(target_os = "macos"))]
#[test]
fn f15_t1_non_macos_process_engine_reports_unsupported_platform() {
    use image::RgbImage;
    use ocr::OcrEngine;

    let process = ProcessEngine::default();
    let vision = VisionEngine::default();
    let img = RgbImage::new(4, 4);

    assert!(matches!(
        process.supported_languages(),
        Err(OcrError::UnsupportedPlatform)
    ));
    assert!(matches!(
        vision.supported_languages(),
        Err(OcrError::UnsupportedPlatform)
    ));
    assert!(matches!(
        process.recognize(&img, &[]),
        Err(OcrError::UnsupportedPlatform)
    ));
    assert!(matches!(
        vision.recognize(&img, &["en-US".into()]),
        Err(OcrError::UnsupportedPlatform)
    ));
    assert!(!run_worker_if_requested());
}

#[cfg(target_os = "macos")]
mod macos_tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, Instant};

    use image::RgbImage;
    use ocr::{OcrEngine, OcrError, ProcessEngine, VisionEngine};

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(prefix: &str) -> Self {
            let base = option_env!("CARGO_TARGET_TMPDIR")
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    std::env::current_exe()
                        .expect("current_exe")
                        .parent()
                        .expect("exe parent")
                        .to_path_buf()
                });
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = base.join(format!("{prefix}_{}_{}", std::process::id(), id));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp dir");
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).expect("write script");
        let mut perms = fs::metadata(&path).expect("metadata").permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&path, perms).expect("chmod 0755");
        path
    }

    #[test]
    fn f15_t1_validate_boundary_valid_image_sizes_reach_worker_spawn() {
        let dir = TempDir::new("e2e_r3_valid_bounds");
        let missing = dir.path().join("missing_worker");
        let engine = ProcessEngine::with_program(missing);

        for (w, h) in [(1, 1), (8192, 1), (1, 8192), (2500, 4000)] {
            let img = RgbImage::new(w, h);
            let err = engine.recognize(&img, &[]).unwrap_err();
            assert!(
                matches!(&err, OcrError::Vision(msg) if msg.contains("could not start")),
                "expected spawn failure for valid size {w}x{h}, got: {err:?}"
            );
        }
    }

    #[test]
    fn f15_t1_supported_languages_does_not_panic() {
        let vision_res = VisionEngine.supported_languages();
        if let Ok(langs) = &vision_res {
            assert!(langs.iter().all(|l| !l.trim().is_empty()));
        }

        let dir = TempDir::new("e2e_r3_langs");
        let proc_engine = ProcessEngine::with_program(dir.path().join("nonexistent_worker"));
        let proc_res = proc_engine.supported_languages();
        match (vision_res, proc_res) {
            (Ok(v), Ok(p)) => assert_eq!(v, p),
            (Err(_), Err(_)) | (Ok(_), Err(_)) | (Err(_), Ok(_)) => {}
        }
    }

    #[test]
    fn f15_t2_missing_worker_binary_returns_vision_error_without_panic() {
        let dir = TempDir::new("e2e_r3_missing");
        let engine = ProcessEngine::with_program(dir.path().join("missing_ocr_worker"));
        let err = engine.recognize(&RgbImage::new(8, 8), &[]).unwrap_err();
        assert!(
            matches!(&err, OcrError::Vision(msg) if msg.contains("could not start")),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn f15_t2_non_executable_worker_file_returns_vision_error() {
        let dir = TempDir::new("e2e_r3_nonexec");
        let path = dir.path().join("not_executable_worker");
        fs::write(&path, "#!/bin/sh\nexit 0\n").expect("write file");
        let mut perms = fs::metadata(&path).expect("metadata").permissions();
        perms.set_mode(0o644);
        fs::set_permissions(&path, perms).expect("chmod 0644");

        let engine = ProcessEngine::with_program(path);
        let err = engine.recognize(&RgbImage::new(8, 8), &[]).unwrap_err();
        assert!(
            matches!(&err, OcrError::Vision(msg) if msg.contains("could not start")),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn f15_t2_nonzero_exit_worker_returns_stopped_error() {
        let dir = TempDir::new("e2e_r3_nonzero");
        for code in [1, 42] {
            let script = write_script(
                dir.path(),
                &format!("exit_{code}.sh"),
                &format!("exit {code}"),
            );
            let engine = ProcessEngine::with_program(script);
            let err = engine.recognize(&RgbImage::new(8, 8), &[]).unwrap_err();
            assert!(
                matches!(&err, OcrError::Vision(msg) if msg.contains("stopped unexpectedly")),
                "exit {code}: unexpected error: {err:?}"
            );
        }
    }

    #[test]
    fn f15_t2_empty_stdout_exit_zero_returns_stopped_error() {
        let dir = TempDir::new("e2e_r3_empty_stdout");
        let script = write_script(dir.path(), "empty_zero.sh", "exit 0");
        let engine = ProcessEngine::with_program(script);
        let err = engine.recognize(&RgbImage::new(8, 8), &[]).unwrap_err();
        assert!(
            matches!(&err, OcrError::Vision(msg) if msg.contains("stopped unexpectedly")),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn f15_t2_malformed_json_stdout_returns_stopped_error() {
        let dir = TempDir::new("e2e_r3_malformed_json");
        let script = write_script(dir.path(), "malformed_json.sh", "printf '{not valid json'");
        let engine = ProcessEngine::with_program(script);
        let err = engine.recognize(&RgbImage::new(8, 8), &[]).unwrap_err();
        assert!(
            matches!(&err, OcrError::Vision(msg) if msg.contains("stopped unexpectedly")),
            "unexpected error: {err:?}"
        );
    }

    #[test]
    fn f15_t2_truncated_frame_and_non_utf8_stdout_return_stopped_error() {
        let dir = TempDir::new("e2e_r3_bad_stdout");
        let truncated = write_script(
            dir.path(),
            "truncated_frame.sh",
            r#"printf 'OCR1\144\0\0\0{"Lines":'"#,
        );
        let non_utf8 = write_script(
            dir.path(),
            "non_utf8.sh",
            r#"printf '\377\376\375\200\377\376\375\200'"#,
        );

        for (label, path) in [("truncated", truncated), ("non_utf8", non_utf8)] {
            let engine = ProcessEngine::with_program(path);
            let err = engine.recognize(&RgbImage::new(8, 8), &[]).unwrap_err();
            assert!(
                matches!(&err, OcrError::Vision(msg) if msg.contains("stopped unexpectedly")),
                "{label}: unexpected error: {err:?}"
            );
        }
    }

    #[test]
    fn f15_t2_noisy_and_non_utf8_stderr_does_not_deadlock_or_panic() {
        let dir = TempDir::new("e2e_r3_noisy_stderr");
        let script = write_script(
            dir.path(),
            "noisy_stderr.sh",
            r#"chunk=$(printf '\377\376\375\200\377\376\375\200\377\376\375\200\377\376\375\200')
line="$chunk$chunk$chunk$chunk$chunk$chunk$chunk$chunk"
i=0
while [ "$i" -lt 512 ]; do
    printf '%s' "$line" >&2
    i=$((i + 1))
done
exit 1"#,
        );

        let engine = ProcessEngine::with_program(script);
        let start = Instant::now();
        let err = engine.recognize(&RgbImage::new(8, 8), &[]).unwrap_err();
        let elapsed = start.elapsed();

        assert!(
            matches!(err, OcrError::Vision(_)),
            "unexpected error: {err:?}"
        );
        assert!(
            elapsed < Duration::from_secs(8),
            "noisy stderr took too long: {elapsed:?}"
        );
    }

    #[test]
    fn f15_t2_invalid_image_size_boundaries_short_circuit_before_spawn() {
        let dir = TempDir::new("e2e_r3_invalid_bounds");
        // If spawn were attempted, this script would create a marker file.
        let marker = dir.path().join("spawned.marker");
        let script = write_script(
            dir.path(),
            "should_not_spawn.sh",
            &format!("touch '{}'\nexit 1", marker.display()),
        );
        let engine = ProcessEngine::with_program(script);

        for (w, h) in [
            (0, 0),
            (0, 10),
            (10, 0),
            (8193, 1),
            (1, 8193),
            (2500, 4001),
            (4000, 2501),
        ] {
            let img = RgbImage::new(w, h);
            let err = engine.recognize(&img, &[]).unwrap_err();
            assert!(
                matches!(
                    err,
                    OcrError::InvalidImageSize {
                        width,
                        height
                    } if width == w && height == h
                ),
                "expected InvalidImageSize {{ width: {w}, height: {h} }}, got: {err:?}"
            );
        }
        assert!(
            !marker.exists(),
            "worker process should not have been spawned for invalid image sizes"
        );
    }

    #[test]
    fn f15_t2_no_supported_languages_returns_explicit_variant() {
        let err = VisionEngine
            .recognize(&RgbImage::new(1, 1), &["invalid-test-language".into()])
            .unwrap_err();
        assert!(
            matches!(err, OcrError::NoSupportedLanguages),
            "unexpected error: {err:?}"
        );
    }
}
