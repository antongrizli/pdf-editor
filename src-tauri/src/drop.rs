use std::collections::HashSet;
use std::ffi::OsStr;
use std::fs;
use std::path::PathBuf;

use serde::Serialize;
use tauri::{DragDropEvent, Emitter, Manager, Runtime, Window};

use crate::menu::DROP_POSITION_IS_LOGICAL;
use crate::paths::PathGrants;
use crate::state::AppState;

pub const MAX_DROP_FILES: usize = 10;
pub const EVENT_ENTER: &str = "drop-enter";
pub const EVENT_OVER: &str = "drop-over";
pub const EVENT_LEAVE: &str = "drop-leave";
pub const EVENT_FILES: &str = "drop-files";

#[derive(Debug, PartialEq)]
pub struct Filtered {
    pub accepted: Vec<String>,
    pub rejected: usize,
    pub too_many: bool,
}

pub fn filter_dropped(paths: &[PathBuf]) -> Filtered {
    let mut filtered = Filtered {
        accepted: Vec::new(),
        rejected: 0,
        too_many: paths.len() > MAX_DROP_FILES,
    };
    if filtered.too_many {
        return filtered;
    }

    // Path equality compares components. Dropped paths and grants match byte for byte.
    let mut seen: HashSet<&OsStr> = HashSet::new();
    for path in paths {
        let has_pdf_extension = path
            .extension()
            .and_then(OsStr::to_str)
            .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
        let Some(text) = path.to_str().filter(|_| {
            path.is_absolute() && has_pdf_extension && fs::metadata(path).is_ok_and(|m| m.is_file())
        }) else {
            filtered.rejected += 1;
            continue;
        };
        if seen.insert(path.as_os_str()) {
            filtered.accepted.push(text.to_owned());
        }
    }
    filtered
}

