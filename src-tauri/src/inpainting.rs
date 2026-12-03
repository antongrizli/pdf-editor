//! Installation and lookup for the optional, pinned Core ML background model.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{RwLock, RwLockReadGuard};

use pdf_core::CoreError;
use serde::Serialize;
use tauri::{ipc::Channel, Manager, WebviewWindow};

static MODEL_ACCESS: RwLock<()> = RwLock::new(());
const DIRECTORY: &str = "scan-background-model";
const DISABLED: &str = "disabled";

#[derive(Clone, Copy, Serialize)]
#[serde(tag = "stage", rename_all = "camelCase")]
pub enum InstallProgress {
    Downloading { received: u64, total: u64 },
    Preparing,
}

fn invalid(message: &str) -> CoreError {
    CoreError::InvalidRequest(message.into())
}

fn location(window: &WebviewWindow) -> Result<PathBuf, CoreError> {
    window
        .path()
        .app_local_data_dir()
        .map(|dir| dir.join(DIRECTORY))
        .map_err(|_| invalid("The scan model storage directory is unavailable."))
}

fn assets(directory: &Path) -> Option<(PathBuf, PathBuf)> {
    let helper = directory.join("inpaint");
    let model = directory.join("LaMa.mlmodelc");
    (helper.is_file() && model.join("coremldata.bin").is_file()).then_some((helper, model))
}

pub(crate) fn installed(window: &WebviewWindow) -> bool {
    location(window).ok().and_then(|dir| assets(&dir)).is_some()
}

pub(crate) fn read_access() -> RwLockReadGuard<'static, ()> {
    MODEL_ACCESS
        .read()
        .unwrap_or_else(|error| error.into_inner())
}

pub(crate) fn unavailable_reason(window: &WebviewWindow) -> Option<&'static str> {
    let Ok(directory) = location(window) else {
        return Some("The scan model storage directory is unavailable.");
    };
    if assets(&directory).is_none() {
        return Some("Install LaMa in Settings to reconstruct the scan background.");
    }
    if directory.join(DISABLED).exists() {
        return Some("Enable LaMa in Settings to reconstruct the scan background.");
    }
    None
}

pub(crate) fn resources(window: &WebviewWindow) -> Result<(PathBuf, PathBuf), CoreError> {
    if let Some(reason) = unavailable_reason(window) {
        return Err(invalid(reason));
    }
    assets(&location(window)?)
        .ok_or_else(|| invalid("Install LaMa in Settings to reconstruct the scan background."))
}

#[tauri::command]
pub fn scan_model_installed(window: WebviewWindow) -> bool {
    installed(&window)
}

#[tauri::command]
pub fn scan_model_enabled(window: WebviewWindow) -> bool {
    unavailable_reason(&window).is_none()
}

#[tauri::command]
pub async fn set_scan_model_enabled(window: WebviewWindow, enabled: bool) -> Result<(), CoreError> {
    let directory = location(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _access = MODEL_ACCESS
            .write()
            .unwrap_or_else(|error| error.into_inner());
        set_enabled(&directory, enabled)
    })
    .await
    .map_err(|_| invalid("The scan model setting could not be updated."))?
}

fn set_enabled(directory: &Path, enabled: bool) -> Result<(), CoreError> {
    if assets(directory).is_none() {
        return Err(invalid("Install LaMa before changing this setting."));
    }
    let marker = directory.join(DISABLED);
    let result = if enabled {
        match fs::remove_file(marker) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    } else {
        fs::write(marker, [])
    };
    result.map_err(|_| invalid("The scan model setting could not be saved."))
}

#[tauri::command]
pub async fn install_scan_model(
    window: WebviewWindow,
    on_progress: Channel<InstallProgress>,
) -> Result<(), CoreError> {
    let directory = location(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _access = MODEL_ACCESS
            .write()
            .unwrap_or_else(|error| error.into_inner());
        install(&directory, |event| {
            let _ = on_progress.send(event);
        })
    })
    .await
    .map_err(|_| invalid("The scan model installation stopped unexpectedly."))?
}

