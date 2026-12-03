#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("vision_probe is macOS-only");
}

#[cfg(target_os = "macos")]
mod mac {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder, RgbImage};
    use objc2::rc::{autoreleasepool, Retained};
    use objc2::runtime::AnyObject;
    use objc2::{msg_send, AnyThread};
    use objc2_core_foundation::{CFData, CFRetained};
    use objc2_core_graphics::{
        kCGColorSpaceSRGB, CGBitmapInfo, CGColorRenderingIntent, CGColorSpace, CGDataProvider,
        CGImage, CGImageAlphaInfo,
    };
    use objc2_foundation::{
        NSArray, NSData, NSDictionary, NSError, NSObjectProtocol, NSRange, NSString,
    };
    use objc2_vision::{
        VNComputeStageMain, VNImageRequestHandler, VNRecognizeTextRequest,
        VNRecognizeTextRequestRevision3, VNRectangleObservation, VNRequest,
        VNRequestTextRecognitionLevel, VNSequenceRequestHandler,
    };
    use ocr::{OcrEngine, OcrLine, ProcessEngine};

    const MIXED_PNG: &[u8] = include_bytes!("../tests/fixtures/mixed.png");

    #[derive(Clone, Copy)]
    enum ComputeCfg {
        UsesCpuOnly(bool),
        MlCpu,
        MlGpu,
        MlAne,
        MlNil,
    }

    #[derive(Clone, Copy)]
    enum InputCfg {
        Png,
        Cg24DeviceRgb,
        Cg24Srgb,
        Cg32DeviceRgb,
        Cg32Srgb,
    }

    #[derive(Clone, Copy)]
    struct TrialConfig {
        name: &'static str,
        auto_detect: bool,
        langs: &'static [&'static str],
        compute: ComputeCfg,
        reuse_request: bool,
        sequence_handler: bool,
        fast: bool,
        input: InputCfg,
        calls: usize,
    }

    const TRIALS: &[TrialConfig] = &[
        // Axis 1: Auto language detection (Accurate, UsesCpuOnly(true), Recreate, PNG)
        TrialConfig {
            name: "lang_auto_true_empty",
            auto_detect: true,
            langs: &[],
            compute: ComputeCfg::UsesCpuOnly(true),
            reuse_request: false,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Png,
            calls: 5,
        },
        TrialConfig {
            name: "lang_auto_false_empty",
            auto_detect: false,
            langs: &[],
            compute: ComputeCfg::UsesCpuOnly(true),
            reuse_request: false,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Png,
            calls: 5,
        },
        TrialConfig {
            name: "lang_auto_true_3langs",
            auto_detect: true,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::UsesCpuOnly(true),
            reuse_request: false,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Png,
            calls: 5,
        },
        TrialConfig {
            name: "lang_auto_false_3langs",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::UsesCpuOnly(true),
            reuse_request: false,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Png,
            calls: 5,
        },
        TrialConfig {
            name: "lang_auto_false_en",
            auto_detect: false,
            langs: &["en-US"],
            compute: ComputeCfg::UsesCpuOnly(true),
            reuse_request: false,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Png,
            calls: 5,
        },
        // Axis 2: Compute device & request reuse vs recreate (auto_detect=false, 3langs, Accurate, CG32 sRGB)
        TrialConfig {
            name: "compute_cpu_only_true_recreate",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::UsesCpuOnly(true),
            reuse_request: false,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Cg32Srgb,
            calls: 5,
        },
        TrialConfig {
            name: "compute_cpu_only_true_reuse",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::UsesCpuOnly(true),
            reuse_request: true,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Cg32Srgb,
            calls: 5,
        },
        TrialConfig {
            name: "compute_cpu_only_false_recreate",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::UsesCpuOnly(false),
            reuse_request: false,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Cg32Srgb,
            calls: 5,
        },
        TrialConfig {
            name: "compute_cpu_only_false_reuse",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::UsesCpuOnly(false),
            reuse_request: true,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Cg32Srgb,
            calls: 5,
        },
        TrialConfig {
            name: "compute_ml_cpu_recreate",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::MlCpu,
            reuse_request: false,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Cg32Srgb,
            calls: 5,
        },
        TrialConfig {
            name: "compute_ml_cpu_reuse",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::MlCpu,
            reuse_request: true,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Cg32Srgb,
            calls: 5,
        },
        TrialConfig {
            name: "compute_ml_gpu_recreate",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::MlGpu,
            reuse_request: false,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Cg32Srgb,
            calls: 5,
        },
        TrialConfig {
            name: "compute_ml_gpu_reuse",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::MlGpu,
            reuse_request: true,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Cg32Srgb,
            calls: 5,
        },
        TrialConfig {
            name: "compute_ml_ane_recreate",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::MlAne,
            reuse_request: false,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Cg32Srgb,
            calls: 5,
        },
        TrialConfig {
            name: "compute_ml_ane_reuse",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::MlAne,
            reuse_request: true,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Cg32Srgb,
            calls: 5,
        },
        TrialConfig {
            name: "compute_ml_nil_recreate",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::MlNil,
            reuse_request: false,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Cg32Srgb,
            calls: 5,
        },
        TrialConfig {
            name: "compute_ml_nil_reuse",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::MlNil,
            reuse_request: true,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Cg32Srgb,
            calls: 5,
        },
        // Axis 2b: VNSequenceRequestHandler vs VNImageRequestHandler
        TrialConfig {
            name: "seq_handler_cpu_false_recreate",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::UsesCpuOnly(false),
            reuse_request: false,
            sequence_handler: true,
            fast: false,
            input: InputCfg::Cg24Srgb,
            calls: 5,
        },
        TrialConfig {
            name: "seq_handler_cpu_false_reuse",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::UsesCpuOnly(false),
            reuse_request: true,
            sequence_handler: true,
            fast: false,
            input: InputCfg::Cg24Srgb,
            calls: 5,
        },
        TrialConfig {
            name: "seq_handler_ml_ane_reuse",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::MlAne,
            reuse_request: true,
            sequence_handler: true,
            fast: false,
            input: InputCfg::Cg24Srgb,
            calls: 5,
        },
        // Check auto_detect=true + GPU/CPU/False to isolate e5rtError trigger
        TrialConfig {
            name: "e5rt_check_auto_true_cpu_false_recreate",
            auto_detect: true,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::UsesCpuOnly(false),
            reuse_request: false,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Cg32Srgb,
            calls: 5,
        },
        TrialConfig {
            name: "e5rt_check_auto_true_ml_gpu_recreate",
            auto_detect: true,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::MlGpu,
            reuse_request: false,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Cg32Srgb,
            calls: 5,
        },
        // Axis 3: Recognition level (Accurate vs Fast)
        TrialConfig {
            name: "level_accurate_cpu_false",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::UsesCpuOnly(false),
            reuse_request: true,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Cg32Srgb,
            calls: 5,
        },
        TrialConfig {
            name: "level_fast_cpu_false",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::UsesCpuOnly(false),
            reuse_request: true,
            sequence_handler: false,
            fast: true,
            input: InputCfg::Cg32Srgb,
            calls: 5,
        },
        TrialConfig {
            name: "level_fast_cpu_true",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::UsesCpuOnly(true),
            reuse_request: true,
            sequence_handler: false,
            fast: true,
            input: InputCfg::Cg32Srgb,
            calls: 5,
        },
        // Axis 4: Input format (PNG vs 24-bit RGB CGImage vs 32-bit RGBX CGImage, DeviceRGB vs sRGB)
        TrialConfig {
            name: "input_png",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::UsesCpuOnly(false),
            reuse_request: false,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Png,
            calls: 5,
        },
        TrialConfig {
            name: "input_cg24_devrgb",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::UsesCpuOnly(false),
            reuse_request: false,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Cg24DeviceRgb,
            calls: 5,
        },
        TrialConfig {
            name: "input_cg24_srgb",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::UsesCpuOnly(false),
            reuse_request: false,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Cg24Srgb,
            calls: 5,
        },
        TrialConfig {
            name: "input_cg32_devrgb",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::UsesCpuOnly(false),
            reuse_request: false,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Cg32DeviceRgb,
            calls: 5,
        },
        TrialConfig {
            name: "input_cg32_srgb",
            auto_detect: false,
            langs: &["en-US", "ru-RU", "uk-UA"],
            compute: ComputeCfg::UsesCpuOnly(false),
            reuse_request: false,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Cg32Srgb,
            calls: 5,
        },
    ];

    pub fn run() {
        let mut args = std::env::args().skip(1);
        match args.next().as_deref() {
            Some("--noop") => return,
            Some("--ipc-png-loop") => {
                ipc_png_loop();
                return;
            }
            Some("--ipc-raw-loop") => {
                ipc_raw_loop();
                return;
            }
            Some("--dump-json") => {
                let name = args.next().expect("missing trial name");
                let trial = TRIALS
                    .iter()
                    .find(|t| t.name == name)
                    .unwrap_or_else(|| panic!("unknown trial {name}"));
                let lines = run_single_lines(trial);
                println!("{}", serde_json::to_string(&lines).unwrap());
                return;
            }
            Some("--trial") => {
                let name = args.next().expect("missing trial name");
                let trial = TRIALS
                    .iter()
                    .find(|t| t.name == name)
                    .unwrap_or_else(|| panic!("unknown trial {name}"));
                run_child_trial(trial);
                return;
            }
            Some("--list-devices") => {
                list_compute_devices();
                return;
            }
            Some("--empty-langs-check") => {
                let exe = std::env::current_exe().expect("current_exe");
                empty_langs_check(&exe);
                return;
            }
            Some("--empty-langs-child") => {
                let mode = args.next().expect("missing mode");
                empty_langs_child(&mode);
                return;
            }
            Some("--process-bench") => {
                let exe = std::env::current_exe().expect("current_exe");
                process_bench(&exe);
                return;
            }
            Some("--gpu-empty-check") => {
                gpu_empty_check();
                return;
            }
            Some("--debug-compute") => {
                debug_compute();
                return;
            }
            Some(other) => {
                let trial = TRIALS.iter().find(|t| t.name == other);
                if let Some(trial) = trial {
                    run_child_trial(trial);
                    return;
                }
                eprintln!("unknown arg: {other}");
                std::process::exit(2);
            }
            None => {}
        }

        println!("=== macOS Vision Empirical Probe (fixture: mixed.png 2480x3508) ===");
        let exe = std::env::current_exe().expect("current_exe");
        let _ = Command::new(&exe).arg("--list-devices").status();

        println!();
        println!(
            "{:<38} | {:>5} | {:>42} | {:>5} | {:>5} | parity / errors",
            "trial", "spawn", "calls #1..#5 (ms) [prep+vision]", "lines", "words"
        );
        println!("{}", "-".repeat(130));
        let _ = std::io::stdout().flush();

        for trial in TRIALS {
            let t0 = Instant::now();
            let out = Command::new(&exe)
                .arg("--trial")
                .arg(trial.name)
                .output()
                .expect("spawn child trial");
            let total_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let stdout = String::from_utf8_lossy(&out.stdout);
            let stderr = String::from_utf8_lossy(&out.stderr);
            if !out.status.success() {
                println!(
                    "{:<38} | {:>5.0} | EXIT {:?}: {} {}",
                    trial.name,
                    total_ms,
                    out.status.code(),
                    stdout.trim(),
                    stderr.trim()
                );
            } else {
                println!(
                    "{:<38} | total={:>7.1}ms | {}",
                    trial.name,
                    total_ms,
                    stdout.trim()
                );
            }
            let _ = std::io::stdout().flush();
        }

        println!();
        println!("=== Worker Binary Startup Comparison ===");
        let image = image::load_from_memory(MIXED_PNG).unwrap().into_rgb8();
        let langs = ["en-US", "ru-RU", "uk-UA"].map(str::to_owned);

        let exe_dir = exe.parent().unwrap();
        // examples/vision_probe -> target/<profile>/examples/vision_probe
        let target_profile_dir = exe_dir.parent().unwrap();
        let ocr_worker_bin = target_profile_dir.join("ocr-worker");
        let example_worker_bin = exe_dir.join("ocr_worker");
        let app_bin = target_profile_dir.join("pdf-editor-app");

        // Empty spawn latency (dyld + process launch)
        for (label, path, arg) in [
            ("vision_probe --noop", exe.clone(), "--noop"),
            (
                "ocr-worker (invalid arg exit)",
                ocr_worker_bin.clone(),
                "--noop",
            ),
            (
                "examples/ocr_worker (invalid arg exit)",
                example_worker_bin.clone(),
                "--noop",
            ),
            ("pdf-editor-app (--noop)", app_bin.clone(), "--noop"),
        ] {
            if path.exists() {
                if label.starts_with("pdf-editor-app") {
                    // Do not launch full GUI app with --noop; only benchmark --ocr-worker below
                    println!("spawn-only {:<36}: built ({})", label, path.display());
                } else {
                    let times = measure_spawn_only(&path, arg, 5);
                    println!(
                        "spawn-only {:<36}: {:?} ms (avg {:.2} ms)",
                        label,
                        times
                            .iter()
                            .map(|d| format!("{:.2}", d.as_secs_f64() * 1000.0))
                            .collect::<Vec<_>>(),
                        avg_ms(&times)
                    );
                }
            } else {
                println!("spawn-only {:<36}: NOT BUILT ({})", label, path.display());
            }
        }

        println!("\n=== Input Format Exact OcrLine/OcrWord Parity vs PNG ===");
        let base_lines = fetch_trial_lines(&exe, "input_png");
        for name in [
            "input_cg24_devrgb",
            "input_cg24_srgb",
            "input_cg32_devrgb",
            "input_cg32_srgb",
        ] {
            let got = fetch_trial_lines(&exe, name);
            println!("parity {:<20}: {}", name, diff_lines(&base_lines, &got));
        }

        println!("\n=== IPC Transfer Benchmark (5 warm calls, 2480x3508) ===");
        bench_ipc_transfer(&exe, "--ipc-png-loop", &image, true);
        bench_ipc_transfer(&exe, "--ipc-raw-loop", &image, false);

        println!();
        for (label, path) in [
            ("ocr-worker (ProcessEngine)", ocr_worker_bin),
            ("examples/ocr_worker (ProcessEngine)", example_worker_bin),
            ("pdf-editor-app (ProcessEngine)", app_bin),
        ] {
            if path.exists() {
                let engine = ProcessEngine::with_program(path.clone());
                let t0 = Instant::now();
                let res1 = engine.recognize(&image, &langs);
                let dt1 = t0.elapsed().as_secs_f64() * 1000.0;
                let t1 = Instant::now();
                let res2 = engine.recognize(&image, &langs);
                let dt2 = t1.elapsed().as_secs_f64() * 1000.0;
                println!(
                    "ProcessEngine {:<32}: call1={:.1}ms ({}) | call2={:.1}ms ({})",
                    label,
                    dt1,
                    fmt_res(&res1),
                    dt2,
                    fmt_res(&res2)
                );
            } else {
                println!(
                    "ProcessEngine {:<32}: NOT BUILT ({})",
                    label,
                    path.display()
                );
            }
        }
    }

    fn fmt_res(res: &Result<Vec<OcrLine>, ocr::OcrError>) -> String {
        match res {
            Ok(lines) => format!("ok {} lines", lines.len()),
            Err(e) => format!("ERR: {e}"),
        }
    }

    fn measure_spawn_only(path: &PathBuf, arg: &str, n: usize) -> Vec<Duration> {
        (0..n)
            .map(|_| {
                let t0 = Instant::now();
                let _ = Command::new(path)
                    .arg(arg)
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .status();
                t0.elapsed()
            })
            .collect()
    }

    fn avg_ms(ds: &[Duration]) -> f64 {
        ds.iter().map(|d| d.as_secs_f64() * 1000.0).sum::<f64>() / ds.len() as f64
    }

    fn empty_langs_check(exe: &Path) {
        autoreleasepool(|_| {
            let req = VNRecognizeTextRequest::new();
            unsafe { req.setRevision(VNRecognizeTextRequestRevision3) };
            let default_langs = unsafe { req.recognitionLanguages() };
            let list: Vec<String> = (0..default_langs.count())
                .map(|i| default_langs.objectAtIndex(i).to_string())
                .collect();
            println!("Default VNRecognizeTextRequest(Rev3).recognitionLanguages() = {list:?}");
            println!(
                "Default automaticallyDetectsLanguage() = {}",
                req.automaticallyDetectsLanguage()
            );

            let supported = unsafe { req.supportedRecognitionLanguagesAndReturnError() }.unwrap();
            let all_langs: Vec<String> = (0..supported.count())
                .map(|i| supported.objectAtIndex(i).to_string())
                .collect();
            println!(
                "supportedRecognitionLanguages ({}): {:?}",
                all_langs.len(),
                all_langs
            );
        });

        for mode in [
            "auto_true_empty_cpu_false",
            "auto_false_empty_cpu_false",
            "auto_false_all_supported_cpu_false",
            "auto_false_3langs_cpu_false",
        ] {
            let t0 = Instant::now();
            let out = Command::new(exe)
                .arg("--empty-langs-child")
                .arg(mode)
                .output()
                .unwrap();
            let dt = t0.elapsed().as_secs_f64() * 1000.0;
            println!(
                "{:<36} | total={:>7.1}ms | {}",
                mode,
                dt,
                String::from_utf8_lossy(&out.stdout).trim()
            );
        }
    }

    fn empty_langs_child(mode: &str) {
        let image = image::load_from_memory(MIXED_PNG).unwrap().into_rgb8();
        let mut times = Vec::new();
        let mut last = Vec::new();
        autoreleasepool(|_| {
            let probe_req = VNRecognizeTextRequest::new();
            unsafe { probe_req.setRevision(VNRecognizeTextRequestRevision3) };
            let supported =
                unsafe { probe_req.supportedRecognitionLanguagesAndReturnError() }.unwrap();
            let all_langs: Vec<String> = (0..supported.count())
                .map(|i| supported.objectAtIndex(i).to_string())
                .collect();

            for _ in 0..4 {
                let t0 = Instant::now();
                let r = VNRecognizeTextRequest::new();
                unsafe { r.setRevision(VNRecognizeTextRequestRevision3) };
                r.setRecognitionLevel(VNRequestTextRecognitionLevel::Accurate);
                #[allow(deprecated)]
                unsafe {
                    r.setUsesCPUOnly(false);
                }
                r.setUsesLanguageCorrection(true);
                match mode {
                    "auto_true_empty_cpu_false" => {
                        r.setAutomaticallyDetectsLanguage(true);
                    }
                    "auto_false_empty_cpu_false" => {
                        r.setAutomaticallyDetectsLanguage(false);
                    }
                    "auto_false_all_supported_cpu_false" => {
                        r.setAutomaticallyDetectsLanguage(false);
                        let chosen: Vec<_> =
                            all_langs.iter().map(|s| NSString::from_str(s)).collect();
                        r.setRecognitionLanguages(&NSArray::from_retained_slice(&chosen));
                    }
                    "auto_false_3langs_cpu_false" => {
                        r.setAutomaticallyDetectsLanguage(false);
                        let chosen: Vec<_> = ["en-US", "ru-RU", "uk-UA"]
                            .iter()
                            .map(|s| NSString::from_str(s))
                            .collect();
                        r.setRecognitionLanguages(&NSArray::from_retained_slice(&chosen));
                    }
                    _ => panic!("unknown mode {mode}"),
                }
                let handler = make_handler(&image, InputCfg::Cg24Srgb).unwrap();
                let requests = NSArray::<VNRequest>::from_slice(&[&r]);
                if let Err(e) = handler.performRequests_error(&requests) {
                    println!("ERR: {}", e.localizedDescription());
                    return;
                }
                last = extract_lines(&r);
                times.push(t0.elapsed().as_secs_f64() * 1000.0);
            }
            println!(
                "calls={:?} | lines={} | parity={}",
                times.iter().map(|t| format!("{t:.1}")).collect::<Vec<_>>(),
                last.len(),
                check_parity(&last)
            );
        });
    }

    fn debug_compute() {
        autoreleasepool(|_| {
            let req = VNRecognizeTextRequest::new();
            unsafe { req.setRevision(VNRecognizeTextRequestRevision3) };
            let dict: Result<
                Retained<NSDictionary<NSString, NSArray<AnyObject>>>,
                Retained<NSError>,
            > = unsafe { msg_send![&*req, supportedComputeStageDevicesAndReturnError: _] };
            match dict {
                Ok(dict) => {
                    let keys = dict.allKeys();
                    for i in 0..keys.count() {
                        let k = keys.objectAtIndex(i);
                        let arr = dict.objectForKey(&k).unwrap();
                        let mut devs = Vec::new();
                        for j in 0..arr.count() {
                            devs.push(
                                arr.objectAtIndex(j)
                                    .class()
                                    .name()
                                    .to_str()
                                    .unwrap_or("?")
                                    .to_owned(),
                            );
                        }
                        println!("Stage {k}: {devs:?}");
                    }
                }
                Err(e) => println!("ERR: {}", e.localizedDescription()),
            }
            if let Some(stage) = unsafe { VNComputeStageMain } {
                let cur: Option<Retained<AnyObject>> =
                    unsafe { msg_send![&*req, computeDeviceForComputeStage: stage] };
                println!(
                    "Initial computeDeviceForComputeStage(Main) = {:?}",
                    cur.as_ref().map(|o| o.class().name())
                );
                #[allow(deprecated)]
                unsafe {
                    req.setUsesCPUOnly(false)
                };
                let after_cpu_false: Option<Retained<AnyObject>> =
                    unsafe { msg_send![&*req, computeDeviceForComputeStage: stage] };
                println!(
                    "After setUsesCPUOnly(false) = {:?}",
                    after_cpu_false.as_ref().map(|o| o.class().name())
                );
                #[allow(deprecated)]
                unsafe {
                    req.setUsesCPUOnly(true)
                };
                let after_cpu_true: Option<Retained<AnyObject>> =
                    unsafe { msg_send![&*req, computeDeviceForComputeStage: stage] };
                println!(
                    "After setUsesCPUOnly(true) = {:?}",
                    after_cpu_true.as_ref().map(|o| o.class().name())
                );
            }
        });
    }

    fn gpu_empty_check() {
        let trial = TrialConfig {
            name: "gpu_auto_true_empty",
            auto_detect: true,
            langs: &[],
            compute: ComputeCfg::MlGpu,
            reuse_request: true,
            sequence_handler: false,
            fast: false,
            input: InputCfg::Cg24Srgb,
            calls: 4,
        };
        print!("gpu_auto_true_empty: ");
        run_child_trial(&trial);
    }

    fn process_bench(exe: &Path) {
        let image = image::load_from_memory(MIXED_PNG).unwrap().into_rgb8();
        let langs = ["en-US", "ru-RU", "uk-UA"].map(str::to_owned);
        let exe_dir = exe.parent().unwrap();
        let target_profile_dir = exe_dir.parent().unwrap();
        let ocr_worker_bin = target_profile_dir.join("ocr-worker");
        println!("Testing ProcessEngine with {}", ocr_worker_bin.display());
        for (label, req_langs) in [("3langs", &langs[..]), ("empty_langs", &[][..])] {
            let engine = ProcessEngine::with_program(ocr_worker_bin.clone());
            let mut times = Vec::new();
            let mut results = Vec::new();
            for _ in 0..4 {
                let t0 = Instant::now();
                let res = engine.recognize(&image, req_langs);
                times.push(t0.elapsed().as_secs_f64() * 1000.0);
                results.push(fmt_res(&res));
            }
            println!(
                "ProcessEngine({label}): calls={:?} | results={:?}",
                times.iter().map(|t| format!("{t:.1}")).collect::<Vec<_>>(),
                results
            );
            let _ = std::io::stdout().flush();
        }
    }

    fn list_compute_devices() {
        autoreleasepool(|_| {
            let req = VNRecognizeTextRequest::new();
            unsafe { req.setRevision(VNRecognizeTextRequestRevision3) };
            let can_query =
                req.respondsToSelector(objc2::sel!(supportedComputeStageDevicesAndReturnError:));
            println!(
                "respondsToSelector(supportedComputeStageDevicesAndReturnError:) = {can_query}"
            );
            if can_query {
                let dict: Result<
                    Retained<NSDictionary<NSString, NSArray<AnyObject>>>,
                    Retained<NSError>,
                > = unsafe { msg_send![&*req, supportedComputeStageDevicesAndReturnError: _] };
                match dict {
                    Ok(dict) => {
                        if let Some(stage) = unsafe { VNComputeStageMain } {
                            if let Some(arr) = dict.objectForKey(stage) {
                                let mut names = Vec::new();
                                for i in 0..arr.count() {
                                    let obj = arr.objectAtIndex(i);
                                    names.push(
                                        obj.class().name().to_str().unwrap_or("?").to_owned(),
                                    );
                                }
                                println!(
                                    "VNComputeStageMain devices ({}): {:?}",
                                    arr.count(),
                                    names
                                );
                            }
                        }
                    }
                    Err(e) => println!(
                        "supportedComputeStageDevicesAndReturnError error: {}",
                        e.localizedDescription()
                    ),
                }
            }
        });
    }

    fn run_single_lines(trial: &TrialConfig) -> Vec<OcrLine> {
        let image = image::load_from_memory(MIXED_PNG)
            .expect("decode fixture")
            .into_rgb8();
        autoreleasepool(|_| {
            let request = make_request(trial);
            if !trial.langs.is_empty() {
                let chosen: Vec<_> = trial.langs.iter().map(|s| NSString::from_str(s)).collect();
                request.setRecognitionLanguages(&NSArray::from_retained_slice(&chosen));
            }
            let handler = make_handler(&image, trial.input).unwrap();
            let requests = NSArray::<VNRequest>::from_slice(&[&request]);
            handler.performRequests_error(&requests).unwrap();
            extract_lines(&request)
        })
    }

    fn fetch_trial_lines(exe: &PathBuf, name: &str) -> Vec<OcrLine> {
        let out = Command::new(exe)
            .arg("--dump-json")
            .arg(name)
            .output()
            .unwrap();
        assert!(out.status.success(), "--dump-json {name} failed");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn diff_lines(base: &[OcrLine], got: &[OcrLine]) -> String {
        if base == got {
            return format!("EXACT_EQUAL ({} lines)", got.len());
        }
        if base.len() != got.len() {
            return format!("LEN_DIFF ({} vs {})", base.len(), got.len());
        }
        let mut max_quad_diff = 0.0f32;
        let mut max_conf_diff = 0.0f32;
        for (b, g) in base.iter().zip(got.iter()) {
            if b.text != g.text {
                return format!("TEXT_DIFF ({:?} vs {:?})", b.text, g.text);
            }
            if b.words.len() != g.words.len() {
                return format!("WORD_COUNT_DIFF on {:?}", b.text);
            }
            for (bw, gw) in b.words.iter().zip(g.words.iter()) {
                if bw.byte_range != gw.byte_range {
                    return format!("BYTE_RANGE_DIFF on {:?}", b.text);
                }
                for (bp, gp) in [
                    bw.quad.top_left,
                    bw.quad.top_right,
                    bw.quad.bottom_left,
                    bw.quad.bottom_right,
                ]
                .into_iter()
                .zip([
                    gw.quad.top_left,
                    gw.quad.top_right,
                    gw.quad.bottom_left,
                    gw.quad.bottom_right,
                ]) {
                    max_quad_diff = max_quad_diff
                        .max((bp[0] - gp[0]).abs())
                        .max((bp[1] - gp[1]).abs());
                }
            }
            max_conf_diff = max_conf_diff.max((b.confidence - g.confidence).abs());
            for (bp, gp) in [
                b.quad.top_left,
                b.quad.top_right,
                b.quad.bottom_left,
                b.quad.bottom_right,
            ]
            .into_iter()
            .zip([
                g.quad.top_left,
                g.quad.top_right,
                g.quad.bottom_left,
                g.quad.bottom_right,
            ]) {
                max_quad_diff = max_quad_diff
                    .max((bp[0] - gp[0]).abs())
                    .max((bp[1] - gp[1]).abs());
            }
        }
        format!(
            "TEXT+WORDS+RANGES_IDENTICAL (max_quad_diff={max_quad_diff:.6}, max_conf_diff={max_conf_diff:.6})"
        )
    }

    fn ipc_png_loop() {
        let mut stdin = std::io::stdin().lock();
        let mut stdout = std::io::stdout().lock();
        let mut len_buf = [0u8; 4];
        while stdin.read_exact(&mut len_buf).is_ok() {
            let len = u32::from_le_bytes(len_buf) as usize;
            let mut buf = vec![0u8; len];
            stdin.read_exact(&mut buf).unwrap();
            let img = image::load_from_memory(&buf).unwrap().into_rgb8();
            let _ = writeln!(stdout, "{}x{}", img.width(), img.height());
            stdout.flush().unwrap();
        }
    }

    fn ipc_raw_loop() {
        let mut stdin = std::io::stdin().lock();
        let mut stdout = std::io::stdout().lock();
        let mut hdr = [0u8; 8];
        let mut buf = Vec::new();
        while stdin.read_exact(&mut hdr).is_ok() {
            let w = u32::from_le_bytes(hdr[0..4].try_into().unwrap()) as usize;
            let h = u32::from_le_bytes(hdr[4..8].try_into().unwrap()) as usize;
            buf.resize(w * h * 3, 0);
            stdin.read_exact(&mut buf).unwrap();
            let _ = writeln!(stdout, "{}x{}", w, h);
            stdout.flush().unwrap();
        }
    }

    fn bench_ipc_transfer(exe: &PathBuf, flag: &str, image: &RgbImage, is_png: bool) {
        let mut child = Command::new(exe)
            .arg(flag)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stdin = child.stdin.take().unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut times = Vec::new();
        for _ in 0..5 {
            let t0 = Instant::now();
            if is_png {
                let mut png = Vec::new();
                PngEncoder::new(&mut png)
                    .write_image(
                        image.as_raw(),
                        image.width(),
                        image.height(),
                        ExtendedColorType::Rgb8,
                    )
                    .unwrap();
                stdin.write_all(&(png.len() as u32).to_le_bytes()).unwrap();
                stdin.write_all(&png).unwrap();
            } else {
                stdin.write_all(&image.width().to_le_bytes()).unwrap();
                stdin.write_all(&image.height().to_le_bytes()).unwrap();
                stdin.write_all(image.as_raw()).unwrap();
            }
            stdin.flush().unwrap();
            let mut line = String::new();
            stdout.read_line(&mut line).unwrap();
            times.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        drop(stdin);
        let _ = child.wait();
        let avg = times.iter().sum::<f64>() / times.len() as f64;
        println!(
            "  {:<16}: {:?} ms (avg {:.2} ms)",
            flag,
            times.iter().map(|t| format!("{t:.2}")).collect::<Vec<_>>(),
            avg
        );
    }

    fn run_child_trial(trial: &TrialConfig) {
        let image = image::load_from_memory(MIXED_PNG)
            .expect("decode fixture")
            .into_rgb8();

        let mut call_summaries = Vec::new();
        let mut last_lines = 0usize;
        let mut last_words = 0usize;
        let mut parity_status = String::from("ok");

        let mut reused_request: Option<Retained<VNRecognizeTextRequest>> = None;
        let seq_handler = if trial.sequence_handler {
            Some(unsafe { VNSequenceRequestHandler::new() })
        } else {
            None
        };

        for call_idx in 0..trial.calls {
            let t_call = Instant::now();
            let res: Result<(f64, f64, Vec<OcrLine>), String> = autoreleasepool(|_| {
                let request = if trial.reuse_request {
                    reused_request
                        .get_or_insert_with(|| make_request(trial))
                        .clone()
                } else {
                    make_request(trial)
                };

                if !trial.langs.is_empty() && (!trial.reuse_request || call_idx == 0) {
                    let chosen: Vec<_> =
                        trial.langs.iter().map(|s| NSString::from_str(s)).collect();
                    request.setRecognitionLanguages(&NSArray::from_retained_slice(&chosen));
                }

                let t_prep = Instant::now();
                let requests = NSArray::<VNRequest>::from_slice(&[&request]);
                let (prep_ms, vis_ms) = if let Some(seq) = &seq_handler {
                    let cg = make_cgimage(&image, trial.input)?;
                    let prep_ms = t_prep.elapsed().as_secs_f64() * 1000.0;
                    let t_vis = Instant::now();
                    if let Err(err) = unsafe { seq.performRequests_onCGImage_error(&requests, &cg) }
                    {
                        let msg = err.localizedDescription().to_string();
                        return Err(format!("VisionErr({msg})"));
                    }
                    let vis_ms = t_vis.elapsed().as_secs_f64() * 1000.0;
                    (prep_ms, vis_ms)
                } else {
                    let handler = make_handler(&image, trial.input)?;
                    let prep_ms = t_prep.elapsed().as_secs_f64() * 1000.0;
                    let t_vis = Instant::now();
                    if let Err(err) = handler.performRequests_error(&requests) {
                        let msg = err.localizedDescription().to_string();
                        return Err(format!("VisionErr({msg})"));
                    }
                    let vis_ms = t_vis.elapsed().as_secs_f64() * 1000.0;
                    (prep_ms, vis_ms)
                };

                let lines = extract_lines(&request);
                Ok((prep_ms, vis_ms, lines))
            });

            let total_call_ms = t_call.elapsed().as_secs_f64() * 1000.0;
            match res {
                Ok((prep_ms, vis_ms, lines)) => {
                    last_lines = lines.len();
                    last_words = lines.iter().map(|l| l.words.len()).sum();
                    let p = check_parity(&lines);
                    if p != "PARITY_OK" && parity_status == "ok" {
                        parity_status = format!("call#{}: {p}", call_idx + 1);
                    }
                    call_summaries.push(format!("{total_call_ms:.1}({prep_ms:.1}+{vis_ms:.1})"));
                }
                Err(err) => {
                    parity_status = format!("call#{}: {err}", call_idx + 1);
                    call_summaries.push(format!("{total_call_ms:.1}(ERR)"));
                }
            }
        }

        println!(
            "calls=[{}] | lines={} | words={} | {}",
            call_summaries.join(", "),
            last_lines,
            last_words,
            parity_status
        );
    }

    fn make_request(trial: &TrialConfig) -> Retained<VNRecognizeTextRequest> {
        let req = VNRecognizeTextRequest::new();
        unsafe { req.setRevision(VNRecognizeTextRequestRevision3) };
        req.setRecognitionLevel(if trial.fast {
            VNRequestTextRecognitionLevel::Fast
        } else {
            VNRequestTextRecognitionLevel::Accurate
        });
        req.setUsesLanguageCorrection(true);
        req.setAutomaticallyDetectsLanguage(trial.auto_detect);

        match trial.compute {
            ComputeCfg::UsesCpuOnly(val) => {
                #[allow(deprecated)]
                unsafe {
                    req.setUsesCPUOnly(val)
                };
            }
            ComputeCfg::MlCpu | ComputeCfg::MlGpu | ComputeCfg::MlAne => {
                let target_prefix = match trial.compute {
                    ComputeCfg::MlCpu => "MLCPUComputeDevice",
                    ComputeCfg::MlGpu => "MLGPUComputeDevice",
                    ComputeCfg::MlAne => "MLNeuralEngineComputeDevice",
                    _ => unreachable!(),
                };
                if req.respondsToSelector(objc2::sel!(supportedComputeStageDevicesAndReturnError:))
                {
                    let dict: Result<
                        Retained<NSDictionary<NSString, NSArray<AnyObject>>>,
                        Retained<NSError>,
                    > = unsafe { msg_send![&*req, supportedComputeStageDevicesAndReturnError: _] };
                    if let (Ok(dict), Some(stage)) = (dict, unsafe { VNComputeStageMain }) {
                        if let Some(arr) = dict.objectForKey(stage) {
                            let mut picked = None;
                            for i in 0..arr.count() {
                                let dev = arr.objectAtIndex(i);
                                let cls_name = dev.class().name().to_str().unwrap_or("");
                                if cls_name.contains(target_prefix) {
                                    picked = Some(dev);
                                    break;
                                }
                            }
                            if let Some(dev) = picked {
                                let _: () = unsafe {
                                    msg_send![&*req, setComputeDevice: &*dev, forComputeStage: stage]
                                };
                            } else {
                                eprintln!("WARNING: {target_prefix} not found in supportedComputeStageDevices");
                            }
                        }
                    }
                }
            }
            ComputeCfg::MlNil => {
                if req.respondsToSelector(objc2::sel!(setComputeDevice:forComputeStage:)) {
                    if let Some(stage) = unsafe { VNComputeStageMain } {
                        let nil_obj: Option<&AnyObject> = None;
                        let _: () = unsafe {
                            msg_send![&*req, setComputeDevice: nil_obj, forComputeStage: stage]
                        };
                    }
                }
            }
        }
        req
    }

    fn make_cgimage(image: &RgbImage, input: InputCfg) -> Result<CFRetained<CGImage>, String> {
        let w = image.width() as usize;
        let h = image.height() as usize;
        match input {
            InputCfg::Cg24DeviceRgb | InputCfg::Cg24Srgb => {
                let use_srgb = matches!(input, InputCfg::Cg24Srgb);
                let cf_data = CFData::from_bytes(image.as_raw());
                let provider = CGDataProvider::with_cf_data(Some(&cf_data))
                    .ok_or("CGDataProvider::with_cf_data failed")?;
                let space = color_space(use_srgb)?;
                unsafe {
                    CGImage::new(
                        w,
                        h,
                        8,
                        24,
                        w * 3,
                        Some(&space),
                        CGBitmapInfo(CGImageAlphaInfo::None.0),
                        Some(&provider),
                        std::ptr::null(),
                        false,
                        CGColorRenderingIntent::RenderingIntentDefault,
                    )
                }
                .ok_or_else(|| "CGImage::new 24bpp failed".into())
            }
            InputCfg::Cg32DeviceRgb | InputCfg::Cg32Srgb => {
                let use_srgb = matches!(input, InputCfg::Cg32Srgb);
                let raw = image.as_raw();
                let mut rgbx = Vec::with_capacity(w * h * 4);
                for px in raw.as_chunks::<3>().0 {
                    rgbx.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
                let cf_data = CFData::from_bytes(&rgbx);
                let provider = CGDataProvider::with_cf_data(Some(&cf_data))
                    .ok_or("CGDataProvider::with_cf_data failed")?;
                let space = color_space(use_srgb)?;
                unsafe {
                    CGImage::new(
                        w,
                        h,
                        8,
                        32,
                        w * 4,
                        Some(&space),
                        CGBitmapInfo(CGImageAlphaInfo::NoneSkipLast.0),
                        Some(&provider),
                        std::ptr::null(),
                        false,
                        CGColorRenderingIntent::RenderingIntentDefault,
                    )
                }
                .ok_or_else(|| "CGImage::new 32bpp failed".into())
            }
            InputCfg::Png => Err("make_cgimage called for Png".into()),
        }
    }

    fn make_handler(
        image: &RgbImage,
        input: InputCfg,
    ) -> Result<Retained<VNImageRequestHandler>, String> {
        match input {
            InputCfg::Png => {
                let mut png = Vec::new();
                PngEncoder::new(&mut png)
                    .write_image(
                        image,
                        image.width(),
                        image.height(),
                        ExtendedColorType::Rgb8,
                    )
                    .map_err(|e| e.to_string())?;
                let data = NSData::with_bytes(&png);
                Ok(VNImageRequestHandler::initWithData_options(
                    VNImageRequestHandler::alloc(),
                    &data,
                    &NSDictionary::new(),
                ))
            }
            _ => {
                let cg = make_cgimage(image, input)?;
                Ok(unsafe {
                    VNImageRequestHandler::initWithCGImage_options(
                        VNImageRequestHandler::alloc(),
                        &cg,
                        &NSDictionary::new(),
                    )
                })
            }
        }
    }

    fn color_space(srgb: bool) -> Result<CFRetained<CGColorSpace>, String> {
        if srgb {
            CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
                .ok_or_else(|| "CGColorSpace::with_name(sRGB) failed".into())
        } else {
            CGColorSpace::new_device_rgb()
                .ok_or_else(|| "CGColorSpace::new_device_rgb failed".into())
        }
    }

    fn extract_lines(request: &VNRecognizeTextRequest) -> Vec<OcrLine> {
        let Some(observations) = request.results() else {
            return Vec::new();
        };
        (0..observations.count())
            .filter_map(|i| {
                let obs = observations.objectAtIndex(i);
                let cand = obs.topCandidates(1).firstObject()?;
                let text = cand.string().to_string();
                let utf16_len = cand.string().length();
                let quad = rect_quad(&obs)?;
                let mut byte_end = 0;
                let mut utf16_end = 0;
                let words = text
                    .split_whitespace()
                    .map(|word| {
                        let byte_start = word.as_ptr() as usize - text.as_ptr() as usize;
                        let utf16_start =
                            utf16_end + text[byte_end..byte_start].encode_utf16().count();
                        byte_end = byte_start + word.len();
                        utf16_end = utf16_start + word.encode_utf16().count();
                        let range = NSRange::new(utf16_start, utf16_end - utf16_start);
                        if range.length == 0 || range.end() > utf16_len {
                            return None;
                        }
                        let wbox = unsafe { cand.boundingBoxForRange_error(range) }.ok()?;
                        Some(ocr::OcrWord {
                            byte_range: byte_start..byte_end,
                            quad: rect_quad(&wbox)?,
                        })
                    })
                    .collect::<Option<Vec<_>>>()
                    .unwrap_or_default();
                Some(OcrLine {
                    text,
                    confidence: cand.confidence(),
                    quad,
                    words,
                })
            })
            .collect()
    }

    fn rect_quad(rect: &VNRectangleObservation) -> Option<ocr::OcrQuad> {
        let pts = unsafe {
            [
                rect.topLeft(),
                rect.topRight(),
                rect.bottomLeft(),
                rect.bottomRight(),
            ]
        };
        let corners = pts.map(|p| {
            [
                p.x.clamp(0.0, 1.0) as f32,
                (1.0 - p.y).clamp(0.0, 1.0) as f32,
            ]
        });
        Some(ocr::OcrQuad {
            top_left: corners[0],
            top_right: corners[1],
            bottom_left: corners[2],
            bottom_right: corners[3],
        })
    }

    fn check_parity(lines: &[OcrLine]) -> String {
        if lines.len() != 3 {
            let texts: Vec<_> = lines.iter().map(|l| l.text.as_str()).collect();
            return format!("lines={} ({texts:?})", lines.len());
        }
        let expected = [
            ["Invoice number 0417", "Invoice number 0417"],
            ["Счёт за услуги № 0417", "Счёт за услуги Nº 0417"],
            ["Рахунок за послуги № 0417", "Рахунок за послуги Nº 0417"],
        ];
        for alts in expected {
            let Some(line) = lines.iter().find(|l| alts.contains(&l.text.as_str())) else {
                let texts: Vec<_> = lines.iter().map(|l| l.text.as_str()).collect();
                return format!("missing {:?} in {texts:?}", alts[0]);
            };
            if line.words.len() != alts[0].split_whitespace().count() {
                return format!("word count mismatch on {}", line.text);
            }
        }
        "PARITY_OK".into()
    }
}

fn main() {
    #[cfg(target_os = "macos")]
    mac::run();
}
