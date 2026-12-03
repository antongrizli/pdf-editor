//! Atomic save and Save As. Runs on the worker thread only.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use pdfium_render::prelude::*;

use crate::document::{open_regular_file, OpenDoc};
use crate::error::{CoreError, CoreResult};
use crate::types::SaveOutcome;

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn io_err(path: &Path, e: std::io::Error) -> CoreError {
    CoreError::Io(format!("{}: {e}", path.display()))
}

/// `.<name>.tmp-<pid>-<n>` next to `target`.
fn temp_name(target: &Path) -> CoreResult<PathBuf> {
    let name = target
        .file_name()
        .ok_or_else(|| CoreError::InvalidRequest("destination has no file name".into()))?;
    let mut tmp = OsString::from(".");
    tmp.push(name);
    tmp.push(format!(
        ".tmp-{}-{}",
        std::process::id(),
        TMP_COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    Ok(target.with_file_name(tmp))
}

fn create_temp(path: &Path) -> CoreResult<File> {
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| io_err(path, e))
}

/// Copies `src` to `bak` atomically (temp file + rename), so a failed copy never
/// leaves a truncated `.bak` that later saves would trust.
fn make_backup(src: &Path, bak: &Path) -> CoreResult<()> {
    let tmp = temp_name(bak)?;
    let (mut source, metadata) = open_regular_file(src)?;
    let mut target = create_temp(&tmp)?;
    let result = (|| {
        std::io::copy(&mut source, &mut target).map_err(|e| io_err(&tmp, e))?;
        target
            .set_permissions(metadata.permissions())
            .map_err(|e| io_err(&tmp, e))?;
        drop(target);
        fs::rename(&tmp, bak).map_err(|e| io_err(bak, e))
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// True when the file at `dest` holds, or may hold, a certificate signature. Fails closed: a file
/// that mentions `/ByteRange` but cannot be read or parsed as a whole still counts as signed.
/// The common case (no such marker) costs one streaming pass and no parse or large allocation.
/// A signature dictionary is never inside an object stream, so the marker is always plain bytes.
fn destination_is_signed(dest: &Path) -> bool {
    use std::io::Read;

    const MARKER: &[u8] = b"/ByteRange";
    let Ok((mut file, _)) = open_regular_file(dest) else {
        return false; // nothing there (or not a regular file): nothing to protect
    };
    let mut buffer = vec![0u8; 1 << 20];
    let mut filled = 0;
    let mut found = false;
    loop {
        let read = match file.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(read) => read,
            Err(_) => return true,
        };
        filled += read;
        if buffer[..filled].windows(MARKER.len()).any(|w| w == MARKER) {
            found = true;
            break;
        }
        // Keep a marker-sized tail so a marker split across two reads is still seen.
        let keep = MARKER.len() - 1;
        if filled > keep {
            buffer.copy_within(filled - keep..filled, 0);
            filled = keep;
        }
    }
    if !found {
        return false;
    }
    match crate::compress::disk_bytes(dest, crate::compress::stamp(dest)) {
        Ok(Some(bytes)) => !matches!(
            sign::signature_state(&bytes, None),
            sign::SignatureState::None | sign::SignatureState::EmptyField
        ),
        _ => true,
    }
}

/// Writes `bytes` to `dest` via a synced temp file and an atomic rename. When
/// `backup` is set and `<dest>.bak` does not exist, the file currently at
/// `dest` is copied there first. Returns the backup path if one was made.
/// An existing `dest` keeps its permissions.
pub(crate) fn write_atomic(dest: &Path, bytes: &[u8], backup: bool) -> CoreResult<Option<PathBuf>> {
    write_atomic_confirmed(dest, bytes, backup, false)
}

fn write_atomic_confirmed(
    dest: &Path,
    bytes: &[u8],
    backup: bool,
    allow_signed_overwrite: bool,
) -> CoreResult<Option<PathBuf>> {
    if !allow_signed_overwrite && destination_is_signed(dest) {
        return Err(CoreError::InvalidRequest(
            "Choose a different destination to preserve the existing certificate signature.".into(),
        ));
    }
    let tmp = temp_name(dest)?;

    let mut f = create_temp(&tmp)?;

    let attempt = || -> CoreResult<Option<PathBuf>> {
        f.write_all(bytes).map_err(|e| io_err(&tmp, e))?;
        if let Ok(meta) = fs::metadata(dest) {
            f.set_permissions(meta.permissions())
                .map_err(|e| io_err(&tmp, e))?;
        }
        f.sync_all().map_err(|e| io_err(&tmp, e))?;
        drop(f);

        let mut made = None;
        if backup && dest.exists() {
            let mut bak_name = dest.as_os_str().to_owned();
            bak_name.push(".bak");
            let bak = PathBuf::from(bak_name);
            if !bak.exists() {
                make_backup(dest, &bak)?;
                made = Some(bak);
            }
        }
        fs::rename(&tmp, dest).map_err(|e| io_err(dest, e))?;
        Ok(made)
    };

    let result = attempt();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// The document's current content as PDF bytes.
pub(crate) fn serialize(doc: &PdfDocument) -> CoreResult<Vec<u8>> {
    doc.save_to_bytes()
        .map_err(|e| CoreError::Pdfium(format!("{e:?}")))
}

pub(crate) fn persist(
    pdfium: &'static Pdfium,
    open: &mut OpenDoc,
    dest: PathBuf,
    make_backup: bool,
    clear_signatures: bool,
    allow_signed_overwrite: bool,
) -> CoreResult<SaveOutcome> {
    open.invalidate_page_cache();
    let mut bytes = serialize(&open.doc)?;
    let cleaned = if clear_signatures
        && crate::signature::clear_saved_signatures(&mut bytes, open.password.as_deref())?
    {
        Some(
            pdfium
                .load_pdf_from_byte_vec(bytes.clone(), None)
                .map_err(|error| CoreError::Pdfium(format!("{error:?}")))?,
        )
    } else {
        None
    };
    let backup = write_atomic_confirmed(&dest, &bytes, make_backup, allow_signed_overwrite)?;
    // The open document keeps reading the old inode (rename replaces, never
    // truncates), so it stays valid even when `dest` is its own source file.
    let encryption_dropped = open.encrypted
        && match pdfium.load_pdf_from_byte_slice(&bytes, None) {
            Ok(d) => !crate::document::is_protected(&d),
            Err(_) => false,
        };
    if let Some(replacement) = cleaned {
        open.invalidate_page_cache();
        open.doc = replacement;
        open.source_cache = None;
        open.revision += 1;
        open.sync_all_page_revisions();
        if encryption_dropped {
            open.encrypted = false;
            open.password = None;
        }
    }
    open.clear_signatures_on_save = clear_signatures;
    open.disk_stamp = crate::compress::stamp(&dest);
    open.path = Some(dest.clone());
    open.saved_state = open.state;
    open.save_generation += 1;
    Ok(SaveOutcome {
        path: dest,
        backup,
        encryption_dropped,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_existing_temp_path_is_left_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let original = dir.path().join("original.pdf");
        let existing = dir.path().join("temp");
        fs::write(&original, b"original").unwrap();
        fs::hard_link(&original, &existing).unwrap();

        assert!(create_temp(&existing).is_err());
        assert_eq!(fs::read(original).unwrap(), b"original");
        assert_eq!(fs::read(existing).unwrap(), b"original");
    }
}
