//! A path that was a regular file when it was granted can be swapped for a FIFO or a
//! directory before the worker loads it. Loading must refuse such a path promptly: opening
//! a FIFO with no writer blocks, and the single PDFium worker serves every window.
//! Own test binary so a regression hangs only these tests, not the shared worker of others.
mod common;

use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Duration;

use pdf_core::{CoreError, CoreResult, DocInfo};
use tempfile::TempDir;

/// Runs `f` on its own thread; panics if it does not return within a few seconds.
fn promptly<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    rx.recv_timeout(Duration::from_secs(5))
        .expect("the call blocked instead of refusing the path")
}

#[cfg(unix)]
fn fifo_in(dir: &TempDir) -> PathBuf {
    let fifo = dir.path().join("swapped.pdf");
    assert!(std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap()
        .success());
    fifo
}

fn dir_in(dir: &TempDir) -> PathBuf {
    let d = dir.path().join("folder.pdf");
    std::fs::create_dir(&d).unwrap();
    d
}

fn assert_not_a_file(r: CoreResult<DocInfo>, path: &Path) {
    match r {
        Err(CoreError::Io(msg)) => assert!(
            msg.contains("not a regular file") && msg.contains(&path.display().to_string()),
            "unexpected message: {msg}"
        ),
        other => panic!("expected a not-a-regular-file error, got {other:?}"),
    }
}

fn open_promptly(path: PathBuf) -> CoreResult<DocInfo> {
    promptly(move || common::worker().open(path, None))
}

/// Every worker call runs inside `promptly`, so a regressed check makes the test fail after
/// the timeout instead of hanging the binary (a blocked worker would never answer `close`).
fn insert_promptly(source: PathBuf) -> CoreResult<DocInfo> {
    promptly(move || {
        let w = common::worker();
        let d = w.open(common::fixture("three_pages.pdf"), None).unwrap().id;
        let r = w.insert_pages_from_file(d, 3, source, None);
        let info = w.info(d).unwrap();
        assert!(
            info.pages.len() == 3 && !info.dirty,
            "document changed: {info:?}"
        );
        w.close(d).unwrap();
        r
    })
}

#[cfg(unix)]
#[test]
fn open_refuses_a_fifo_without_blocking() {
    let dir = TempDir::new().unwrap();
    let fifo = fifo_in(&dir);
    assert_not_a_file(open_promptly(fifo.clone()), &fifo);
}

#[test]
fn open_refuses_a_directory() {
    let dir = TempDir::new().unwrap();
    let d = dir_in(&dir);
    assert_not_a_file(open_promptly(d.clone()), &d);
}

#[cfg(unix)]
#[test]
fn insert_from_a_fifo_is_refused_without_blocking() {
    let dir = TempDir::new().unwrap();
    let fifo = fifo_in(&dir);
    assert_not_a_file(insert_promptly(fifo.clone()), &fifo);
}

#[test]
fn insert_from_a_directory_is_refused() {
    let dir = TempDir::new().unwrap();
    let d = dir_in(&dir);
    assert_not_a_file(insert_promptly(d.clone()), &d);
}
