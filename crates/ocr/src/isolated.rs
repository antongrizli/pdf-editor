//! Apple Vision recognition in pooled worker processes with raw-RGB IPC and timeout safety.
//!
//! Each worker stays warm across multiple requests over a length-prefixed `OCR1` binary pipe
//! protocol, eliminating PNG encode/decode overhead and per-page process spawn latency. If a
//! reused worker or Vision model instance hits an `e5rtError` / `CRImageReaderError` failure or
//! exits unexpectedly, `ProcessEngine` transparently discards that worker and respawns once.

use std::ffi::OsStr;
use std::io::{self, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};

use image::RgbImage;
use serde::{Deserialize, Serialize};

use crate::adapter::validate_image_size;
use crate::{
    unavailable_error, OcrAvailability, OcrEngine, OcrError, OcrLine, OcrOptions, VisionEngine,
};

/// First argument of the worker process.
const WORKER_FLAG: &str = "--ocr-worker";
const FRAME_MAGIC: &[u8; 4] = b"OCR1";
const MAX_HEADER_BYTES: usize = 1_048_576;
const MAX_REPLY_BYTES: usize = 16_777_216;
/// Only a stuck worker should reach this: a first recognition has taken 178 s under load.
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(600);
const TIMEOUT_ENV: &str = "PDF_EDITOR_OCR_TIMEOUT_MS";
const WORKER_BIN_ENV: &str = "PDF_EDITOR_OCR_WORKER";

#[derive(Serialize, Deserialize)]
struct WorkerRequest {
    width: u32,
    height: u32,
    languages: Vec<String>,
    #[serde(default)]
    options: OcrOptions,
}

#[derive(Serialize, Deserialize)]
enum Reply {
    Lines(Vec<OcrLine>),
    NoSupportedLanguages,
    Failed(String),
    Poisoned(String),
}

struct WorkerProcess {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: Option<BufReader<ChildStdout>>,
    requests_served: usize,
    unhealthy: bool,
}

