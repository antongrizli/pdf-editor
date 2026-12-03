//! Paths the user picked in a native file dialog; only these may be opened or written.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::Mutex;

use pdf_core::CoreError;

/// The set of dialog-chosen paths.
///
/// Stored as raw `OsString`s rather than `PathBuf`s: `Path` equality and hashing
/// compare components, which would treat `/a/./b.pdf`, `/a/b.pdf/` and `/a//b.pdf`
/// as equal to `/a/b.pdf`. A grant must match byte for byte.
#[derive(Default)]
pub struct PathGrants {
    granted: Mutex<HashSet<OsString>>,
}

impl PathGrants {
    pub fn grant(&self, path: PathBuf) {
        self.lock().insert(path.into_os_string());
    }

    /// Exact-match check; grants are not consumed (password retries, repeated Save As).
    pub fn check(&self, path: &str) -> Result<PathBuf, CoreError> {
        if self.lock().contains(std::ffi::OsStr::new(path)) {
            Ok(PathBuf::from(path))
        } else {
            Err(CoreError::InvalidRequest(
                "this file was not chosen in a file dialog".into(),
            ))
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashSet<OsString>> {
        // A panic while holding the lock cannot leave the set half-updated.
        self.granted.lock().unwrap_or_else(|e| e.into_inner())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ungranted_path_is_refused() {
        let g = PathGrants::default();
        assert!(matches!(
            g.check("/etc/passwd"),
            Err(CoreError::InvalidRequest(_))
        ));
    }

    #[test]
    fn granted_path_passes_repeatedly() {
        let g = PathGrants::default();
        g.grant("/Users/me/Документы/Мой файл.pdf".into());
        assert_eq!(
            g.check("/Users/me/Документы/Мой файл.pdf").unwrap(),
            PathBuf::from("/Users/me/Документы/Мой файл.pdf")
        );
        assert!(g.check("/Users/me/Документы/Мой файл.pdf").is_ok());
    }

    #[test]
    fn lookalike_paths_are_refused() {
        let g = PathGrants::default();
        g.grant("/a/b.pdf".into());
        for p in [
            "/a/./b.pdf",
            "/a/b.pdf/",
            "/a/B.pdf",
            "/a//b.pdf",
            "a/b.pdf",
            "/a/../a/b.pdf",
            "",
        ] {
            assert!(
                matches!(g.check(p), Err(CoreError::InvalidRequest(_))),
                "{p:?} should be refused"
            );
        }
        assert!(g.check("/a/b.pdf").is_ok());
    }
}