pub fn grant_all(grants: &PathGrants, accepted: &[String]) {
    for path in accepted {
        grants.grant(PathBuf::from(path));
    }
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DropEnter {
    pub pdf_count: usize,
    pub too_many: bool,
    pub x: f64,
    pub y: f64,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DropPoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DropFiles {
    pub paths: Vec<String>,
    pub rejected: usize,
    pub too_many: bool,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, PartialEq)]
pub enum DropEmit {
    Enter(DropEnter),
    Over(DropPoint),
    Leave,
    Files(DropFiles),
}

pub fn to_logical(x: f64, y: f64, scale: f64, already_logical: bool) -> (f64, f64) {
    if already_logical || scale <= 0.0 {
        (x, y)
    } else {
        (x / scale, y / scale)
    }
}

pub fn plan_drag_event(
    event: &DragDropEvent,
    scale: f64,
    already_logical: bool,
) -> Option<DropEmit> {
    match event {
        DragDropEvent::Enter { paths, position } if !paths.is_empty() => {
            let filtered = filter_dropped(paths);
            let (x, y) = to_logical(position.x, position.y, scale, already_logical);
            Some(DropEmit::Enter(DropEnter {
                pdf_count: filtered.accepted.len(),
                too_many: filtered.too_many,
                x,
                y,
            }))
        }
        DragDropEvent::Over { position } => {
            let (x, y) = to_logical(position.x, position.y, scale, already_logical);
            Some(DropEmit::Over(DropPoint { x, y }))
        }
        DragDropEvent::Leave => Some(DropEmit::Leave),
        DragDropEvent::Drop { paths, position } if !paths.is_empty() => {
            let filtered = filter_dropped(paths);
            let (x, y) = to_logical(position.x, position.y, scale, already_logical);
            Some(DropEmit::Files(DropFiles {
                paths: filtered.accepted,
                rejected: filtered.rejected,
                too_many: filtered.too_many,
                x,
                y,
            }))
        }
        _ => None,
    }
}

fn handle_drop(grants: &PathGrants, files: &DropFiles) -> bool {
    grant_all(grants, &files.paths);
    !files.paths.is_empty()
}

pub fn on_drag_drop<R: Runtime>(window: &Window<R>, event: &DragDropEvent) {
    let scale = window.scale_factor().unwrap_or(1.0);
    let Some(emission) = plan_drag_event(event, scale, DROP_POSITION_IS_LOGICAL) else {
        return;
    };
    match emission {
        DropEmit::Enter(enter) => {
            let _ = window.emit_to(window.label(), EVENT_ENTER, &enter);
        }
        DropEmit::Over(point) => {
            let _ = window.emit_to(window.label(), EVENT_OVER, &point);
        }
        DropEmit::Leave => {
            let _ = window.emit_to(window.label(), EVENT_LEAVE, ());
        }
        DropEmit::Files(files) => {
            let state = window.state::<AppState>();
            let focus = handle_drop(&state.grants, &files);
            let _ = window.emit_to(window.label(), EVENT_FILES, &files);
            if focus {
                let _ = window.set_focus();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use tauri::{DragDropEvent, PhysicalPosition};

    use super::{
        filter_dropped, grant_all, handle_drop, plan_drag_event, to_logical, DropEmit, DropEnter,
        DropFiles, DropPoint, Filtered,
    };
    use crate::paths::PathGrants;

    struct TestDir(PathBuf);

    impl TestDir {
        fn new(tag: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("pdf-editor-drop-{tag}-{}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn file(&self, name: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::write(&path, []).unwrap();
            path
        }
    }

    impl std::ops::Drop for TestDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn to_logical_divides_only_physical_positions() {
        assert_eq!(to_logical(200.0, 100.0, 2.0, false), (100.0, 50.0));
        assert_eq!(to_logical(200.0, 100.0, 2.0, true), (200.0, 100.0));
        assert_eq!(to_logical(200.0, 100.0, 0.0, false), (200.0, 100.0));
        assert_eq!(to_logical(200.0, 100.0, -2.0, false), (200.0, 100.0));
    }

    #[test]
    fn enter_counts_pdfs_without_granting() {
        let dir = TestDir::new("enter");
        let pdf = dir.file("a.pdf");
        let note = dir.file("notes.txt");
        let position = PhysicalPosition::new(200.0, 100.0);
        let enter = DragDropEvent::Enter {
            paths: vec![pdf.clone(), note],
            position,
        };
        assert_eq!(
            plan_drag_event(&enter, 2.0, true),
            Some(DropEmit::Enter(DropEnter {
                pdf_count: 1,
                too_many: false,
                x: 200.0,
                y: 100.0,
            }))
        );

        let oversized = DragDropEvent::Enter {
            paths: vec![pdf; 11],
            position,
        };
        assert_eq!(
            plan_drag_event(&oversized, 2.0, false),
            Some(DropEmit::Enter(DropEnter {
                pdf_count: 0,
                too_many: true,
                x: 100.0,
                y: 50.0,
            }))
        );
    }

    #[test]
    fn drop_plans_filtered_paths_and_logical_position() {
        let dir = TestDir::new("drop");
        let pdf = dir.file("a.pdf");
        let drop = DragDropEvent::Drop {
            paths: vec![pdf.clone(), pdf.clone(), dir.file("x.txt")],
            position: PhysicalPosition::new(300.0, 120.0),
        };
        assert_eq!(
            plan_drag_event(&drop, 2.0, false),
            Some(DropEmit::Files(DropFiles {
                paths: vec![pdf.to_str().unwrap().to_owned()],
                rejected: 1,
                too_many: false,
                x: 150.0,
                y: 60.0,
            }))
        );
    }

    #[test]
    fn empty_enter_and_drop_emit_nothing() {
        let position = PhysicalPosition::new(0.0, 0.0);
        let enter = DragDropEvent::Enter {
            paths: vec![],
            position,
        };
        let drop = DragDropEvent::Drop {
            paths: vec![],
            position,
        };
        assert_eq!(plan_drag_event(&enter, 1.0, false), None);
        assert_eq!(plan_drag_event(&drop, 1.0, false), None);
    }

    #[test]
    fn over_and_leave_pass_through() {
        let over = DragDropEvent::Over {
            position: PhysicalPosition::new(24.0, 40.0),
        };
        assert_eq!(
            plan_drag_event(&over, 2.0, false),
            Some(DropEmit::Over(DropPoint { x: 12.0, y: 20.0 }))
        );
        assert_eq!(
            plan_drag_event(&DragDropEvent::Leave, 2.0, false),
            Some(DropEmit::Leave)
        );
    }

    #[test]
    fn drop_grants_before_emitting() {
        let grants = PathGrants::default();
        let mut files = DropFiles {
            paths: vec![],
            rejected: 1,
            too_many: false,
            x: 0.0,
            y: 0.0,
        };
        assert!(!handle_drop(&grants, &files));

        files.paths = vec!["/a/b.pdf".to_owned(), "/a/c.pdf".to_owned()];
        assert!(files.paths.iter().all(|path| grants.check(path).is_err()));
        assert!(handle_drop(&grants, &files));
        assert!(files.paths.iter().all(|path| grants.check(path).is_ok()));
    }

    #[test]
    fn filter_keeps_only_regular_pdf_files() {
        let dir = TestDir::new("regular");
        let a = dir.file("a.pdf");
        let b = dir.file("B.PDF");
        let c = dir.file("c.Pdf");
        let folder = dir.0.join("dir.pdf");
        fs::create_dir(&folder).unwrap();

        let filtered = filter_dropped(&[
            a.clone(),
            dir.file("notes.txt"),
            b.clone(),
            dir.file("noext"),
            c.clone(),
            folder,
        ]);
        assert_eq!(
            filtered.accepted,
            [
                a.to_str().unwrap(),
                b.to_str().unwrap(),
                c.to_str().unwrap()
            ]
        );
        assert_eq!(filtered.rejected, 3);
    }

    #[cfg(unix)]
    #[test]
    fn filter_follows_symlinks_but_rejects_special_files() {
        use std::os::unix::fs::symlink;
        use std::process::Command;

        let dir = TestDir::new("special");
        let link = dir.0.join("link.pdf");
        let fifo = dir.0.join("fifo.pdf");
        let device = dir.0.join("dev.pdf");
        let dangling = dir.0.join("dangling.pdf");
        symlink(dir.file("a.pdf"), &link).unwrap();
        assert!(Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success());
        symlink("/dev/zero", &device).unwrap();
        symlink(dir.0.join("missing"), &dangling).unwrap();

        let filtered = filter_dropped(&[link.clone(), fifo, device, dangling]);
        assert_eq!(filtered.accepted, [link.to_str().unwrap()]);
        assert_eq!(filtered.rejected, 3);
    }

    #[test]
    fn filter_dedupes_in_drop_order() {
        let dir = TestDir::new("duplicates");
        let a = dir.file("a.pdf");
        let b = dir.file("b.pdf");

        let filtered = filter_dropped(&[b.clone(), a.clone(), b.clone(), a.clone()]);
        assert_eq!(
            filtered.accepted,
            [b.to_str().unwrap(), a.to_str().unwrap()]
        );
        assert_eq!(filtered.rejected, 0);
    }

    #[test]
    fn filter_dedupes_by_exact_path_spelling() {
        let dir = TestDir::new("spelling");
        let path = dir.file("a.pdf");
        let alternate = dir.0.join("./a.pdf");

        let filtered = filter_dropped(&[path.clone(), alternate.clone(), path.clone()]);
        assert_eq!(
            filtered.accepted,
            [path.to_str().unwrap(), alternate.to_str().unwrap()]
        );
        assert_eq!(filtered.rejected, 0);
    }

    #[test]
    fn filter_rejects_relative_and_empty_paths() {
        let filtered = filter_dropped(&["a.pdf".into(), "".into()]);
        assert!(filtered.accepted.is_empty());
        assert_eq!(filtered.rejected, 2);
    }

    #[cfg(unix)]
    #[test]
    fn filter_rejects_non_utf8_paths() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        // The fixture requires a filesystem that accepts the malformed name.
        if std::env::consts::OS != "linux" {
            return;
        }

        let dir = TestDir::new("non-utf8");
        let path = dir.0.join(OsStr::from_bytes(b"bad-\xff.pdf"));
        fs::write(&path, []).unwrap();

        let filtered = filter_dropped(&[path]);
        assert!(filtered.accepted.is_empty());
        assert_eq!(filtered.rejected, 1);
    }

    #[test]
    fn filter_refuses_oversized_drop_without_touching_disk() {
        let paths: Vec<_> = (0..11)
            .map(|i| PathBuf::from(format!("/nope/{i}.pdf")))
            .collect();
        assert_eq!(
            filter_dropped(&paths),
            Filtered {
                accepted: vec![],
                rejected: 0,
                too_many: true
            }
        );
        assert_eq!(
            filter_dropped(&paths[..10]),
            Filtered {
                accepted: vec![],
                rejected: 10,
                too_many: false
            }
        );
    }

    #[test]
    fn filter_keeps_unicode_names_byte_exact() {
        let dir = TestDir::new("unicode");
        let paths = [
            dir.file("Мой файл.pdf"),
            dir.file("e\u{301}te\u{301}.pdf"),
            dir.file("📄 report.pdf"),
        ];

        let filtered = filter_dropped(&paths);
        assert_eq!(
            filtered.accepted,
            paths.each_ref().map(|p| p.to_str().unwrap())
        );
        assert_eq!(filtered.rejected, 0);
    }

    #[test]
    fn grant_all_grants_exact_strings() {
        let grants = PathGrants::default();
        let accepted = ["/a/b.pdf".to_owned(), "/a/c.pdf".to_owned()];
        grant_all(&grants, &accepted);

        assert!(grants.check(&accepted[0]).is_ok());
        assert!(grants.check(&accepted[1]).is_ok());
        assert!(grants.check("/a/./b.pdf").is_err());
    }
}
