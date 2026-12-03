//! E2E tests for `crates/ocr` covering R2 features F8, F9, and F11:
//! - F8: Warm worker reuse, `OcrAvailability`, `e5rtError`/`Poisoned` respawn, EOF recovery, timeout,
//!   and cold vs warm `Failed` retry semantics.
//! - F9: `OCR1` raw RGB pipe framing (no PNG), `InvalidImageSize` bounds, odd row strides,
//!   multi-thread pool concurrency, UTF-8 roundtrip, truncated/bad-magic replies, and 25 MB IPC.
//! - F11: `OcrOptions` (`Accurate` default vs opt-in `Fast`, `max_dpi`), language reset across warm
//!   calls, partial JSON defaults, and `#[ignore]` live Apple Vision multi-call parity.

use ocr::{
    probe_vision_availability, OcrAvailability, OcrEngine, OcrError, OcrLine, OcrOptions, OcrQuad,
    OcrRecognitionLevel, OcrWord, VisionEngine,
};

#[cfg(target_os = "macos")]
use std::path::PathBuf;
#[cfg(all(target_os = "macos", unix))]
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(all(target_os = "macos", unix))]
use std::time::{Duration, Instant};

#[cfg(target_os = "macos")]
use image::RgbImage;
#[cfg(target_os = "macos")]
use ocr::ProcessEngine;

#[cfg(all(target_os = "macos", unix))]
struct TempDirGuard {
    path: PathBuf,
}

#[cfg(all(target_os = "macos", unix))]
impl TempDirGuard {
    fn new(prefix: &str) -> Self {
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        let base = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(PathBuf::from))
            .unwrap_or_else(std::env::temp_dir);
        let path = base.join(format!("{prefix}_{}_{}", std::process::id(), id));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("create temp test directory");
        Self { path }
    }

    fn path(&self) -> &std::path::Path {
        &self.path
    }
}

#[cfg(all(target_os = "macos", unix))]
impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[cfg(all(target_os = "macos", unix))]
fn write_perl_mock_worker(dir: &std::path::Path, name: &str, perl_body: &str) -> Option<PathBuf> {
    if !std::path::Path::new("/usr/bin/perl").exists() {
        return None;
    }
    let script_path = dir.join(name);
    let script = format!("#!/bin/sh\nexec /usr/bin/perl -e '{perl_body}'\n");
    std::fs::write(&script_path, script).expect("write mock worker script");
    use std::os::unix::fs::PermissionsExt;
    let mut perms = std::fs::metadata(&script_path)
        .expect("stat mock worker script")
        .permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&script_path, perms).expect("chmod mock worker script");
    Some(script_path)
}

#[cfg(all(target_os = "macos", unix))]
fn perl_frame_preamble(spawn_log: &std::path::Path) -> String {
    format!(
        r#"
use strict;
use warnings;
binmode(STDIN);
binmode(STDOUT);
my $spawn_file = "{}";
open(my $sf, ">>", $spawn_file) or die $!;
print $sf "spawn\n";
close($sf);
open(my $rf, "<", $spawn_file) or die $!;
my @spawn_lines = <$rf>;
close($rf);
my $spawn_num = scalar(@spawn_lines);
my $req_idx = 0;

sub read_exact {{
    my ($fh, $len) = @_;
    my $buf = "";
    while (length($buf) < $len) {{
        my $chunk;
        my $n = read($fh, $chunk, $len - length($buf));
        return undef if !defined($n) || $n == 0;
        $buf .= $chunk;
    }}
    return $buf;
}}

sub drain_exact_head_tail {{
    my ($fh, $len) = @_;
    my $remaining = $len;
    my $head = "";
    my $tail = "";
    while ($remaining > 0) {{
        my $take = $remaining > 1048576 ? 1048576 : $remaining;
        my $chunk = read_exact($fh, $take);
        return undef unless defined($chunk);
        if (length($head) < 16) {{
            $head .= substr($chunk, 0, 16 - length($head));
        }}
        if (length($chunk) >= 16) {{
            $tail = substr($chunk, -16);
        }} else {{
            $tail = substr($tail . $chunk, -16);
        }}
        $remaining -= length($chunk);
    }}
    return ($head, $tail);
}}
"#,
        spawn_log.display()
    )
}

#[cfg(target_os = "macos")]
fn sample_quad() -> OcrQuad {
    OcrQuad {
        top_left: [0.1, 0.2],
        top_right: [0.9, 0.2],
        bottom_left: [0.1, 0.3],
        bottom_right: [0.9, 0.3],
    }
}

#[cfg(target_os = "macos")]
fn assert_normalized_quad(quad: OcrQuad) {
    for point in [
        quad.top_left,
        quad.top_right,
        quad.bottom_left,
        quad.bottom_right,
    ] {
        assert!(
            point.iter().all(|c| (0.0..=1.0).contains(c)),
            "quad out of [0, 1]: {quad:?}"
        );
    }
}

// ============================================================================
// F8: macOS 27.2.1 Vision Cold-Start Mitigation & Warm Worker
// ============================================================================