#[tauri::command]
pub async fn remove_scan_model(window: WebviewWindow) -> Result<(), CoreError> {
    let directory = location(&window)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _access = MODEL_ACCESS
            .write()
            .unwrap_or_else(|error| error.into_inner());
        match fs::remove_dir_all(directory) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(invalid("Could not remove the scan background model.")),
        }
    })
    .await
    .map_err(|_| invalid("The scan model removal stopped unexpectedly."))?
}

#[cfg(target_os = "macos")]
fn install(directory: &Path, progress: impl Fn(InstallProgress)) -> Result<(), CoreError> {
    use std::os::unix::fs::PermissionsExt;

    if assets(directory).is_some() {
        return Ok(());
    }
    let storage_error = |_| invalid("Could not write the scan background model.");
    let parent = directory
        .parent()
        .ok_or_else(|| invalid("The scan model directory is unavailable."))?;
    fs::create_dir_all(parent).map_err(storage_error)?;
    let staging = tempfile::tempdir_in(parent).map_err(storage_error)?;
    let package = staging.path().join("download");
    let ready = staging.path().join("ready");
    fs::create_dir(&ready).map_err(storage_error)?;
    let total = FILES.iter().map(|file| file.bytes).sum();
    let mut received = 0;
    for file in FILES {
        download(&package, file, |bytes| {
            progress(InstallProgress::Downloading {
                received: received + bytes,
                total,
            });
        })?;
        received += file.bytes;
    }
    progress(InstallProgress::Preparing);
    let helper = ready.join("inpaint");
    fs::write(
        &helper,
        include_bytes!(concat!(env!("OUT_DIR"), "/scan-inpaint")),
    )
    .map_err(storage_error)?;
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).map_err(storage_error)?;
    fs::copy(package.join("LICENSE"), ready.join("LICENSE")).map_err(storage_error)?;
    let status = std::process::Command::new(&helper)
        .arg("compile")
        .arg(package.join("LaMa.mlpackage"))
        .arg(ready.join("LaMa.mlmodelc"))
        .output()
        .map_err(|_| invalid("Core ML could not prepare the downloaded model."))?;
    if !status.status.success() || assets(&ready).is_none() {
        return Err(invalid("Core ML could not prepare the downloaded model."));
    }
    match fs::remove_dir_all(directory) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(storage_error(error)),
    }
    fs::rename(ready, directory).map_err(storage_error)
}

#[cfg(not(target_os = "macos"))]
fn install(_: &Path, _: impl Fn(InstallProgress)) -> Result<(), CoreError> {
    Err(invalid("Scan background reconstruction requires macOS."))
}

#[cfg(target_os = "macos")]
struct ModelFile {
    path: &'static str,
    bytes: u64,
    sha256: &'static str,
}

#[cfg(target_os = "macos")]
const FILES: &[ModelFile] = &[
    ModelFile {
        path: "LaMa.mlpackage/Manifest.json",
        bytes: 617,
        sha256: "c814fff3cedf827c044094545ef80b0280b6cb8dd0e5c0bcf69fd31921191e58",
    },
    ModelFile {
        path: "LaMa.mlpackage/Data/com.apple.CoreML/model.mlmodel",
        bytes: 1101809,
        sha256: "06a100ef99e0fd16326a3a8c4a687d13f7b26f544ea906a75338932d8554f953",
    },
    ModelFile {
        path: "LaMa.mlpackage/Data/com.apple.CoreML/weights/weight.bin",
        bytes: 215544960,
        sha256: "d0541f6044a94cd4982bfdac074fc1ccfe11d8f1f590c299d6b5071b501fc184",
    },
    ModelFile {
        path: "LICENSE",
        bytes: 9723,
        sha256: "62c7a1e35f56406896d7aa7ca52d0cc0d272ac022b5d2796e7d6905db8a3636a",
    },
];

