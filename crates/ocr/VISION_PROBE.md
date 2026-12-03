# Apple Vision Empirical Cold-Start, IPC & Parity Probe (`macOS 27.2.1`)

## 1. Host Environment

- **OS**: `macOS 27.2.1` (`BuildVersion 26B131`)
- **Hardware**: `Apple M2 Pro` (Apple Silicon: `MLNeuralEngineComputeDevice`, `MLGPUComputeDevice`, `MLCPUComputeDevice` reported for `VNComputeStageMain` via `supportedComputeStageDevicesAndReturnError:`)
- **Fixture**: `crates/ocr/tests/fixtures/mixed.png` (`2480 × 3508` RGB24, 8.70 MP, containing 3 lines / 13 words across English, Russian, and Ukrainian: `"Invoice number 0417"`, `"Счёт за услуги № 0417"`, `"Рахунок за послуги № 0417"`)
- **Probe harness**: `cargo run --release -p ocr --example vision_probe` (each trial executed in a fresh child process, running 5 consecutive recognition calls inside that process)

---

## 2. Empirical Findings Summary

### 2.1 Cold-Start & `automaticallyDetectsLanguage` Axis
- **First-ever Vision compilation (`task-65`, cold host cache)**:
  - `lang_auto_true_empty` (`setAutomaticallyDetectsLanguage(true)`, `languages = []`): **59,503.1 ms** on call #1 (`total=60,330.5 ms`), dropping to **175.3–235.3 ms** on calls #2–#5.
  - Once `vision_probe`'s per-binary Vision/E5RT cache was populated (`task-54`), subsequent `vision_probe` runs dropped to **550.8 ms** on call #1 and **106.0–156.0 ms** on calls #2–#5 (`lang_auto_true_empty`).