impl WorkerProcess {
    fn kill_and_reap(&mut self) {
        self.unhealthy = true;
        self.stdin.take();
        self.stdout.take();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for WorkerProcess {
    fn drop(&mut self) {
        self.stdin.take();
        self.stdout.take();
        if self.unhealthy {
            let _ = self.child.kill();
            let _ = self.child.wait();
            return;
        }
        match self.child.try_wait() {
            Ok(Some(_)) => {}
            _ => {
                for _ in 0..20 {
                    if matches!(self.child.try_wait(), Ok(Some(_))) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
        }
    }
}

enum CommError {
    Timeout,
    Cancelled,
    Io(OcrError),
}

/// How often a waiting request looks for a cancellation.
const CANCEL_POLL: Duration = Duration::from_millis(50);

/// Runs recognition in a warm worker process pool with bounded timeout and single-retry respawn
/// on worker failure/poisoning.
pub struct ProcessEngine {
    program: PathBuf,
    timeout: Duration,
    idle: Mutex<Vec<WorkerProcess>>,
    max_idle: usize,
}

impl ProcessEngine {
    pub fn new() -> Self {
        Self::with_program(resolve_worker_program())
    }

    pub fn with_program(program: PathBuf) -> Self {
        let max_idle = std::thread::available_parallelism()
            .map(|n| n.get().clamp(1, 4))
            .unwrap_or(2);
        Self {
            program,
            timeout: timeout_from_env().unwrap_or(DEFAULT_TIMEOUT),
            idle: Mutex::new(Vec::new()),
            max_idle,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    fn spawn_worker(&self) -> Result<WorkerProcess, OcrError> {
        let mut child = Command::new(&self.program)
            .arg(WORKER_FLAG)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| OcrError::Vision("could not start the recognition process".into()))?;
        let stdin = child.stdin.take().ok_or_else(stopped)?;
        let stdout = child.stdout.take().ok_or_else(stopped)?;
        Ok(WorkerProcess {
            child,
            stdin: Some(stdin),
            stdout: Some(BufReader::new(stdout)),
            requests_served: 0,
            unhealthy: false,
        })
    }

    fn checkout_worker(&self) -> Result<WorkerProcess, OcrError> {
        loop {
            let maybe_worker = self.idle.lock().unwrap_or_else(|e| e.into_inner()).pop();
            let Some(mut worker) = maybe_worker else {
                break;
            };
            if matches!(worker.child.try_wait(), Ok(None)) {
                return Ok(worker);
            }
            worker.unhealthy = true;
        }
        self.spawn_worker()
    }

    fn checkin_worker(&self, mut worker: WorkerProcess) {
        if worker.unhealthy {
            return;
        }
        let mut idle = self.idle.lock().unwrap_or_else(|e| e.into_inner());
        if idle.len() < self.max_idle {
            idle.push(worker);
        } else {
            drop(idle);
            worker.stdin.take();
        }
    }

    fn execute_on_worker(
        &self,
        worker: &mut WorkerProcess,
        header_json: &[u8],
        raw_rgb: &[u8],
        cancelled: &AtomicBool,
    ) -> Result<Reply, CommError> {
        let mut stdin = worker
            .stdin
            .take()
            .ok_or_else(|| CommError::Io(stopped()))?;
        let mut stdout = worker
            .stdout
            .take()
            .ok_or_else(|| CommError::Io(stopped()))?;

        let header_len = u32::try_from(header_json.len())
            .map_err(|_| CommError::Io(OcrError::Vision("OCR request header too large".into())))?;

        std::thread::scope(|scope| {
            let writer = scope.spawn(|| -> (ChildStdin, io::Result<()>) {
                let res = (|| {
                    stdin.write_all(FRAME_MAGIC)?;
                    stdin.write_all(&header_len.to_le_bytes())?;
                    stdin.write_all(header_json)?;
                    stdin.write_all(raw_rgb)?;
                    stdin.flush()
                })();
                (stdin, res)
            });

            let (tx, rx) = mpsc::sync_channel(1);
            scope.spawn(move || {
                let res = read_reply(&mut stdout);
                let _ = tx.send((stdout, res));
            });

            let started = Instant::now();
            let received = loop {
                if cancelled.load(Ordering::SeqCst) {
                    // Killing it closes both pipes, which ends the reader and writer.
                    worker.kill_and_reap();
                    return Err(CommError::Cancelled);
                }
                let left = self.timeout.saturating_sub(started.elapsed());
                match rx.recv_timeout(left.min(CANCEL_POLL)) {
                    Err(mpsc::RecvTimeoutError::Timeout) if !left.is_zero() => {}
                    other => break other,
                }
            };
            match received {
                Ok((stdout_back, reply_res)) => {
                    worker.stdout = Some(stdout_back);
                    match writer.join() {
                        Ok((stdin_back, write_res)) => {
                            worker.stdin = Some(stdin_back);
                            if write_res.is_err() {
                                worker.unhealthy = true;
                                if reply_res.is_err() {
                                    return Err(CommError::Io(stopped()));
                                }
                            }
                        }
                        Err(_) => {
                            worker.unhealthy = true;
                            return Err(CommError::Io(stopped()));
                        }
                    }
                    reply_res.map_err(CommError::Io)
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    worker.kill_and_reap();
                    Err(CommError::Timeout)
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    worker.kill_and_reap();
                    Err(CommError::Io(stopped()))
                }
            }
        })
    }
}

impl Default for ProcessEngine {
    fn default() -> Self {
        Self::new()
    }
}

fn timeout_from_env() -> Option<Duration> {
    std::env::var(TIMEOUT_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|&ms| ms > 0)
        .map(Duration::from_millis)
}

fn resolve_worker_program() -> PathBuf {
    if let Ok(explicit) = std::env::var(WORKER_BIN_ENV) {
        let trimmed = explicit.trim();
        if !trimmed.is_empty() {
            let path = PathBuf::from(trimmed);
            if path.is_file() {
                return path;
            }
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            let sibling = exe_dir.join("ocr-worker");
            if sibling.is_file() {
                return sibling;
            }
            if exe_dir.file_name() == Some(OsStr::new("deps")) {
                if let Some(parent_worker) = exe_dir.parent().map(|p| p.join("ocr-worker")) {
                    if parent_worker.is_file() {
                        return parent_worker;
                    }
                }
            }
        }
        return exe;
    }
    PathBuf::new()
}

fn stopped() -> OcrError {
    OcrError::Vision("the recognition process stopped unexpectedly".into())
}

fn is_poisoned_vision_error(msg: &str) -> bool {
    msg.contains("e5rtError") || msg.contains("CRImageReaderError")
}

impl OcrEngine for ProcessEngine {
    fn supported_languages(&self) -> Result<Vec<String>, OcrError> {
        let avail = self.availability();
        if !avail.available {
            return Err(unavailable_error(avail));
        }
        // Listing languages does not load a recognition model, so it is safe in this process.
        VisionEngine.supported_languages()
    }

    fn availability(&self) -> OcrAvailability {
        crate::probe_vision_availability()
    }

    fn recognize(&self, image: &RgbImage, languages: &[String]) -> Result<Vec<OcrLine>, OcrError> {
        self.recognize_with_options(image, languages, &OcrOptions::default())
    }

    fn recognize_with_options(
        &self,
        image: &RgbImage,
        languages: &[String],
        options: &OcrOptions,
    ) -> Result<Vec<OcrLine>, OcrError> {
        self.recognize_cancellable(image, languages, options, &AtomicBool::new(false))
    }

    fn recognize_cancellable(
        &self,
        image: &RgbImage,
        languages: &[String],
        options: &OcrOptions,
        cancelled: &AtomicBool,
    ) -> Result<Vec<OcrLine>, OcrError> {
        let avail = self.availability();
        if !avail.available {
            return Err(unavailable_error(avail));
        }
        validate_image_size(image.width(), image.height())?;

        let req = WorkerRequest {
            width: image.width(),
            height: image.height(),
            languages: languages.to_vec(),
            options: options.clone(),
        };
        let header_json = serde_json::to_vec(&req)
            .map_err(|e| OcrError::Vision(format!("failed to encode OCR request: {e}")))?;
        if header_json.len() > MAX_HEADER_BYTES {
            return Err(OcrError::Vision("OCR request header exceeds limit".into()));
        }
        let raw_rgb = image.as_raw();

        let mut worker = self.checkout_worker()?;
        let mut retried = false;
        loop {
            let was_reused = worker.requests_served > 0;
            match self.execute_on_worker(&mut worker, &header_json, raw_rgb, cancelled) {
                Ok(Reply::Lines(lines)) => {
                    worker.requests_served += 1;
                    self.checkin_worker(worker);
                    return Ok(lines);
                }
                Ok(Reply::NoSupportedLanguages) => {
                    worker.requests_served += 1;
                    self.checkin_worker(worker);
                    return Err(OcrError::NoSupportedLanguages);
                }
                Ok(Reply::Poisoned(msg)) => {
                    worker.kill_and_reap();
                    if !retried {
                        retried = true;
                        worker = self.spawn_worker()?;
                        continue;
                    }
                    return Err(OcrError::Vision(msg));
                }
                Ok(Reply::Failed(msg)) => {
                    worker.kill_and_reap();
                    if was_reused && !retried {
                        retried = true;
                        worker = self.spawn_worker()?;
                        continue;
                    }
                    return Err(OcrError::Vision(msg));
                }
                Err(CommError::Cancelled) => {
                    return Err(OcrError::Vision("recognition was cancelled".into()));
                }
                Err(CommError::Timeout) => {
                    return Err(OcrError::Vision(format!(
                        "Apple Vision recognition timed out after {:.1}s",
                        self.timeout.as_secs_f64()
                    )));
                }
                Err(CommError::Io(err)) => {
                    worker.kill_and_reap();
                    if was_reused && !retried {
                        retried = true;
                        worker = self.spawn_worker()?;
                        continue;
                    }
                    return Err(err);
                }
            }
        }
    }
}

/// Serves recognition requests when this process was started as a worker; returns whether it
/// did, in which case the caller should exit instead of starting the application.
pub fn run_worker_if_requested() -> bool {
    if std::env::args().nth(1).as_deref() != Some(WORKER_FLAG) {
        return false;
    }
    let mut stdin = std::io::stdin().lock();
    let mut stdout = std::io::stdout().lock();
    let session = crate::vision::VisionSession::new();
    serve_loop(&mut stdin, &mut stdout, &session);
    true
}

fn serve_loop(input: &mut impl Read, output: &mut impl Write, engine: &impl OcrEngine) {
    let mut raw_rgb = Vec::new();
    loop {
        match read_magic_or_eof(input) {
            Ok(false) => break,
            Ok(true) => {}
            Err(msg) => {
                let _ = write_reply(output, &Reply::Failed(msg));
                break;
            }
        }
        let reply = serve_frame_body(input, engine, &mut raw_rgb);
        let fatal = matches!(reply, Reply::Poisoned(_))
            || matches!(&reply, Reply::Failed(m) if m.starts_with("protocol error:"));
        if write_reply(output, &reply).is_err() || fatal {
            break;
        }
    }
}

fn serve_frame_body(
    input: &mut impl Read,
    engine: &impl OcrEngine,
    raw_rgb: &mut Vec<u8>,
) -> Reply {
    let mut len_buf = [0u8; 4];
    if input.read_exact(&mut len_buf).is_err() {
        return Reply::Failed("protocol error: could not read OCR request header length".into());
    }
    let header_len = u32::from_le_bytes(len_buf) as usize;
    if header_len == 0 || header_len > MAX_HEADER_BYTES {
        return Reply::Failed("protocol error: invalid OCR request header length".into());
    }
    let mut header_bytes = vec![0u8; header_len];
    if input.read_exact(&mut header_bytes).is_err() {
        return Reply::Failed("protocol error: could not read OCR request header".into());
    }
    let req: WorkerRequest = match serde_json::from_slice(&header_bytes) {
        Ok(r) => r,
        Err(error) => {
            return Reply::Failed(format!("protocol error: invalid OCR request JSON: {error}"))
        }
    };
    if let Err(err) = validate_image_size(req.width, req.height) {
        return Reply::Failed(format!("protocol error: {err}"));
    }
    let byte_len = (req.width as usize) * (req.height as usize) * 3;
    raw_rgb.resize(byte_len, 0);
    if input.read_exact(raw_rgb).is_err() {
        return Reply::Failed("protocol error: could not read raw RGB image bytes".into());
    }

    let owned = std::mem::take(raw_rgb);
    let Some(image) = RgbImage::from_raw(req.width, req.height, owned) else {
        return Reply::Failed("protocol error: raw RGB buffer size mismatch".into());
    };
    let result = engine.recognize_with_options(&image, &req.languages, &req.options);
    *raw_rgb = image.into_raw();

    match result {
        Ok(lines) => Reply::Lines(lines),
        Err(OcrError::NoSupportedLanguages) => Reply::NoSupportedLanguages,
        Err(OcrError::Vision(msg)) if is_poisoned_vision_error(&msg) => Reply::Poisoned(msg),
        Err(error) => Reply::Failed(error.to_string()),
    }
}

fn read_magic_or_eof(input: &mut impl Read) -> Result<bool, String> {
    let mut magic = [0u8; 4];
    let mut read = 0usize;
    while read < 4 {
        match input.read(&mut magic[read..]) {
            Ok(0) if read == 0 => return Ok(false),
            Ok(0) => return Err("protocol error: truncated OCR frame magic".into()),
            Ok(n) => read += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(format!("protocol error: {e}")),
        }
    }
    if &magic != FRAME_MAGIC {
        return Err("protocol error: invalid OCR frame magic".into());
    }
    Ok(true)
}

fn write_reply(output: &mut impl Write, reply: &Reply) -> io::Result<()> {
    let json = serde_json::to_vec(reply)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
    let len = u32::try_from(json.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "reply too large"))?;
    output.write_all(FRAME_MAGIC)?;
    output.write_all(&len.to_le_bytes())?;
    output.write_all(&json)?;
    output.flush()
}

fn read_reply(input: &mut impl Read) -> Result<Reply, OcrError> {
    let mut magic = [0u8; 4];
    input.read_exact(&mut magic).map_err(|_| stopped())?;
    if &magic != FRAME_MAGIC {
        return Err(stopped());
    }
    let mut len_buf = [0u8; 4];
    input.read_exact(&mut len_buf).map_err(|_| stopped())?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len == 0 || len > MAX_REPLY_BYTES {
        return Err(stopped());
    }
    let mut payload = vec![0u8; len];
    input.read_exact(&mut payload).map_err(|_| stopped())?;
    serde_json::from_slice(&payload).map_err(|_| stopped())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{OcrQuad, OcrRecognitionLevel, OcrWord, FORCE_VISION_UNAVAILABLE_ENV};
    use std::io::Cursor;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Fixed {
        result: Result<Vec<OcrLine>, fn() -> OcrError>,
        expected_level: OcrRecognitionLevel,
    }

    impl OcrEngine for Fixed {
        fn supported_languages(&self) -> Result<Vec<String>, OcrError> {
            Ok(Vec::new())
        }

        fn recognize(
            &self,
            image: &RgbImage,
            languages: &[String],
        ) -> Result<Vec<OcrLine>, OcrError> {
            assert_eq!((image.width(), image.height()), (3, 2));
            assert_eq!(languages, ["uk-UA"]);
            self.result.clone().map_err(|make| make())
        }

        fn recognize_with_options(
            &self,
            image: &RgbImage,
            languages: &[String],
            options: &OcrOptions,
        ) -> Result<Vec<OcrLine>, OcrError> {
            assert_eq!(options.recognition_level, self.expected_level);
            self.recognize(image, languages)
        }
    }

    struct LegacyOnly;

    impl OcrEngine for LegacyOnly {
        fn supported_languages(&self) -> Result<Vec<String>, OcrError> {
            Ok(vec!["en-US".into()])
        }

        fn recognize(
            &self,
            _image: &RgbImage,
            _languages: &[String],
        ) -> Result<Vec<OcrLine>, OcrError> {
            Ok(Vec::new())
        }
    }

    fn encode_request_frame(
        width: u32,
        height: u32,
        languages: &[&str],
        options: &OcrOptions,
    ) -> Vec<u8> {
        let mut frame = Vec::new();
        let req = WorkerRequest {
            width,
            height,
            languages: languages.iter().map(|s| (*s).to_owned()).collect(),
            options: options.clone(),
        };
        let hdr = serde_json::to_vec(&req).unwrap();
        frame.extend_from_slice(FRAME_MAGIC);
        frame.extend_from_slice(&(hdr.len() as u32).to_le_bytes());
        frame.extend_from_slice(&hdr);
        frame.extend(vec![128u8; (width as usize) * (height as usize) * 3]);
        frame
    }

    fn quad() -> OcrQuad {
        OcrQuad {
            top_left: [0.1, 0.2],
            top_right: [0.9, 0.2],
            bottom_left: [0.1, 0.3],
            bottom_right: [0.9, 0.3],
        }
    }

    fn decode_all_replies(bytes: &[u8]) -> Vec<Reply> {
        let mut cur = Cursor::new(bytes);
        let mut out = Vec::new();
        while (cur.position() as usize) < bytes.len() {
            out.push(read_reply(&mut cur).unwrap());
        }
        out
    }

    #[test]
    fn legacy_engine_trait_default_methods_work() {
        let legacy = LegacyOnly;
        let img = RgbImage::new(2, 2);
        let res = legacy
            .recognize_with_options(&img, &[], &OcrOptions::default())
            .unwrap();
        assert!(res.is_empty());
        let _ = legacy.availability();
    }

    #[test]
    fn lines_and_options_survive_the_worker_reply() {
        let line = OcrLine {
            text: "Рахунок 0417".into(),
            confidence: 0.5,
            quad: quad(),
            words: vec![OcrWord {
                byte_range: 0..14,
                quad: quad(),
            }],
        };
        let engine = Fixed {
            result: Ok(vec![line.clone()]),
            expected_level: OcrRecognitionLevel::Fast,
        };
        let opts = OcrOptions {
            recognition_level: OcrRecognitionLevel::Fast,
            max_dpi: Some(150),
        };
        let frame = encode_request_frame(3, 2, &["uk-UA"], &opts);
        let mut out = Vec::new();
        serve_loop(&mut frame.as_slice(), &mut out, &engine);
        let replies = decode_all_replies(&out);
        assert_eq!(replies.len(), 1);
        let Reply::Lines(lines) = &replies[0] else {
            panic!("expected lines")
        };
        assert_eq!(lines, &[line]);
    }

    #[test]
    fn language_poisoned_and_protocol_failures_keep_their_meaning() {
        let opts = OcrOptions::default();
        let frame = encode_request_frame(3, 2, &["uk-UA"], &opts);

        let none = Fixed {
            result: Err(|| OcrError::NoSupportedLanguages),
            expected_level: OcrRecognitionLevel::Accurate,
        };
        let mut out = Vec::new();
        serve_loop(&mut frame.as_slice(), &mut out, &none);
        assert!(matches!(
            decode_all_replies(&out).as_slice(),
            [Reply::NoSupportedLanguages]
        ));

        let failed = Fixed {
            result: Err(|| OcrError::Vision("boom".into())),
            expected_level: OcrRecognitionLevel::Accurate,
        };
        let mut out = Vec::new();
        serve_loop(&mut frame.as_slice(), &mut out, &failed);
        let replies = decode_all_replies(&out);
        assert!(matches!(&replies[0], Reply::Failed(m) if m.contains("boom")));

        let poisoned = Fixed {
            result: Err(|| OcrError::Vision("e5rtError: buffer exhausted".into())),
            expected_level: OcrRecognitionLevel::Accurate,
        };
        let mut out = Vec::new();
        serve_loop(&mut frame.as_slice(), &mut out, &poisoned);
        let replies = decode_all_replies(&out);
        assert!(matches!(&replies[0], Reply::Poisoned(m) if m.contains("e5rtError")));

        let mut bad_out = Vec::new();
        serve_loop(&mut b"NOT1".as_slice(), &mut bad_out, &failed);
        let bad_replies = decode_all_replies(&bad_out);
        assert!(
            matches!(&bad_replies[0], Reply::Failed(m) if m.contains("invalid OCR frame magic"))
        );
    }

    #[test]
    fn warm_worker_loop_serves_multiple_frames_without_desync() {
        struct SeqEngine(AtomicUsize);
        impl OcrEngine for SeqEngine {
            fn supported_languages(&self) -> Result<Vec<String>, OcrError> {
                Ok(Vec::new())
            }
            fn recognize(
                &self,
                _img: &RgbImage,
                _langs: &[String],
            ) -> Result<Vec<OcrLine>, OcrError> {
                match self.0.fetch_add(1, Ordering::Relaxed) {
                    0 => Ok(vec![OcrLine {
                        text: "page1".into(),
                        confidence: 0.9,
                        quad: quad(),
                        words: Vec::new(),
                    }]),
                    1 => Err(OcrError::NoSupportedLanguages),
                    _ => Ok(vec![OcrLine {
                        text: "page3".into(),
                        confidence: 0.9,
                        quad: quad(),
                        words: Vec::new(),
                    }]),
                }
            }
        }

        let mut stream = Vec::new();
        stream.extend(encode_request_frame(
            3,
            2,
            &["en-US"],
            &OcrOptions::default(),
        ));
        stream.extend(encode_request_frame(3, 2, &["bad"], &OcrOptions::default()));
        stream.extend(encode_request_frame(
            3,
            2,
            &["en-US"],
            &OcrOptions::default(),
        ));

        let mut out = Vec::new();
        serve_loop(
            &mut stream.as_slice(),
            &mut out,
            &SeqEngine(AtomicUsize::new(0)),
        );
        let replies = decode_all_replies(&out);
        assert_eq!(replies.len(), 3);
        assert!(matches!(&replies[0], Reply::Lines(l) if l[0].text == "page1"));
        assert!(matches!(&replies[1], Reply::NoSupportedLanguages));
        assert!(matches!(&replies[2], Reply::Lines(l) if l[0].text == "page3"));
    }

    #[test]
    fn a_missing_worker_is_reported_not_panicked() {
        let _guard = crate::tests::ENV_LOCK.lock().unwrap();
        let engine = ProcessEngine::with_program(PathBuf::from("/nonexistent/worker"));
        let error = engine.recognize(&RgbImage::new(4, 4), &[]).unwrap_err();
        assert!(error.to_string().contains("could not start"));
    }

    #[test]
    fn unavailable_vision_short_circuits_process_engine_without_spawning() {
        let _guard = crate::tests::ENV_LOCK.lock().unwrap();
        struct ResetEnv;
        impl Drop for ResetEnv {
            fn drop(&mut self) {
                std::env::remove_var(FORCE_VISION_UNAVAILABLE_ENV);
            }
        }
        let _reset = ResetEnv;

        std::env::set_var(FORCE_VISION_UNAVAILABLE_ENV, "compute");
        let engine = ProcessEngine::with_program(PathBuf::from("/nonexistent/worker"));
        let avail = engine.availability();
        assert!(!avail.available);
        assert!(!avail.compute_supported);

        let err = engine.recognize(&RgbImage::new(4, 4), &[]).unwrap_err();
        assert!(
            !err.to_string().contains("could not start"),
            "unexpected spawn attempt: {err}"
        );
        assert!(err.to_string().contains("compute"));

        let lang_err = engine.supported_languages().unwrap_err();
        assert!(lang_err.to_string().contains("compute"));
    }

    #[test]
    fn hung_worker_is_killed_and_reaped_on_timeout() {
        let dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!("ocr_timeout_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let script_path = dir.join("hang_worker.sh");
        // `exec /bin/sleep 10` replaces the shell so killing the child kills sleep directly
        // while ignoring the `--ocr-worker` argument passed by ProcessEngine.
        std::fs::write(&script_path, "#!/bin/sh\nexec /bin/sleep 10\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&script_path, perms).unwrap();
        }

        let engine =
            ProcessEngine::with_program(script_path).with_timeout(Duration::from_millis(120));
        let t0 = std::time::Instant::now();
        let err = engine.recognize(&RgbImage::new(4, 4), &[]).unwrap_err();
        let elapsed = t0.elapsed();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(err.to_string().contains("timed out"), "got: {err}");
        assert!(
            elapsed < Duration::from_secs(8),
            "timeout took too long: {elapsed:?}"
        );
    }

    #[test]
    #[cfg(unix)]
    fn cancelling_kills_the_worker_without_waiting_for_the_timeout() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::{AtomicBool, Ordering};
        let _guard = crate::tests::ENV_LOCK.lock().unwrap();
        let dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!("ocr_cancel_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("hang_worker.sh");
        std::fs::write(&script, "#!/bin/sh\nexec /bin/sleep 20\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let engine = ProcessEngine::with_program(script);
        let cancelled = AtomicBool::new(false);
        let started = std::time::Instant::now();
        let result = std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(200));
                cancelled.store(true, Ordering::SeqCst);
            });
            engine.recognize_cancellable(
                &RgbImage::new(4, 4),
                &[],
                &OcrOptions::default(),
                &cancelled,
            )
        });
        let _ = std::fs::remove_dir_all(&dir);
        assert!(result.unwrap_err().to_string().contains("cancelled"));
        assert!(started.elapsed() < Duration::from_secs(8));
    }

    /// A first recognition after an install has taken 178 s under load.
    #[test]
    fn the_default_timeout_outlasts_a_cold_first_recognition() {
        assert!(DEFAULT_TIMEOUT >= Duration::from_secs(600));
    }

    #[test]
    fn poisoned_or_crashed_warm_worker_respawns_once_while_no_supported_languages_does_not_retry() {
        let _guard = crate::tests::ENV_LOCK.lock().unwrap();
        let dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!("ocr_respawn_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let counter_path = dir.join("spawns.txt");
        let script_path = dir.join("mock_worker.sh");

        // Uses /usr/bin/perl if present (standard on macOS) to speak binary OCR1 framing
        // and simulate: spawn #1 returns Ok then Poisoned; spawn #2 returns Ok then NoSupportedLanguages.
        let perl_ok = std::path::Path::new("/usr/bin/perl").exists();
        if !perl_ok {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }

        let script = format!(
            r#"#!/bin/sh
exec /usr/bin/perl -e '
use strict;
use warnings;
binmode(STDIN);
binmode(STDOUT);
my $counter_file = "{counter}";
open(my $cf, ">>", $counter_file) or die $!;
print $cf "spawn\n";
close($cf);
open(my $rf, "<", $counter_file) or die $!;
my @lines = <$rf>;
close($rf);
my $spawn_num = scalar(@lines);
my $req_idx = 0;

while (1) {{
    my $magic;
    my $n = read(STDIN, $magic, 4);
    last if !defined($n) || $n == 0;
    die "bad magic" unless $n == 4 && $magic eq "OCR1";
    read(STDIN, my $len_bytes, 4) == 4 or die;
    my $hlen = unpack("V", $len_bytes);
    read(STDIN, my $hdr, $hlen) == $hlen or die;
    my ($w) = ($hdr =~ /"width":(\d+)/);
    my ($h) = ($hdr =~ /"height":(\d+)/);
    my $img_bytes = $w * $h * 3;
    read(STDIN, my $img, $img_bytes) == $img_bytes or die;
    $req_idx++;

    my $reply;
    if ($spawn_num == 1 && $req_idx == 1) {{
        $reply = "{{\"Lines\":[{{\"text\":\"first\",\"confidence\":1.0,\"quad\":{{\"top_left\":[0,0],\"top_right\":[1,0],\"bottom_left\":[0,1],\"bottom_right\":[1,1]}},\"words\":[]}}]}}";
    }} elsif ($spawn_num == 1 && $req_idx == 2) {{
        $reply = "{{\"Poisoned\":\"e5rtError simulated\"}}";
    }} elsif ($spawn_num == 2 && $req_idx == 1) {{
        $reply = "{{\"Lines\":[{{\"text\":\"respawned\",\"confidence\":1.0,\"quad\":{{\"top_left\":[0,0],\"top_right\":[1,0],\"bottom_left\":[0,1],\"bottom_right\":[1,1]}},\"words\":[]}}]}}";
    }} else {{
        $reply = "\"NoSupportedLanguages\"";
    }}
    print STDOUT "OCR1" . pack("V", length($reply)) . $reply;
    STDOUT->flush();
    last if $spawn_num == 1 && $req_idx == 2;
}}
'
"#,
            counter = counter_path.display()
        );
        std::fs::write(&script_path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&script_path, perms).unwrap();
        }

        let engine = ProcessEngine::with_program(script_path).with_timeout(Duration::from_secs(5));
        let img = RgbImage::new(2, 2);

        // Call 1: spawns worker #1 -> "first"
        let r1 = engine.recognize(&img, &[]).unwrap();
        assert_eq!(r1[0].text, "first");

        // Call 2: reuses worker #1 -> gets Poisoned -> respawns worker #2 -> "respawned"
        let r2 = engine.recognize(&img, &[]).unwrap();
        assert_eq!(r2[0].text, "respawned");

        // Call 3: reuses worker #2 -> gets NoSupportedLanguages -> does NOT respawn
        let r3 = engine.recognize(&img, &["bad".into()]).unwrap_err();
        assert!(matches!(r3, OcrError::NoSupportedLanguages));

        let spawns = std::fs::read_to_string(&counter_path).unwrap();
        assert_eq!(
            spawns.lines().count(),
            2,
            "expected exactly 2 spawns, got:\n{spawns}"
        );

        drop(engine);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn engines_and_options_are_send_and_sync() {
        fn assert_send_sync<T: Send + Sync>() {}
        assert_send_sync::<ProcessEngine>();
        assert_send_sync::<VisionEngine>();
        assert_send_sync::<OcrOptions>();
        assert_send_sync::<OcrAvailability>();
    }

    #[test]
    fn resolve_worker_program_honors_existing_override_and_ignores_missing() {
        let _guard = crate::tests::ENV_LOCK.lock().unwrap();
        struct ResetEnv;
        impl Drop for ResetEnv {
            fn drop(&mut self) {
                std::env::remove_var(WORKER_BIN_ENV);
            }
        }
        let _reset = ResetEnv;

        let self_exe = std::env::current_exe().unwrap();
        std::env::set_var(WORKER_BIN_ENV, &self_exe);
        assert_eq!(resolve_worker_program(), self_exe);

        std::env::set_var(WORKER_BIN_ENV, "/nonexistent/does_not_exist_ocr_worker");
        let resolved = resolve_worker_program();
        assert_ne!(
            resolved,
            PathBuf::from("/nonexistent/does_not_exist_ocr_worker")
        );
    }

    #[test]
    fn unexpected_eof_on_reused_warm_worker_respawns_once() {
        let _guard = crate::tests::ENV_LOCK.lock().unwrap();
        if !std::path::Path::new("/usr/bin/perl").exists() {
            return;
        }
        let dir = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .join(format!("ocr_eof_respawn_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let counter_path = dir.join("spawns.txt");
        let script_path = dir.join("eof_worker.sh");

        let script = format!(
            r#"#!/bin/sh
exec /usr/bin/perl -e '
use strict;
use warnings;
binmode(STDIN);
binmode(STDOUT);
my $counter_file = "{counter}";
open(my $cf, ">>", $counter_file) or die $!;
print $cf "spawn\n";
close($cf);
open(my $rf, "<", $counter_file) or die $!;
my @lines = <$rf>;
close($rf);
my $spawn_num = scalar(@lines);
my $req_idx = 0;

while (1) {{
    my $magic;
    my $n = read(STDIN, $magic, 4);
    last if !defined($n) || $n == 0;
    die "bad magic" unless $n == 4 && $magic eq "OCR1";
    read(STDIN, my $len_bytes, 4) == 4 or die;
    my $hlen = unpack("V", $len_bytes);
    read(STDIN, my $hdr, $hlen) == $hlen or die;
    my ($w) = ($hdr =~ /"width":(\d+)/);
    my ($h) = ($hdr =~ /"height":(\d+)/);
    my $img_bytes = $w * $h * 3;
    read(STDIN, my $img, $img_bytes) == $img_bytes or die;
    $req_idx++;

    if ($spawn_num == 1 && $req_idx == 2) {{
        exit 0;
    }}
    my $text = ($spawn_num == 1) ? "warm1" : "recovered";
    my $reply = "{{\"Lines\":[{{\"text\":\"$text\",\"confidence\":1.0,\"quad\":{{\"top_left\":[0,0],\"top_right\":[1,0],\"bottom_left\":[0,1],\"bottom_right\":[1,1]}},\"words\":[]}}]}}";
    print STDOUT "OCR1" . pack("V", length($reply)) . $reply;
    STDOUT->flush();
}}
'
"#,
            counter = counter_path.display()
        );
        std::fs::write(&script_path, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&script_path).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&script_path, perms).unwrap();
        }

        let engine = ProcessEngine::with_program(script_path).with_timeout(Duration::from_secs(5));
        let img = RgbImage::new(2, 2);

        let r1 = engine.recognize(&img, &[]).unwrap();
        assert_eq!(r1[0].text, "warm1");

        // Call 2 hits EOF on reused worker -> respawns once -> "recovered"
        let r2 = engine.recognize(&img, &[]).unwrap();
        assert_eq!(r2[0].text, "recovered");

        let spawns = std::fs::read_to_string(&counter_path).unwrap();
        assert_eq!(
            spawns.lines().count(),
            2,
            "expected 2 spawns, got:\n{spawns}"
        );

        drop(engine);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_image_size_short_circuits_and_is_rejected_by_worker_protocol() {
        let _guard = crate::tests::ENV_LOCK.lock().unwrap();
        let engine = ProcessEngine::with_program(PathBuf::from("/nonexistent/worker"));
        let err = engine.recognize(&RgbImage::new(0, 4), &[]).unwrap_err();
        assert!(
            matches!(
                err,
                OcrError::InvalidImageSize {
                    width: 0,
                    height: 4
                }
            ),
            "{err}"
        );

        // Oversized dimensions sent over wire must be rejected before allocating pixel buffer.
        let mut frame = Vec::new();
        let hdr = serde_json::to_vec(&WorkerRequest {
            width: 8193,
            height: 1,
            languages: Vec::new(),
            options: OcrOptions::default(),
        })
        .unwrap();
        frame.extend_from_slice(FRAME_MAGIC);
        frame.extend_from_slice(&(hdr.len() as u32).to_le_bytes());
        frame.extend_from_slice(&hdr);

        let mut out = Vec::new();
        let reject = Fixed {
            result: Err(|| OcrError::Vision("should not run".into())),
            expected_level: OcrRecognitionLevel::Accurate,
        };
        serve_loop(&mut frame.as_slice(), &mut out, &reject);
        let replies = decode_all_replies(&out);
        assert_eq!(replies.len(), 1);
        assert!(matches!(&replies[0], Reply::Failed(m) if m.contains("protocol error:")));
    }

    #[test]
    fn timeout_env_override_is_parsed_cleanly() {
        let _guard = crate::tests::ENV_LOCK.lock().unwrap();
        struct ResetEnv;
        impl Drop for ResetEnv {
            fn drop(&mut self) {
                std::env::remove_var(TIMEOUT_ENV);
            }
        }
        let _reset = ResetEnv;

        std::env::set_var(TIMEOUT_ENV, "2500");
        assert_eq!(timeout_from_env(), Some(Duration::from_millis(2500)));

        std::env::set_var(TIMEOUT_ENV, "0");
        assert_eq!(timeout_from_env(), None);

        std::env::set_var(TIMEOUT_ENV, "invalid");
        assert_eq!(timeout_from_env(), None);
    }
}