#[cfg(target_os = "macos")]
fn download(destination: &Path, file: &ModelFile, progress: impl Fn(u64)) -> Result<(), CoreError> {
    const SOURCE: &str =
        "https://huggingface.co/gumka/lama-coreml/resolve/201e8419315fdf26a822cfd1d15c94bc9d48d258";
    let target = destination.join(file.path);
    let storage_error = |_| invalid("Could not write the downloaded model files.");
    fs::create_dir_all(target.parent().expect("model file has a parent")).map_err(storage_error)?;
    let mut child = std::process::Command::new("/usr/bin/curl")
        .args([
            "--disable",
            "--fail",
            "--silent",
            "--show-error",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--connect-timeout",
            "20",
            "--max-time",
            "900",
            "--max-filesize",
            &file.bytes.to_string(),
            "--output",
        ])
        .arg(&target)
        .arg(format!("{SOURCE}/{}", file.path))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|_| invalid("Could not start the model download."))?;
    let mut last = None;
    let result = loop {
        let bytes = fs::metadata(&target)
            .map_or(0, |stat| stat.len())
            .min(file.bytes);
        if last != Some(bytes) {
            progress(bytes);
            last = Some(bytes);
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(150)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(invalid("The model download stopped unexpectedly."));
            }
        }
    };
    if !result.success() {
        return Err(invalid("Could not download the scan background model. Check your connection and available disk space, then try again."));
    }
    verify_file(&target, file)?;
    progress(file.bytes);
    Ok(())
}

#[cfg(target_os = "macos")]
fn verify_file(path: &Path, expected: &ModelFile) -> Result<(), CoreError> {
    use sha2::{Digest, Sha256};
    use std::io::Read;

    let failed = |_| invalid("Could not verify the downloaded model files.");
    let mut file = fs::File::open(path).map_err(failed)?;
    if file.metadata().map_err(failed)?.len() != expected.bytes {
        return Err(invalid("A downloaded model file has an unexpected size."));
    }
    let mut hash = Sha256::new();
    let mut buffer = [0; 65536];
    loop {
        let count = file.read(&mut buffer).map_err(failed)?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
    }
    let actual: String = hash
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if actual != expected.sha256 {
        return Err(invalid(
            "A downloaded model file failed checksum verification.",
        ));
    }
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;

    #[test]
    #[ignore = "downloads the pinned Core ML model from Hugging Face"]
    fn installs_the_model_into_a_clean_directory() {
        let root = tempfile::tempdir().unwrap();
        let directory = root.path().join(DIRECTORY);
        assert!(assets(&directory).is_none());
        let events = std::cell::RefCell::new(Vec::new());
        install(&directory, |event| events.borrow_mut().push(event)).unwrap();
        let events = events.into_inner();
        let bytes: Vec<_> = events
            .iter()
            .filter_map(|event| match event {
                InstallProgress::Downloading { received, total } => {
                    assert!(received <= total);
                    Some(*received)
                }
                InstallProgress::Preparing => None,
            })
            .collect();
        assert!(bytes.windows(2).all(|pair| pair[0] <= pair[1]));
        assert!(bytes
            .iter()
            .any(|&value| value > 0 && value < FILES.iter().map(|file| file.bytes).sum()));
        assert!(matches!(events.last(), Some(InstallProgress::Preparing)));
        set_enabled(&directory, false).unwrap();
        assert!(directory.join(DISABLED).is_file());
        set_enabled(&directory, true).unwrap();
        assert!(!directory.join(DISABLED).exists());
        assert!(assets(&directory).is_some());
        assert!(!directory.join("download").exists());
    }

    #[test]
    fn model_files_require_the_expected_size_and_checksum() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("fixture");
        let expected = ModelFile {
            path: "fixture",
            bytes: 3,
            sha256: "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
        };
        fs::write(&file, b"abc").unwrap();
        assert!(verify_file(&file, &expected).is_ok());
        fs::write(&file, b"abd").unwrap();
        assert!(verify_file(&file, &expected).is_err());
        fs::write(&file, b"ab").unwrap();
        assert!(verify_file(&file, &expected).is_err());
    }
}