#[test]
fn f8_t1_availability_probe_and_options_defaults() {
    let opts = OcrOptions::default();
    assert_eq!(opts.recognition_level, OcrRecognitionLevel::Accurate);
    assert_eq!(opts.max_dpi, None);

    let json = serde_json::to_string(&opts).expect("serialize OcrOptions");
    assert_eq!(json, r#"{"recognitionLevel":"accurate","maxDpi":null}"#);
    let roundtrip: OcrOptions = serde_json::from_str(&json).expect("deserialize OcrOptions");
    assert_eq!(roundtrip, opts);

    let fast = OcrOptions {
        recognition_level: OcrRecognitionLevel::Fast,
        max_dpi: Some(150),
    };
    let fast_json = serde_json::to_string(&fast).expect("serialize fast OcrOptions");
    assert_eq!(fast_json, r#"{"recognitionLevel":"fast","maxDpi":150}"#);
    let fast_roundtrip: OcrOptions =
        serde_json::from_str(&fast_json).expect("deserialize fast OcrOptions");
    assert_eq!(fast_roundtrip, fast);

    let avail = probe_vision_availability();
    assert_eq!(avail.platform_supported, cfg!(target_os = "macos"));
    assert_eq!(VisionEngine.availability(), avail);
    if !avail.available {
        assert!(avail.reason.is_some());
    }
}

#[test]
#[cfg(all(target_os = "macos", unix))]
fn f8_t1_process_engine_warm_worker_reuses_single_process() {
    if !probe_vision_availability().available {
        return;
    }
    let tmp = TempDirGuard::new("f8_warm_reuse");
    let spawn_log = tmp.path().join("spawns.log");
    let req_log = tmp.path().join("reqs.log");

    let perl = format!(
        r#"{}
my $req_file = "{}";
while (1) {{
    my $magic = read_exact(*STDIN, 4);
    last unless defined($magic);
    die "bad magic" unless $magic eq "OCR1";
    my $hlen = unpack("V", read_exact(*STDIN, 4));
    my $hdr = read_exact(*STDIN, $hlen);
    my ($w) = ($hdr =~ /"width":(\d+)/);
    my ($h) = ($hdr =~ /"height":(\d+)/);
    drain_exact_head_tail(*STDIN, $w * $h * 3) or die "short img";
    $req_idx++;
    open(my $qf, ">>", $req_file) or die $!;
    print $qf "spawn=$spawn_num req=$req_idx\n";
    close($qf);
    my $reply = "{{\"Lines\":[{{\"text\":\"warm-$req_idx\",\"confidence\":0.99,\"quad\":{{\"top_left\":[0.1,0.1],\"top_right\":[0.9,0.1],\"bottom_left\":[0.1,0.2],\"bottom_right\":[0.9,0.2]}},\"words\":[]}}]}}";
    print STDOUT "OCR1" . pack("V", length($reply)) . $reply;
    STDOUT->flush();
}}
"#,
        perl_frame_preamble(&spawn_log),
        req_log.display()
    );

    let Some(script) = write_perl_mock_worker(tmp.path(), "warm_worker.sh", &perl) else {
        return;
    };

    let engine = ProcessEngine::with_program(script).with_timeout(Duration::from_secs(5));
    let img = RgbImage::new(8, 8);
    for i in 1..=5 {
        let lines = engine.recognize(&img, &[]).expect("warm call succeeds");
        assert_eq!(lines.len(), 1);
        assert_eq!(lines[0].text, format!("warm-{i}"));
    }

    let spawns = std::fs::read_to_string(&spawn_log).expect("read spawn log");
    assert_eq!(
        spawns.lines().count(),
        1,
        "expected 1 spawn, got:\n{spawns}"
    );
    let reqs = std::fs::read_to_string(&req_log).expect("read req log");
    let req_lines: Vec<_> = reqs.lines().collect();
    assert_eq!(
        req_lines,
        vec![
            "spawn=1 req=1",
            "spawn=1 req=2",
            "spawn=1 req=3",
            "spawn=1 req=4",
            "spawn=1 req=5",
        ]
    );
}

#[test]
#[cfg(target_os = "macos")]
fn f8_t1_process_engine_missing_program_reports_error_not_panic() {
    if !probe_vision_availability().available {
        return;
    }
    let engine = ProcessEngine::with_program(PathBuf::from(
        "/nonexistent/pdf_editor_missing_ocr_worker_binary",
    ));
    let err = engine
        .recognize(&RgbImage::new(8, 8), &[])
        .expect_err("missing worker program must error");
    assert!(
        matches!(&err, OcrError::Vision(msg) if msg.contains("could not start")),
        "unexpected error: {err:?}"
    );
}

#[test]
#[cfg(all(target_os = "macos", unix))]
fn f8_t1_process_engine_no_supported_languages_does_not_respawn() {
    if !probe_vision_availability().available {
        return;
    }
    let tmp = TempDirGuard::new("f8_no_langs");
    let spawn_log = tmp.path().join("spawns.log");

    let perl = format!(
        r#"{}
while (1) {{
    my $magic = read_exact(*STDIN, 4);
    last unless defined($magic);
    die "bad magic" unless $magic eq "OCR1";
    my $hlen = unpack("V", read_exact(*STDIN, 4));
    my $hdr = read_exact(*STDIN, $hlen);
    my ($w) = ($hdr =~ /"width":(\d+)/);
    my ($h) = ($hdr =~ /"height":(\d+)/);
    drain_exact_head_tail(*STDIN, $w * $h * 3) or die "short img";
    $req_idx++;
    my $reply = ($req_idx <= 2)
        ? "\"NoSupportedLanguages\""
        : "{{\"Lines\":[{{\"text\":\"still-warm\",\"confidence\":1.0,\"quad\":{{\"top_left\":[0,0],\"top_right\":[1,0],\"bottom_left\":[0,1],\"bottom_right\":[1,1]}},\"words\":[]}}]}}";
    print STDOUT "OCR1" . pack("V", length($reply)) . $reply;
    STDOUT->flush();
}}
"#,
        perl_frame_preamble(&spawn_log)
    );

    let Some(script) = write_perl_mock_worker(tmp.path(), "no_lang_worker.sh", &perl) else {
        return;
    };

    let engine = ProcessEngine::with_program(script).with_timeout(Duration::from_secs(5));
    let img = RgbImage::new(4, 4);

    for _ in 0..2 {
        let err = engine
            .recognize(&img, &["zz-INVALID".into()])
            .expect_err("unsupported languages must fail");
        assert!(
            matches!(err, OcrError::NoSupportedLanguages),
            "got: {err:?}"
        );
    }

    let ok = engine
        .recognize(&img, &["en-US".into()])
        .expect("worker remains reusable after NoSupportedLanguages");
    assert_eq!(ok[0].text, "still-warm");

    let spawns = std::fs::read_to_string(&spawn_log).expect("read spawn log");
    assert_eq!(
        spawns.lines().count(),
        1,
        "NoSupportedLanguages must not respawn worker:\n{spawns}"
    );
}

#[test]
#[cfg(target_os = "macos")]
fn f8_t1_ocr_worker_binary_exists_and_handles_invalid_langs() {
    if !probe_vision_availability().available {
        return;
    }
    let worker = PathBuf::from(env!("CARGO_BIN_EXE_ocr-worker"));
    assert!(
        worker.is_file(),
        "missing ocr-worker at {}",
        worker.display()
    );

    let engine = ProcessEngine::with_program(worker);
    let img = RgbImage::new(4, 4);
    for attempt in 0..2 {
        let err = engine
            .recognize(&img, &["xx-NONEXISTENT-999".into()])
            .expect_err("invalid language must error");
        assert!(
            matches!(err, OcrError::NoSupportedLanguages),
            "attempt {attempt}: unexpected error {err:?}"
        );
    }
}

#[test]
#[cfg(all(target_os = "macos", unix))]
fn f8_t2_process_engine_poisoned_e5rt_respawns_even_on_cold_call() {
    if !probe_vision_availability().available {
        return;
    }
    let tmp = TempDirGuard::new("f8_poison_cold");
    let spawn_log = tmp.path().join("spawns.log");

    let perl = format!(
        r#"{}
while (1) {{
    my $magic = read_exact(*STDIN, 4);
    last unless defined($magic);
    die "bad magic" unless $magic eq "OCR1";
    my $hlen = unpack("V", read_exact(*STDIN, 4));
    my $hdr = read_exact(*STDIN, $hlen);
    my ($w) = ($hdr =~ /"width":(\d+)/);
    my ($h) = ($hdr =~ /"height":(\d+)/);
    drain_exact_head_tail(*STDIN, $w * $h * 3) or die "short img";
    $req_idx++;
    my $reply;
    if ($spawn_num == 1 && $req_idx == 1) {{
        $reply = "{{\"Poisoned\":\"e5rtError cold model load failed\"}}";
    }} else {{
        $reply = "{{\"Lines\":[{{\"text\":\"respawn-ok-$req_idx\",\"confidence\":1.0,\"quad\":{{\"top_left\":[0,0],\"top_right\":[1,0],\"bottom_left\":[0,1],\"bottom_right\":[1,1]}},\"words\":[]}}]}}";
    }}
    print STDOUT "OCR1" . pack("V", length($reply)) . $reply;
    STDOUT->flush();
    last if $spawn_num == 1;
}}
"#,
        perl_frame_preamble(&spawn_log)
    );

    let Some(script) = write_perl_mock_worker(tmp.path(), "poison_cold.sh", &perl) else {
        return;
    };

    let engine = ProcessEngine::with_program(script).with_timeout(Duration::from_secs(5));
    let img = RgbImage::new(6, 6);

    let r1 = engine
        .recognize(&img, &[])
        .expect("cold Poisoned must respawn and succeed");
    assert_eq!(r1[0].text, "respawn-ok-1");

    let r2 = engine
        .recognize(&img, &[])
        .expect("respawned worker stays warm");
    assert_eq!(r2[0].text, "respawn-ok-2");

    let spawns = std::fs::read_to_string(&spawn_log).expect("read spawn log");
    assert_eq!(spawns.lines().count(), 2, "expected 2 spawns:\n{spawns}");
}

#[test]
#[cfg(all(target_os = "macos", unix))]
fn f8_t2_process_engine_poisoned_twice_returns_vision_error() {
    if !probe_vision_availability().available {
        return;
    }
    let tmp = TempDirGuard::new("f8_poison_twice");
    let spawn_log = tmp.path().join("spawns.log");

    let perl = format!(
        r#"{}
while (1) {{
    my $magic = read_exact(*STDIN, 4);
    last unless defined($magic);
    die "bad magic" unless $magic eq "OCR1";
    my $hlen = unpack("V", read_exact(*STDIN, 4));
    my $hdr = read_exact(*STDIN, $hlen);
    my ($w) = ($hdr =~ /"width":(\d+)/);
    my ($h) = ($hdr =~ /"height":(\d+)/);
    drain_exact_head_tail(*STDIN, $w * $h * 3) or die "short img";
    my $reply = "{{\"Poisoned\":\"e5rtError persistent spawn-$spawn_num\"}}";
    print STDOUT "OCR1" . pack("V", length($reply)) . $reply;
    STDOUT->flush();
    last;
}}
"#,
        perl_frame_preamble(&spawn_log)
    );

    let Some(script) = write_perl_mock_worker(tmp.path(), "poison_twice.sh", &perl) else {
        return;
    };

    let engine = ProcessEngine::with_program(script).with_timeout(Duration::from_secs(5));
    let err = engine
        .recognize(&RgbImage::new(4, 4), &[])
        .expect_err("double poisoned must stop after 1 retry");
    assert!(
        matches!(&err, OcrError::Vision(msg) if msg.contains("e5rtError persistent spawn-2")),
        "unexpected error: {err:?}"
    );

    let spawns = std::fs::read_to_string(&spawn_log).expect("read spawn log");
    assert_eq!(
        spawns.lines().count(),
        2,
        "must stop after 1 retry (2 spawns total):\n{spawns}"
    );
}

#[test]
#[cfg(all(target_os = "macos", unix))]
fn f8_t2_process_engine_reused_worker_eof_recovers_once() {
    if !probe_vision_availability().available {
        return;
    }
    let tmp = TempDirGuard::new("f8_eof_recover");
    let spawn_log = tmp.path().join("spawns.log");

    let perl = format!(
        r#"{}
while (1) {{
    my $magic = read_exact(*STDIN, 4);
    last unless defined($magic);
    die "bad magic" unless $magic eq "OCR1";
    my $hlen = unpack("V", read_exact(*STDIN, 4));
    my $hdr = read_exact(*STDIN, $hlen);
    my ($w) = ($hdr =~ /"width":(\d+)/);
    my ($h) = ($hdr =~ /"height":(\d+)/);
    drain_exact_head_tail(*STDIN, $w * $h * 3) or die "short img";
    $req_idx++;
    if ($spawn_num == 1 && $req_idx == 2) {{
        exit 0;
    }}
    my $label = ($spawn_num == 1) ? "initial" : "after-eof";
    my $reply = "{{\"Lines\":[{{\"text\":\"$label\",\"confidence\":1.0,\"quad\":{{\"top_left\":[0,0],\"top_right\":[1,0],\"bottom_left\":[0,1],\"bottom_right\":[1,1]}},\"words\":[]}}]}}";
    print STDOUT "OCR1" . pack("V", length($reply)) . $reply;
    STDOUT->flush();
}}
"#,
        perl_frame_preamble(&spawn_log)
    );

    let Some(script) = write_perl_mock_worker(tmp.path(), "eof_worker.sh", &perl) else {
        return;
    };

    let engine = ProcessEngine::with_program(script).with_timeout(Duration::from_secs(5));
    let img = RgbImage::new(4, 4);

    let r1 = engine.recognize(&img, &[]).expect("first call succeeds");
    assert_eq!(r1[0].text, "initial");

    let r2 = engine
        .recognize(&img, &[])
        .expect("reused worker EOF must respawn and recover");
    assert_eq!(r2[0].text, "after-eof");

    let spawns = std::fs::read_to_string(&spawn_log).expect("read spawn log");
    assert_eq!(spawns.lines().count(), 2, "expected 2 spawns:\n{spawns}");
}

#[test]
#[cfg(all(target_os = "macos", unix))]
fn f8_t2_process_engine_timeout_kills_hung_worker_and_recovers() {
    if !probe_vision_availability().available {
        return;
    }
    let tmp = TempDirGuard::new("f8_timeout_recover");
    let spawn_log = tmp.path().join("spawns.log");

    let perl = format!(
        r#"{}
while (1) {{
    my $magic = read_exact(*STDIN, 4);
    last unless defined($magic);
    die "bad magic" unless $magic eq "OCR1";
    my $hlen = unpack("V", read_exact(*STDIN, 4));
    my $hdr = read_exact(*STDIN, $hlen);
    my ($w) = ($hdr =~ /"width":(\d+)/);
    my ($h) = ($hdr =~ /"height":(\d+)/);
    drain_exact_head_tail(*STDIN, $w * $h * 3) or die "short img";
    $req_idx++;
    if ($spawn_num == 1) {{
        sleep(10);
        last;
    }}
    my $reply = "{{\"Lines\":[{{\"text\":\"healthy-after-timeout\",\"confidence\":1.0,\"quad\":{{\"top_left\":[0,0],\"top_right\":[1,0],\"bottom_left\":[0,1],\"bottom_right\":[1,1]}},\"words\":[]}}]}}";
    print STDOUT "OCR1" . pack("V", length($reply)) . $reply;
    STDOUT->flush();
}}
"#,
        perl_frame_preamble(&spawn_log)
    );

    let Some(script) = write_perl_mock_worker(tmp.path(), "timeout_worker.sh", &perl) else {
        return;
    };

    let engine = ProcessEngine::with_program(script).with_timeout(Duration::from_millis(500));
    let img = RgbImage::new(4, 4);

    let t0 = Instant::now();
    let err = engine
        .recognize(&img, &[])
        .expect_err("hung worker must time out");
    let elapsed = t0.elapsed();
    assert!(
        matches!(&err, OcrError::Vision(msg) if msg.contains("timed out")),
        "unexpected timeout error: {err:?}"
    );
    assert!(
        elapsed < Duration::from_secs(2),
        "timeout cleanup took too long: {elapsed:?}"
    );

    // Timeout killed worker #1 and did not return it to the pool; next call spawns worker #2.
    let recovered = engine
        .recognize(&img, &[])
        .expect("subsequent call after timeout must succeed");
    assert_eq!(recovered[0].text, "healthy-after-timeout");

    let spawns = std::fs::read_to_string(&spawn_log).expect("read spawn log");
    assert_eq!(spawns.lines().count(), 2, "expected 2 spawns:\n{spawns}");
}

#[test]
#[cfg(all(target_os = "macos", unix))]
fn f8_t2_process_engine_cold_failed_does_not_retry_while_warm_failed_retries() {
    if !probe_vision_availability().available {
        return;
    }
    let tmp = TempDirGuard::new("f8_cold_vs_warm_failed");
    let img = RgbImage::new(4, 4);

    // Subcase A: Cold Reply::Failed on request #1 must NOT respawn.
    let cold_spawns = tmp.path().join("cold_spawns.log");
    let cold_perl = format!(
        r#"{}
while (1) {{
    my $magic = read_exact(*STDIN, 4);
    last unless defined($magic);
    my $hlen = unpack("V", read_exact(*STDIN, 4));
    my $hdr = read_exact(*STDIN, $hlen);
    my ($w) = ($hdr =~ /"width":(\d+)/);
    my ($h) = ($hdr =~ /"height":(\d+)/);
    drain_exact_head_tail(*STDIN, $w * $h * 3) or die "short img";
    my $reply = "{{\"Failed\":\"cold failure\"}}";
    print STDOUT "OCR1" . pack("V", length($reply)) . $reply;
    STDOUT->flush();
    last;
}}
"#,
        perl_frame_preamble(&cold_spawns)
    );
    let Some(cold_script) = write_perl_mock_worker(tmp.path(), "cold_fail.sh", &cold_perl) else {
        return;
    };
    let cold_engine = ProcessEngine::with_program(cold_script).with_timeout(Duration::from_secs(5));
    let cold_err = cold_engine
        .recognize(&img, &[])
        .expect_err("cold Reply::Failed must error");
    assert!(
        matches!(&cold_err, OcrError::Vision(msg) if msg.contains("cold failure")),
        "unexpected error: {cold_err:?}"
    );
    assert_eq!(
        std::fs::read_to_string(&cold_spawns)
            .expect("read cold spawns")
            .lines()
            .count(),
        1,
        "cold Reply::Failed must not retry"
    );

    // Subcase B: Warm Reply::Failed on request #2 (requests_served > 0) MUST respawn once.
    let warm_spawns = tmp.path().join("warm_spawns.log");
    let warm_perl = format!(
        r#"{}
while (1) {{
    my $magic = read_exact(*STDIN, 4);
    last unless defined($magic);
    my $hlen = unpack("V", read_exact(*STDIN, 4));
    my $hdr = read_exact(*STDIN, $hlen);
    my ($w) = ($hdr =~ /"width":(\d+)/);
    my ($h) = ($hdr =~ /"height":(\d+)/);
    drain_exact_head_tail(*STDIN, $w * $h * 3) or die "short img";
    $req_idx++;
    my $reply;
    if ($spawn_num == 1 && $req_idx == 2) {{
        $reply = "{{\"Failed\":\"transient warm failure\"}}";
    }} else {{
        my $tag = ($spawn_num == 1) ? "warm-ok" : "warm-retried-ok";
        $reply = "{{\"Lines\":[{{\"text\":\"$tag\",\"confidence\":1.0,\"quad\":{{\"top_left\":[0,0],\"top_right\":[1,0],\"bottom_left\":[0,1],\"bottom_right\":[1,1]}},\"words\":[]}}]}}";
    }}
    print STDOUT "OCR1" . pack("V", length($reply)) . $reply;
    STDOUT->flush();
    last if $spawn_num == 1 && $req_idx == 2;
}}
"#,
        perl_frame_preamble(&warm_spawns)
    );
    let Some(warm_script) = write_perl_mock_worker(tmp.path(), "warm_fail.sh", &warm_perl) else {
        return;
    };
    let warm_engine = ProcessEngine::with_program(warm_script).with_timeout(Duration::from_secs(5));
    let first = warm_engine.recognize(&img, &[]).expect("req 1 ok");
    assert_eq!(first[0].text, "warm-ok");
    let second = warm_engine
        .recognize(&img, &[])
        .expect("warm Reply::Failed must respawn once and succeed");
    assert_eq!(second[0].text, "warm-retried-ok");
    assert_eq!(
        std::fs::read_to_string(&warm_spawns)
            .expect("read warm spawns")
            .lines()
            .count(),
        2,
        "warm Reply::Failed must respawn once"
    );
}

// ============================================================================
// F9: Raw RGB Buffer IPC & Framing Bounds (Eliminating 4x PNG Encode/Decode)
// ============================================================================

#[test]
#[cfg(all(target_os = "macos", unix))]
fn f9_t1_raw_pipe_transfers_exact_rgb_bytes_without_png() {
    if !probe_vision_availability().available {
        return;
    }
    let tmp = TempDirGuard::new("f9_raw_rgb");
    let spawn_log = tmp.path().join("spawns.log");

    let perl = format!(
        r#"{}
while (1) {{
    my $magic = read_exact(*STDIN, 4);
    last unless defined($magic);
    die "bad magic: $magic" unless $magic eq "OCR1";
    my $hlen = unpack("V", read_exact(*STDIN, 4));
    my $hdr = read_exact(*STDIN, $hlen);
    my ($w) = ($hdr =~ /"width":(\d+)/);
    my ($h) = ($hdr =~ /"height":(\d+)/);
    my $expected = $w * $h * 3;
    my ($head, $tail) = drain_exact_head_tail(*STDIN, $expected);
    die "short rgb read" unless defined($head);
    die "unexpected PNG signature" if substr($head, 0, 4) eq "\x89PNG";
    my @first = unpack("C6", $head);
    my @last = unpack("C3", substr($tail, -3));
    die "first pixels mismatch: @first" unless $first[0] == 11 && $first[1] == 22 && $first[2] == 33 && $first[3] == 44;
    die "last pixel mismatch: @last" unless $last[0] == 201 && $last[1] == 202 && $last[2] == 203;
    my $reply = "{{\"Lines\":[{{\"text\":\"raw-$expected\",\"confidence\":0.95,\"quad\":{{\"top_left\":[0.1,0.2],\"top_right\":[0.8,0.2],\"bottom_left\":[0.1,0.4],\"bottom_right\":[0.8,0.4]}},\"words\":[]}}]}}";
    print STDOUT "OCR1" . pack("V", length($reply)) . $reply;
    STDOUT->flush();
}}
"#,
        perl_frame_preamble(&spawn_log)
    );

    let Some(script) = write_perl_mock_worker(tmp.path(), "raw_rgb_check.sh", &perl) else {
        return;
    };

    let mut img = RgbImage::from_pixel(13, 7, image::Rgb([44, 55, 66]));
    img.put_pixel(0, 0, image::Rgb([11, 22, 33]));
    img.put_pixel(12, 6, image::Rgb([201, 202, 203]));

    let engine = ProcessEngine::with_program(script).with_timeout(Duration::from_secs(5));
    let lines = engine.recognize(&img, &[]).expect("raw RGB pipe succeeds");
    assert_eq!(lines[0].text, format!("raw-{}", 13 * 7 * 3));
}

#[test]
#[cfg(target_os = "macos")]
fn f9_t1_invalid_image_size_zero_dimensions_rejected() {
    if !probe_vision_availability().available {
        return;
    }
    let process = ProcessEngine::with_program(PathBuf::from("/nonexistent/must_not_spawn"));
    for (w, h) in [(0, 0), (0, 100), (100, 0)] {
        let img = RgbImage::new(w, h);
        let p_err = process
            .recognize(&img, &[])
            .expect_err("zero dimension must fail on ProcessEngine");
        assert!(
            matches!(p_err, OcrError::InvalidImageSize { width, height } if width == w && height == h),
            "ProcessEngine ({w}x{h}): {p_err:?}"
        );
        let v_err = VisionEngine
            .recognize(&img, &[])
            .expect_err("zero dimension must fail on VisionEngine");
        assert!(
            matches!(v_err, OcrError::InvalidImageSize { width, height } if width == w && height == h),
            "VisionEngine ({w}x{h}): {v_err:?}"
        );
    }
}

#[test]
#[cfg(target_os = "macos")]
fn f9_t1_invalid_image_size_over_8192_side_rejected() {
    if !probe_vision_availability().available {
        return;
    }
    let process = ProcessEngine::with_program(PathBuf::from("/nonexistent/must_not_spawn"));
    for (w, h) in [(8193, 1), (1, 8193)] {
        let img = RgbImage::new(w, h);
        let p_err = process
            .recognize(&img, &[])
            .expect_err("over-8192 side must fail on ProcessEngine");
        assert!(
            matches!(p_err, OcrError::InvalidImageSize { width, height } if width == w && height == h),
            "ProcessEngine ({w}x{h}): {p_err:?}"
        );
        let v_err = VisionEngine
            .recognize(&img, &[])
            .expect_err("over-8192 side must fail on VisionEngine");
        assert!(
            matches!(v_err, OcrError::InvalidImageSize { width, height } if width == w && height == h),
            "VisionEngine ({w}x{h}): {v_err:?}"
        );
    }
}

#[test]
#[cfg(all(target_os = "macos", unix))]
fn f9_t1_invalid_image_size_over_10m_pixels_rejected() {
    if !probe_vision_availability().available {
        return;
    }
    let tmp = TempDirGuard::new("f9_10m_bound");
    let spawn_log = tmp.path().join("spawns.log");

    let perl = format!(
        r#"{}
while (1) {{
    my $magic = read_exact(*STDIN, 4);
    last unless defined($magic);
    die "bad magic" unless $magic eq "OCR1";
    my $hlen = unpack("V", read_exact(*STDIN, 4));
    my $hdr = read_exact(*STDIN, $hlen);
    my ($w) = ($hdr =~ /"width":(\d+)/);
    my ($h) = ($hdr =~ /"height":(\d+)/);
    my $expected = $w * $h * 3;
    drain_exact_head_tail(*STDIN, $expected) or die "short read";
    my $reply = "{{\"Lines\":[{{\"text\":\"accepted-$w-$h\",\"confidence\":1.0,\"quad\":{{\"top_left\":[0,0],\"top_right\":[1,0],\"bottom_left\":[0,1],\"bottom_right\":[1,1]}},\"words\":[]}}]}}";
    print STDOUT "OCR1" . pack("V", length($reply)) . $reply;
    STDOUT->flush();
}}
"#,
        perl_frame_preamble(&spawn_log)
    );

    let Some(script) = write_perl_mock_worker(tmp.path(), "bound_worker.sh", &perl) else {
        return;
    };

    let engine = ProcessEngine::with_program(script).with_timeout(Duration::from_secs(10));

    let over = RgbImage::new(2500, 4001);
    let err = engine
        .recognize(&over, &[])
        .expect_err("10_002_500 pixels must be rejected");
    assert!(
        matches!(
            err,
            OcrError::InvalidImageSize {
                width: 2500,
                height: 4001
            }
        ),
        "unexpected error: {err:?}"
    );
    assert!(
        !spawn_log.exists(),
        "rejected image must not spawn worker process"
    );

    let exact_limit = RgbImage::new(2500, 4000);
    let ok = engine
        .recognize(&exact_limit, &[])
        .expect("exact 10_000_000 pixels must be accepted");
    assert_eq!(ok[0].text, "accepted-2500-4000");
}

#[test]
#[cfg(all(target_os = "macos", unix))]
fn f9_t1_odd_dimensions_17x19_and_333x777_raw_stride_safe() {
    if !probe_vision_availability().available {
        return;
    }
    let tmp = TempDirGuard::new("f9_odd_stride");
    let spawn_log = tmp.path().join("spawns.log");

    let perl = format!(
        r#"{}
while (1) {{
    my $magic = read_exact(*STDIN, 4);
    last unless defined($magic);
    my $hlen = unpack("V", read_exact(*STDIN, 4));
    my $hdr = read_exact(*STDIN, $hlen);
    my ($w) = ($hdr =~ /"width":(\d+)/);
    my ($h) = ($hdr =~ /"height":(\d+)/);
    my $expected = $w * $h * 3;
    my ($head, $tail) = drain_exact_head_tail(*STDIN, $expected);
    die "short read" unless defined($head);
    my @p0 = unpack("C3", substr($head, 0, 3));
    my @pn = unpack("C3", substr($tail, -3));
    die "sentinel mismatch ($w x $h)" unless $p0[0] == 7 && $p0[1] == 8 && $p0[2] == 9 && $pn[0] == 240 && $pn[1] == 241 && $pn[2] == 242;
    my $text = "${{w}}x${{h}} ok";
    my $reply = "{{\"Lines\":[{{\"text\":\"$text\",\"confidence\":0.9,\"quad\":{{\"top_left\":[0.1,0.1],\"top_right\":[0.9,0.1],\"bottom_left\":[0.1,0.2],\"bottom_right\":[0.9,0.2]}},\"words\":[{{\"byte_range\":{{\"start\":0,\"end\":" . length("${{w}}x${{h}}") . "}},\"quad\":{{\"top_left\":[0.1,0.1],\"top_right\":[0.5,0.1],\"bottom_left\":[0.1,0.2],\"bottom_right\":[0.5,0.2]}}}}]}}]}}";
    print STDOUT "OCR1" . pack("V", length($reply)) . $reply;
    STDOUT->flush();
}}
"#,
        perl_frame_preamble(&spawn_log)
    );

    let Some(script) = write_perl_mock_worker(tmp.path(), "odd_stride.sh", &perl) else {
        return;
    };

    let engine = ProcessEngine::with_program(script).with_timeout(Duration::from_secs(5));
    for (w, h) in [(17, 19), (333, 777)] {
        let mut img = RgbImage::from_pixel(w, h, image::Rgb([120, 130, 140]));
        img.put_pixel(0, 0, image::Rgb([7, 8, 9]));
        img.put_pixel(w - 1, h - 1, image::Rgb([240, 241, 242]));
        let lines = engine.recognize(&img, &[]).expect("odd stride recognized");
        assert_eq!(lines[0].text, format!("{w}x{h} ok"));
        assert_eq!(lines[0].words.len(), 1);
        assert_eq!(
            &lines[0].text[lines[0].words[0].byte_range.clone()],
            format!("{w}x{h}")
        );
    }
}

#[test]
#[cfg(target_os = "macos")]
fn f9_t2_odd_dimensions_1x1_and_3x5_on_real_ocr_worker_unsupported_lang() {
    if !probe_vision_availability().available {
        return;
    }
    let worker = PathBuf::from(env!("CARGO_BIN_EXE_ocr-worker"));
    let engine = ProcessEngine::with_program(worker);
    for (w, h) in [(1, 1), (3, 5), (17, 19), (333, 777)] {
        let img = RgbImage::from_pixel(w, h, image::Rgb([255, 255, 255]));
        let err = engine
            .recognize(&img, &["zz-INVALID-STRIDE".into()])
            .expect_err("invalid lang must return NoSupportedLanguages");
        assert!(
            matches!(err, OcrError::NoSupportedLanguages),
            "({w}x{h}) unexpected error: {err:?}"
        );
    }
}

#[test]
#[cfg(all(target_os = "macos", unix))]
fn f9_t2_concurrent_threads_share_process_engine_pool_without_desync() {
    if !probe_vision_availability().available {
        return;
    }
    let tmp = TempDirGuard::new("f9_concurrent_pool");
    let spawn_log = tmp.path().join("spawns.log");

    let perl = format!(
        r#"{}
while (1) {{
    my $magic = read_exact(*STDIN, 4);
    last unless defined($magic);
    die "bad magic" unless $magic eq "OCR1";
    my $hlen = unpack("V", read_exact(*STDIN, 4));
    my $hdr = read_exact(*STDIN, $hlen);
    my ($w) = ($hdr =~ /"width":(\d+)/);
    my ($h) = ($hdr =~ /"height":(\d+)/);
    drain_exact_head_tail(*STDIN, $w * $h * 3) or die "short read";
    my $reply = "{{\"Lines\":[{{\"text\":\"${{w}}x${{h}}\",\"confidence\":1.0,\"quad\":{{\"top_left\":[0,0],\"top_right\":[1,0],\"bottom_left\":[0,1],\"bottom_right\":[1,1]}},\"words\":[]}}]}}";
    print STDOUT "OCR1" . pack("V", length($reply)) . $reply;
    STDOUT->flush();
}}
"#,
        perl_frame_preamble(&spawn_log)
    );

    let Some(script) = write_perl_mock_worker(tmp.path(), "concurrent.sh", &perl) else {
        return;
    };

    let engine = std::sync::Arc::new(
        ProcessEngine::with_program(script).with_timeout(Duration::from_secs(10)),
    );
    let dims = [(17u32, 19u32), (33, 41), (51, 29), (65, 37)];

    std::thread::scope(|scope| {
        for &(w, h) in &dims {
            let eng = std::sync::Arc::clone(&engine);
            scope.spawn(move || {
                let img = RgbImage::from_pixel(w, h, image::Rgb([w as u8, h as u8, 42]));
                for iter in 0..4 {
                    let lines = eng
                        .recognize(&img, &[])
                        .unwrap_or_else(|e| panic!("thread ({w}x{h}) iter {iter} failed: {e}"));
                    assert_eq!(lines.len(), 1);
                    assert_eq!(lines[0].text, format!("{w}x{h}"));
                }
            });
        }
    });
}

#[test]
#[cfg(all(target_os = "macos", unix))]
fn f9_t2_unicode_cyrillic_cjk_rtl_lines_and_words_survive_ocr1_json() {
    if !probe_vision_availability().available {
        return;
    }
    let tmp = TempDirGuard::new("f9_utf8_json");
    let spawn_log = tmp.path().join("spawns.log");

    let expected_lines = vec![
        OcrLine {
            text: "Рахунок № 0417".into(),
            confidence: 0.98,
            quad: sample_quad(),
            words: vec![
                OcrWord {
                    byte_range: 0.."Рахунок".len(),
                    quad: sample_quad(),
                },
                OcrWord {
                    byte_range: "Рахунок ".len().."Рахунок №".len(),
                    quad: sample_quad(),
                },
                OcrWord {
                    byte_range: "Рахунок № ".len().."Рахунок № 0417".len(),
                    quad: sample_quad(),
                },
            ],
        },
        OcrLine {
            text: "請求書 漢字".into(),
            confidence: 0.97,
            quad: sample_quad(),
            words: vec![
                OcrWord {
                    byte_range: 0.."請求書".len(),
                    quad: sample_quad(),
                },
                OcrWord {
                    byte_range: "請求書 ".len().."請求書 漢字".len(),
                    quad: sample_quad(),
                },
            ],
        },
        OcrLine {
            text: "فاتورة ٠٤١٧".into(),
            confidence: 0.96,
            quad: sample_quad(),
            words: vec![
                OcrWord {
                    byte_range: 0.."فاتورة".len(),
                    quad: sample_quad(),
                },
                OcrWord {
                    byte_range: "فاتورة ".len().."فاتورة ٠٤١٧".len(),
                    quad: sample_quad(),
                },
            ],
        },
    ];

    let reply_json = serde_json::json!({ "Lines": &expected_lines }).to_string();
    let reply_file = tmp.path().join("utf8_reply.json");
    std::fs::write(&reply_file, &reply_json).expect("write utf8 reply fixture");

    let perl = format!(
        r#"{}
my $reply_file = "{}";
open(my $rf2, "<:raw", $reply_file) or die $!;
local $/;
my $reply = <$rf2>;
close($rf2);

while (1) {{
    my $magic = read_exact(*STDIN, 4);
    last unless defined($magic);
    my $hlen = unpack("V", read_exact(*STDIN, 4));
    my $hdr = read_exact(*STDIN, $hlen);
    my ($w) = ($hdr =~ /"width":(\d+)/);
    my ($h) = ($hdr =~ /"height":(\d+)/);
    drain_exact_head_tail(*STDIN, $w * $h * 3) or die "short read";
    print STDOUT "OCR1" . pack("V", length($reply)) . $reply;
    STDOUT->flush();
}}
"#,
        perl_frame_preamble(&spawn_log),
        reply_file.display()
    );

    let Some(script) = write_perl_mock_worker(tmp.path(), "utf8_worker.sh", &perl) else {
        return;
    };

    let engine = ProcessEngine::with_program(script).with_timeout(Duration::from_secs(5));
    let actual = engine
        .recognize(&RgbImage::new(10, 10), &[])
        .expect("UTF-8 OCR1 reply must deserialize cleanly");
    assert_eq!(actual, expected_lines);
    for line in &actual {
        let joined: Vec<&str> = line
            .words
            .iter()
            .map(|w| &line.text[w.byte_range.clone()])
            .collect();
        assert_eq!(joined.join(" "), line.text);
    }
}

#[test]
#[cfg(all(target_os = "macos", unix))]
fn f9_t2_truncated_or_bad_magic_reply_is_reported_and_worker_reaped() {
    if !probe_vision_availability().available {
        return;
    }
    let tmp = TempDirGuard::new("f9_bad_reply");
    let img = RgbImage::new(4, 4);

    // Subcase A: invalid reply magic ("BAD!")
    let bad_magic_spawns = tmp.path().join("bad_magic.log");
    let bad_magic_perl = format!(
        r#"{}
my $magic = read_exact(*STDIN, 4);
my $hlen = unpack("V", read_exact(*STDIN, 4));
my $hdr = read_exact(*STDIN, $hlen);
my ($w) = ($hdr =~ /"width":(\d+)/);
my ($h) = ($hdr =~ /"height":(\d+)/);
drain_exact_head_tail(*STDIN, $w * $h * 3);
print STDOUT "BAD!" . pack("V", 2) . "{{}}";
STDOUT->flush();
"#,
        perl_frame_preamble(&bad_magic_spawns)
    );
    let Some(bad_magic_script) =
        write_perl_mock_worker(tmp.path(), "bad_magic.sh", &bad_magic_perl)
    else {
        return;
    };
    let engine = ProcessEngine::with_program(bad_magic_script).with_timeout(Duration::from_secs(2));
    let err = engine
        .recognize(&img, &[])
        .expect_err("bad magic must return error");
    assert!(matches!(err, OcrError::Vision(_)), "got: {err:?}");

    // Subcase B: valid magic + length 100, truncated to 5 bytes before EOF
    let trunc_spawns = tmp.path().join("trunc.log");
    let trunc_perl = format!(
        r#"{}
my $magic = read_exact(*STDIN, 4);
my $hlen = unpack("V", read_exact(*STDIN, 4));
my $hdr = read_exact(*STDIN, $hlen);
my ($w) = ($hdr =~ /"width":(\d+)/);
my ($h) = ($hdr =~ /"height":(\d+)/);
drain_exact_head_tail(*STDIN, $w * $h * 3);
print STDOUT "OCR1" . pack("V", 100) . "{{\"Li";
STDOUT->flush();
"#,
        perl_frame_preamble(&trunc_spawns)
    );
    let Some(trunc_script) = write_perl_mock_worker(tmp.path(), "trunc.sh", &trunc_perl) else {
        return;
    };
    let trunc_engine =
        ProcessEngine::with_program(trunc_script).with_timeout(Duration::from_secs(2));
    let t_err = trunc_engine
        .recognize(&img, &[])
        .expect_err("truncated payload must return error");
    assert!(matches!(t_err, OcrError::Vision(_)), "got: {t_err:?}");
}

#[test]
#[cfg(all(target_os = "macos", unix))]
fn f9_t2_oversized_boundary_2550x3300_raw_rgb_ipc_roundtrip() {
    if !probe_vision_availability().available {
        return;
    }
    let tmp = TempDirGuard::new("f9_letter_300dpi");
    let spawn_log = tmp.path().join("spawns.log");

    let perl = format!(
        r#"{}
while (1) {{
    my $magic = read_exact(*STDIN, 4);
    last unless defined($magic);
    my $hlen = unpack("V", read_exact(*STDIN, 4));
    my $hdr = read_exact(*STDIN, $hlen);
    my ($w) = ($hdr =~ /"width":(\d+)/);
    my ($h) = ($hdr =~ /"height":(\d+)/);
    my $expected = $w * $h * 3;
    my ($head, $tail) = drain_exact_head_tail(*STDIN, $expected);
    die "short read on 2550x3300" unless defined($head);
    my @p0 = unpack("C3", substr($head, 0, 3));
    my @pn = unpack("C3", substr($tail, -3));
    die "corner mismatch" unless $p0[0] == 1 && $p0[1] == 2 && $p0[2] == 3 && $pn[0] == 253 && $pn[1] == 254 && $pn[2] == 255;
    my $reply = "{{\"Lines\":[{{\"text\":\"letter-$expected\",\"confidence\":1.0,\"quad\":{{\"top_left\":[0,0],\"top_right\":[1,0],\"bottom_left\":[0,1],\"bottom_right\":[1,1]}},\"words\":[]}}]}}";
    print STDOUT "OCR1" . pack("V", length($reply)) . $reply;
    STDOUT->flush();
}}
"#,
        perl_frame_preamble(&spawn_log)
    );

    let Some(script) = write_perl_mock_worker(tmp.path(), "letter_2550x3300.sh", &perl) else {
        return;
    };

    let mut img = RgbImage::from_pixel(2550, 3300, image::Rgb([245, 245, 245]));
    img.put_pixel(0, 0, image::Rgb([1, 2, 3]));
    img.put_pixel(2549, 3299, image::Rgb([253, 254, 255]));

    let engine = ProcessEngine::with_program(script).with_timeout(Duration::from_secs(10));
    let lines = engine
        .recognize(&img, &[])
        .expect("25.2 MB raw RGB roundtrip must complete without pipe deadlock");
    assert_eq!(lines[0].text, format!("letter-{}", 2550 * 3300 * 3));
}

// ============================================================================
// F11: Native-DPI Cap Contract & Opt-In Accuracy Tradeoffs
// ============================================================================

#[test]
fn f11_t1_ocr_options_partial_json_deserialize_defaults_accurate() {
    let from_empty: OcrOptions = serde_json::from_str("{}").expect("empty object");
    assert_eq!(from_empty.recognition_level, OcrRecognitionLevel::Accurate);
    assert_eq!(from_empty.max_dpi, None);

    let from_dpi_only: OcrOptions = serde_json::from_str(r#"{"maxDpi":180}"#).expect("maxDpi only");
    assert_eq!(
        from_dpi_only.recognition_level,
        OcrRecognitionLevel::Accurate
    );
    assert_eq!(from_dpi_only.max_dpi, Some(180));

    let from_fast_only: OcrOptions =
        serde_json::from_str(r#"{"recognitionLevel":"fast"}"#).expect("fast only");
    assert_eq!(from_fast_only.recognition_level, OcrRecognitionLevel::Fast);
    assert_eq!(from_fast_only.max_dpi, None);

    let avail = OcrAvailability {
        available: true,
        platform_supported: true,
        os_supported: true,
        compute_supported: true,
        reason: None,
        detail: None,
    };
    let avail_json = serde_json::to_string(&avail).expect("serialize availability");
    let avail_back: OcrAvailability =
        serde_json::from_str(&avail_json).expect("deserialize availability");
    assert_eq!(avail_back, avail);
}

#[test]
#[cfg(all(target_os = "macos", unix))]
fn f11_t1_options_accurate_vs_fast_and_max_dpi_forwarded_to_worker() {
    if !probe_vision_availability().available {
        return;
    }
    let tmp = TempDirGuard::new("f11_opts_forward");
    let spawn_log = tmp.path().join("spawns.log");
    let hdr_log = tmp.path().join("headers.log");

    let perl = format!(
        r#"{}
my $hdr_file = "{}";
while (1) {{
    my $magic = read_exact(*STDIN, 4);
    last unless defined($magic);
    my $hlen = unpack("V", read_exact(*STDIN, 4));
    my $hdr = read_exact(*STDIN, $hlen);
    my ($w) = ($hdr =~ /"width":(\d+)/);
    my ($h) = ($hdr =~ /"height":(\d+)/);
    drain_exact_head_tail(*STDIN, $w * $h * 3) or die "short read";
    open(my $hf, ">>", $hdr_file) or die $!;
    print $hf "$hdr\n";
    close($hf);
    my $reply = "{{\"Lines\":[]}}";
    print STDOUT "OCR1" . pack("V", length($reply)) . $reply;
    STDOUT->flush();
}}
"#,
        perl_frame_preamble(&spawn_log),
        hdr_log.display()
    );

    let Some(script) = write_perl_mock_worker(tmp.path(), "opts_worker.sh", &perl) else {
        return;
    };

    let engine = ProcessEngine::with_program(script).with_timeout(Duration::from_secs(5));
    let img = RgbImage::new(4, 4);

    engine
        .recognize_with_options(&img, &["en-US".into()], &OcrOptions::default())
        .expect("accurate default call");
    engine
        .recognize_with_options(
            &img,
            &["en-US".into()],
            &OcrOptions {
                recognition_level: OcrRecognitionLevel::Fast,
                max_dpi: Some(150),
            },
        )
        .expect("fast opt-in call");

    let headers: Vec<serde_json::Value> = std::fs::read_to_string(&hdr_log)
        .expect("read header log")
        .lines()
        .map(|l| serde_json::from_str(l).expect("valid header json"))
        .collect();
    assert_eq!(headers.len(), 2);
    assert_eq!(headers[0]["options"]["recognitionLevel"], "accurate");
    assert!(headers[0]["options"]["maxDpi"].is_null());
    assert_eq!(headers[1]["options"]["recognitionLevel"], "fast");
    assert_eq!(headers[1]["options"]["maxDpi"], 150);
}

#[test]
#[cfg(all(target_os = "macos", unix))]
fn f11_t1_explicit_languages_vs_empty_auto_forwarded_to_worker() {
    if !probe_vision_availability().available {
        return;
    }
    let tmp = TempDirGuard::new("f11_lang_reset");
    let spawn_log = tmp.path().join("spawns.log");
    let hdr_log = tmp.path().join("headers.log");

    let perl = format!(
        r#"{}
my $hdr_file = "{}";
while (1) {{
    my $magic = read_exact(*STDIN, 4);
    last unless defined($magic);
    my $hlen = unpack("V", read_exact(*STDIN, 4));
    my $hdr = read_exact(*STDIN, $hlen);
    my ($w) = ($hdr =~ /"width":(\d+)/);
    my ($h) = ($hdr =~ /"height":(\d+)/);
    drain_exact_head_tail(*STDIN, $w * $h * 3) or die "short read";
    open(my $hf, ">>", $hdr_file) or die $!;
    print $hf "$hdr\n";
    close($hf);
    my $reply = "{{\"Lines\":[]}}";
    print STDOUT "OCR1" . pack("V", length($reply)) . $reply;
    STDOUT->flush();
}}
"#,
        perl_frame_preamble(&spawn_log),
        hdr_log.display()
    );

    let Some(script) = write_perl_mock_worker(tmp.path(), "lang_reset.sh", &perl) else {
        return;
    };

    let engine = ProcessEngine::with_program(script).with_timeout(Duration::from_secs(5));
    let img = RgbImage::new(4, 4);
    let langs_three = ["en-US", "ru-RU", "uk-UA"].map(str::to_owned);

    engine.recognize(&img, &langs_three).expect("3 langs call");
    engine.recognize(&img, &[]).expect("empty auto call");
    engine
        .recognize(&img, &["uk-UA".into()])
        .expect("uk-UA call");

    let headers: Vec<serde_json::Value> = std::fs::read_to_string(&hdr_log)
        .expect("read header log")
        .lines()
        .map(|l| serde_json::from_str(l).expect("valid header json"))
        .collect();
    assert_eq!(headers.len(), 3);
    assert_eq!(
        headers[0]["languages"],
        serde_json::json!(["en-US", "ru-RU", "uk-UA"])
    );
    assert_eq!(headers[1]["languages"], serde_json::json!([]));
    assert_eq!(headers[2]["languages"], serde_json::json!(["uk-UA"]));
    assert_eq!(
        std::fs::read_to_string(&spawn_log)
            .expect("read spawns")
            .lines()
            .count(),
        1,
        "all 3 calls must reuse same warm worker"
    );
}

#[test]
#[cfg(all(target_os = "macos", unix))]
fn f11_t2_process_engine_default_options_match_accurate_contract() {
    if !probe_vision_availability().available {
        return;
    }
    let tmp = TempDirGuard::new("f11_default_contract");
    let spawn_log = tmp.path().join("spawns.log");
    let hdr_log = tmp.path().join("headers.log");

    let perl = format!(
        r#"{}
my $hdr_file = "{}";
while (1) {{
    my $magic = read_exact(*STDIN, 4);
    last unless defined($magic);
    my $hlen = unpack("V", read_exact(*STDIN, 4));
    my $hdr = read_exact(*STDIN, $hlen);
    my ($w) = ($hdr =~ /"width":(\d+)/);
    my ($h) = ($hdr =~ /"height":(\d+)/);
    drain_exact_head_tail(*STDIN, $w * $h * 3) or die "short read";
    open(my $hf, ">>", $hdr_file) or die $!;
    print $hf "$hdr\n";
    close($hf);
    my $reply = "{{\"Lines\":[]}}";
    print STDOUT "OCR1" . pack("V", length($reply)) . $reply;
    STDOUT->flush();
}}
"#,
        perl_frame_preamble(&spawn_log),
        hdr_log.display()
    );

    let Some(script) = write_perl_mock_worker(tmp.path(), "default_contract.sh", &perl) else {
        return;
    };

    let engine = ProcessEngine::with_program(script).with_timeout(Duration::from_secs(5));
    let img = RgbImage::new(5, 7);
    let langs = ["en-US".to_owned(), "uk-UA".to_owned()];

    engine.recognize(&img, &langs).expect("recognize()");
    engine
        .recognize_with_options(&img, &langs, &OcrOptions::default())
        .expect("recognize_with_options(default)");

    let raw_headers: Vec<String> = std::fs::read_to_string(&hdr_log)
        .expect("read headers")
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(raw_headers.len(), 2);
    assert_eq!(raw_headers[0], raw_headers[1]);
}

#[test]
#[cfg(target_os = "macos")]
fn f11_t2_vision_engine_empty_vs_explicit_unsupported_lang_behaviour() {
    if !probe_vision_availability().available {
        return;
    }
    let supported = VisionEngine
        .supported_languages()
        .expect("Vision supported languages");
    assert!(!supported.is_empty(), "expected non-empty language list");
    assert!(
        supported.iter().any(|l| l == "en-US"),
        "expected en-US in {supported:?}"
    );

    let err = VisionEngine
        .recognize_with_options(
            &RgbImage::new(4, 4),
            &["xx-UNSUPPORTED-000".into()],
            &OcrOptions {
                recognition_level: OcrRecognitionLevel::Fast,
                max_dpi: Some(150),
            },
        )
        .expect_err("explicit unsupported language must error");
    assert!(
        matches!(err, OcrError::NoSupportedLanguages),
        "got: {err:?}"
    );

    assert_ne!(OcrRecognitionLevel::Accurate, OcrRecognitionLevel::Fast);
    assert_eq!(
        OcrRecognitionLevel::default(),
        OcrRecognitionLevel::Accurate
    );
}

#[test]
#[cfg(target_os = "macos")]
#[ignore = "runs live Apple Vision models across VisionEngine and ProcessEngine on fixtures/mixed.png"]
fn f11_t2_vision_live_mixed_png_multicall_accurate_vs_fast_and_auto_parity() {
    let avail = probe_vision_availability();
    assert!(avail.available, "Apple Vision unavailable: {avail:?}");

    let image = image::load_from_memory(include_bytes!("fixtures/mixed.png"))
        .expect("decode fixtures/mixed.png")
        .into_rgb8();
    let langs = ["en-US", "ru-RU", "uk-UA"].map(str::to_owned);

    let vision_lines = VisionEngine
        .recognize(&image, &langs)
        .expect("VisionEngine Accurate");

    let worker = PathBuf::from(env!("CARGO_BIN_EXE_ocr-worker"));
    let process = ProcessEngine::with_program(worker);

    // Call 1 & 2: Accurate with 3 explicit languages (cold + warm)
    let proc_acc_1 = process
        .recognize(&image, &langs)
        .expect("ProcessEngine Accurate call 1");
    let proc_acc_2 = process
        .recognize(&image, &langs)
        .expect("ProcessEngine Accurate call 2");

    assert_eq!(vision_lines.len(), 3, "Vision lines: {vision_lines:?}");
    assert_eq!(proc_acc_1.len(), 3, "Proc call 1: {proc_acc_1:?}");
    assert_eq!(proc_acc_2.len(), 3, "Proc call 2: {proc_acc_2:?}");

    let vision_texts: Vec<&str> = vision_lines.iter().map(|l| l.text.as_str()).collect();
    let proc1_texts: Vec<&str> = proc_acc_1.iter().map(|l| l.text.as_str()).collect();
    let proc2_texts: Vec<&str> = proc_acc_2.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(proc1_texts, vision_texts);
    assert_eq!(proc2_texts, vision_texts);

    let word_count = |lines: &[OcrLine]| -> usize { lines.iter().map(|l| l.words.len()).sum() };
    assert_eq!(word_count(&vision_lines), 13);
    assert_eq!(word_count(&proc_acc_1), 13);
    assert_eq!(word_count(&proc_acc_2), 13);

    for line in &proc_acc_1 {
        assert_normalized_quad(line.quad);
        for word in &line.words {
            assert_normalized_quad(word.quad);
        }
    }

    // Call 3: Opt-in Fast mode on same warm worker
    let proc_fast = process
        .recognize_with_options(
            &image,
            &langs,
            &OcrOptions {
                recognition_level: OcrRecognitionLevel::Fast,
                max_dpi: None,
            },
        )
        .expect("ProcessEngine Fast");
    assert_eq!(proc_fast.len(), 3, "Fast lines: {proc_fast:?}");

    // Call 4: Empty language slice resets explicit languages to auto-detect on warm worker
    let proc_auto = process.recognize(&image, &[]).expect("ProcessEngine auto");
    assert_eq!(proc_auto.len(), 3, "Auto lines: {proc_auto:?}");

    // Call 5: Returning to Accurate restores exact Cyrillic/Ukrainian parity
    let proc_acc_3 = process
        .recognize_with_options(
            &image,
            &langs,
            &OcrOptions {
                recognition_level: OcrRecognitionLevel::Accurate,
                max_dpi: None,
            },
        )
        .expect("ProcessEngine Accurate after Fast/auto");
    let proc3_texts: Vec<&str> = proc_acc_3.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(proc3_texts, vision_texts);
    assert_eq!(word_count(&proc_acc_3), 13);

    // Odd non-4-byte-aligned 333x777 synthetic scan (blank white + dark bar) must not crash Vision
    let mut odd_scan = RgbImage::from_pixel(333, 777, image::Rgb([255, 255, 255]));
    for y in 100..120 {
        for x in 40..280 {
            odd_scan.put_pixel(x, y, image::Rgb([20, 20, 20]));
        }
    }
    let odd_res = process
        .recognize(&odd_scan, &langs)
        .expect("333x777 CGImage Vision recognition must succeed");
    assert!(odd_res.len() <= 5);
}