- **Disabling automatic language detection when explicit languages are supplied**:
  - `lang_auto_true_3langs` (`auto=true`, `["en-US", "ru-RU", "uk-UA"]`): `task-65` call #1 = **494.3 ms**, calls #2–#5 = **152.8–170.5 ms**; `task-54` call #1 = **218.1 ms**, calls #2–#5 = **122.2–153.2 ms**.
  - `lang_auto_false_3langs` (`auto=false`, `["en-US", "ru-RU", "uk-UA"]`): `task-65` call #1 = **308.9 ms**, calls #2–#5 = **121.4–136.4 ms**; `task-54` call #1 = **334.1 ms**, calls #2–#5 = **106.9–127.8 ms** (`lines=3, words=13, parity=ok`).
  - Under `ProcessEngine` (`ocr-worker` warm worker):
    - `ProcessEngine(3langs)` (`auto=false` with explicit languages): **66,946.3 ms** (cold #1), then **545.5 ms**, **356.7 ms**, **197.2 ms** (`ok 3 lines` on all 4 calls).
    - `ProcessEngine(empty_langs)` (`auto=true` with `languages = []`): **54,687.5 ms**, **24,976.1 ms**, **107,148.8 ms**, **530.2 ms** (warm calls still incurred multi-second model loads / respawn under auto-detect).
  - **Empty-languages probe (`--empty-langs-check`)**:
    - Default `VNRecognizeTextRequest(Rev3).recognitionLanguages()` = `["en_US"]`, `automaticallyDetectsLanguage()` = `false`, `supportedRecognitionLanguages` = 33 locales.
    - All four variants (`auto_true_empty_cpu_false`, `auto_false_empty_cpu_false`, `auto_false_all_supported_cpu_false`, `auto_false_3langs_cpu_false`) achieved `PARITY_OK` in `185–195 ms` (call #1) and `73–102 ms` (calls #2–#4) inside `vision_probe`, while `ProcessEngine` remains faster and more predictable with explicit languages (`auto=false`).
- **Decision**: `VisionEngine` / `VisionSession` sets `setAutomaticallyDetectsLanguage(languages.is_empty())` — disabling auto-detection whenever explicit languages are supplied, and clearing `setRecognitionLanguages(&NSArray::new())` before enabling auto-detection when `languages.is_empty()`.

### 2.2 Compute Device, `VNRecognizeTextRequest` Reuse & `VNSequenceRequestHandler`
- **All `VNComputeStageMain` devices tested (`Accurate`, 3 languages, `auto=false`)**:
  - `compute_cpu_only_true_recreate`: `task-54` calls #1..#5 = `183.8, 105.8, 101.1, 95.6, 96.7 ms` (`lines=3, words=13, ok`)
  - `compute_cpu_only_true_reuse`: `task-54` calls #1..#5 = `309.4, 170.7, 149.5, 137.3, 120.2 ms` (`ok`)
  - `compute_cpu_only_false_recreate`: `task-54` calls #1..#5 = `305.6, 200.2, 205.1, 140.7, 143.9 ms` (`ok`)
  - `compute_cpu_only_false_reuse`: `task-54` calls #1..#5 = `294.4, 97.1, 102.6, 105.8, 105.5 ms` (`ok`) — fastest warm `VNImageRequestHandler` reuse (`79.1–91.5 ms` Vision time on calls #2–#5; `80.7–85.5 ms` total in `task-65`).
  - Explicit `MLComputeDevice` selection (`compute_ml_cpu_*`, `compute_ml_gpu_*`, `compute_ml_ane_*`, `compute_ml_nil_*`): all completed all 5 calls without `e5rtError` (`task-54`: `111.3–185.5 ms` warm), offering no advantage over `setUsesCPUOnly(false)` while requiring `VNComputeStageMain` selection boilerplate.
  - `e5rt_check_auto_true_cpu_false_recreate` / `e5rt_check_auto_true_ml_gpu_recreate`: `102.2–125.9 ms` warm, `ok`.
- **`VNSequenceRequestHandler` vs `VNImageRequestHandler` (`Cg24Srgb`)**:
  - `seq_handler_cpu_false_recreate`: `276.3, 112.3, 95.7, 98.5, 104.2 ms` (`ok`)
  - `seq_handler_cpu_false_reuse`: `272.8, 139.0, 108.6, 115.7, 144.1 ms` (`ok`)
  - `seq_handler_ml_ane_reuse`: `307.8, 92.1, 92.2, 95.2, 85.0 ms` (`ok`)
  - `VNSequenceRequestHandler` (`85.0–95.2 ms` on ANE reuse) performed similarly to `VNImageRequestHandler` with `Cg24Srgb` (`60.8–72.1 ms` warm in `input_cg24_srgb`).
- **Decision**: Use `setUsesCPUOnly(true)` and reuse `VNRecognizeTextRequest` inside `VisionSession` on the warm worker, with automatic request reset on error. Although `setUsesCPUOnly(false)` was slightly faster once a binary's E5RT cache was hot (`80.7–105.8 ms` vs `120.2–170.7 ms` in `vision_probe`), `setUsesCPUOnly(false)` incurred ~63–67 s per-binary `ANECompilerService` cold-start compilation on fresh worker binaries and triggered `CRImageReaderError error 1` under concurrent load, while explicit `MLGPUComputeDevice` failed on `OcrRecognitionLevel::Fast` (`unsupported compute device <MLGPUComputeDevice> Apple M2 Pro`). `setUsesCPUOnly(true)` supports both `Accurate` and `Fast` reliably without ANE contention.

### 2.3 `Accurate` vs `Fast` Recognition Level (Accuracy Parity)
- `level_accurate_cpu_false`: `273.8, 123.6, 118.5, 123.3, 109.2 ms` (`lines=3, words=13, ok` — exact Cyrillic + Latin parity).
- `level_fast_cpu_false`: `254.8, 59.6, 59.9, 76.9, 64.1 ms` (`~1.8–2.1x` faster warm Vision latency), **FAILED Cyrillic parity**:
  - Expected: `"Счёт за услуги № 0417"` / `"Рахунок за послуги № 0417"`
  - Actual (`Fast`): `"C4eT 3a ycnyrm No 0417"` / `"PaxyHOK 3a nocnyrm No 0417"` (transliterated/garbled Cyrillic)
- `level_fast_cpu_true`: `168.6, 64.9, 63.8, 62.4, 59.3 ms`, identical Cyrillic corruption.
- **Decision**: `OcrRecognitionLevel::Accurate` (`OcrOptions::default()`) MUST remain the default; `OcrRecognitionLevel::Fast` is strictly opt-in.

### 2.4 Direct `CGImage` vs PNG Encoding & Raw `OCR1` Pipe IPC
- **Input format benchmark & exact `OcrLine`/`OcrWord` parity vs `input_png` (`task-54`)**:
  - `input_png`: `288.3` (`prep=32.8 + vision=253.2`), warm #2–#5: `134.5, 128.2, 150.2, 134.2 ms` (`prep=10.6–11.3 ms`)
  - `input_cg24_devrgb`: `222.9`, warm #2–#5: `93.6, 97.0, 98.3, 74.0 ms` (`prep=0.6–3.5 ms`) — **`EXACT_EQUAL (3 lines)`**
  - `input_cg24_srgb`: `214.6`, warm #2–#5: `72.1, 72.0, 65.8, 60.8 ms` (`prep=0.6–2.2 ms`) — **`EXACT_EQUAL (3 lines)`** (**~2.0x faster** than PNG!)
  - `input_cg32_devrgb`: `245.0`, warm #2–#5: `112.9, 114.4, 90.0, 112.5 ms` — **`EXACT_EQUAL (3 lines)`**
  - `input_cg32_srgb`: `279.0`, warm #2–#5: `95.2, 88.5, 115.5, 112.1 ms` — **`EXACT_EQUAL (3 lines)`**
- **Pipe transfer benchmark (`2480 × 3508`, 5 warm calls)**:
  - `--ipc-png-loop`: `[14.55, 10.13, 9.05, 9.14, 9.25] ms` (avg `10.43 ms`)
  - `--ipc-raw-loop` (26.1 MB raw RGB24): `[12.01, 6.63, 6.10, 6.06, 6.21] ms` (avg `7.40 ms`)
- **Decision**: Use `OCR1` length-prefixed raw RGB24 pipe framing in `isolated.rs` + direct 24-bpp `kCGColorSpaceSRGB` `CGImage` (`VNImageRequestHandler::initWithCGImage_options`) in `vision.rs`, eliminating all 4 PNG encode/decode passes with **exact output parity**.

### 2.5 Worker Binary Startup, Warm Pool & Respawn-on-Error Fallback
- **Spawn-only process startup (`--noop` / invalid-arg exit, 5 iterations)**:
  - `vision_probe --noop`: avg `7.95 ms` (`4.29 ms` in `task-65`)
  - `ocr-worker`: first launch `330.83 ms`, warm launches `5.14–7.49 ms` (avg `70.96 ms`; `42.40 ms` in `task-65`)
  - `examples/ocr_worker`: first launch `339.12 ms`, warm launches `3.47–5.09 ms` (avg `71.17 ms`; `41.45 ms` in `task-65`)
- **End-to-end `ProcessEngine` warm multi-page execution (`2480 × 3508`, `["en-US", "ru-RU", "uk-UA"]`)**:
  - `ocr-worker` (`task-65`): `call1 = 64,068.8 ms (ok 3 lines)` | `call2 = 315.8 ms (ok 3 lines)` (**203x speedup** on warm reuse).
  - `examples/ocr_worker` (`task-54`): `call1 = 63,065.3 ms (ok 3 lines)` | `call2 = 102.9 ms (ok 3 lines)` (**613x speedup** on warm reuse).
  - `ocr-worker` (`--process-bench`, `task-54`): `calls = ["66946.3", "545.5", "356.7", "197.2"] ms` (`ok 3 lines` on all 4 calls).
- **Release `e2e_ocr_bench` verification (warm cache, `2480 × 3508` / `2550 × 3300`, `setUsesCPUOnly(true)` default)**:
  - `VisionEngine Accurate (3 langs)`: cold `443.2 ms` | warm mean `142.8 ms` (median `130.2 ms`)
  - `VisionEngine Accurate (auto)`: mean `107.4 ms` (median `111.4 ms`)
  - `VisionEngine Fast (3 langs)`: mean `72.6 ms` (median `68.7 ms`)
  - `ProcessEngine Accurate (3 langs)`: cold `309.3 ms` | warm mean `263.7 ms` (median `198.5 ms`)
  - `ProcessEngine Accurate (auto)`: mean `222.4 ms` (median `186.2 ms`)
  - `ProcessEngine Fast (3 langs)`: mean `216.0 ms` (median `242.0 ms`)
  - **8-page batch (`4 × 2480×3508 + 4 × 2550×3300`)**:
    - Sequential (1 worker): `1800.2 ms` (`225.0 ms/page`)
    - Parallel (2 workers): `1262.6 ms` (`157.8 ms/page`, `1.43x` speedup)
    - Parallel (4 workers): `898.7 ms` (`112.3 ms/page`, `2.00x` speedup)
    - (Comparison with `MLGPUComputeDevice` on `Accurate`-only batch: seq `2252.0 ms` / `281.5 ms/page`, 2w `1174.4 ms` / `146.8 ms/page` (`1.92x`), 4w `652.0 ms` / `81.5 ms/page` (`3.45x`).)
  - **First-ever cold compilation of `target/release/ocr-worker` (`--process-bench`)**: `83,892.3 ms` on call #1, dropping to `159.2 ms`, `123.4 ms`, `145.6 ms` on calls #2–#4 (`317.6 ms`, `113.9 ms`, `139.1 ms`, `96.8 ms` for `empty_langs`).
- **Observed `CRImageReaderError` & live respawn-on-error fallback (`task-54`)**:
  - Under heavy concurrent Vision load during `task-54`, `ProcessEngine ocr-worker` encountered `TextRecognition.CRImageReaderError error 1.` (`call1 = 178,822.9 ms`, both initial attempt and single retry hit concurrent `CRImageReaderError`), while `call2` (`178,860.2 ms`) caught `Reply::Poisoned`, killed and discarded the poisoned worker, respawned a fresh `ocr-worker`, and recovered cleanly (`ok 3 lines`).
  - Unit tests in `crates/ocr/src/isolated.rs` further verify:
    - `Reply::Poisoned` (`e5rtError` / `CRImageReaderError`) and unexpected EOF on a reused warm worker trigger exactly **one** transparent respawn & retry.
    - Deterministic errors (`InvalidImageSize`, `NoSupportedLanguages`) and bounded timeouts (`with_timeout` / `PDF_EDITOR_OCR_TIMEOUT_MS`) never retry, and timed-out workers are immediately `kill()`ed and `wait()`ed on inside `std::thread::scope` with zero leaked zombie processes.
    - `PDF_EDITOR_FORCE_VISION_UNAVAILABLE` short-circuits both `VisionEngine` and `ProcessEngine` without spawning a worker.
