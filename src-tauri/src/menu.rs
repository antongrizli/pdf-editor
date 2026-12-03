//! Application menu and the platform-specific drop-position flag.
//! This is the app crate's only module with OS-specific compilation.
//!
//! Tauri's default macOS menu quits through `PredefinedMenuItem::quit`, which calls
//! `NSApp terminate:` directly. tao has no `applicationShouldTerminate:` hook, so neither
//! `CloseRequested` nor `ExitRequested` fires and the "unsaved changes" prompt in the UI is
//! skipped. We keep the default menu (the Edit submenu's predefined items must keep working in
//! text fields) but swap that Quit item for a custom one that closes the windows instead: each
//! close goes through `CloseRequested`, so the UI can ask first, and the app exits once the
//! last window is gone. With several windows, the closes run one window at a time
//! (see [`request_quit`]).
//!
//! Not covered (M7): Quit from the Dock menu and logout/shutdown still terminate directly.

use tauri::menu::{Menu, MenuItem, MenuItemKind};
use tauri::{AppHandle, Builder, Emitter, Manager, Runtime};

use crate::state::AppState;
use crate::windows;

/// Wry reports native drop positions in AppKit points on macOS (D1).
pub const DROP_POSITION_IS_LOGICAL: bool = cfg!(target_os = "macos");

/// Menu id of the guarded Quit item.
pub const QUIT_ID: &str = "quit";
pub const NEW_ID: &str = "new-document";
pub const NEW_DOCUMENT_EVENT: &str = "menu-new-document";
pub const NEW_WINDOW_ID: &str = "new-window";
pub const NEW_WINDOW_ACCELERATOR: &str = "CmdOrCtrl+Shift+N";
const QUIT_ACCELERATOR: &str = "CmdOrCtrl+Q";

/// Installs the guarded menu where the platform shows an app menu by default (macOS).
/// Elsewhere Tauri adds no menu, so the builder is left as it is.
pub fn install<R: Runtime>(builder: Builder<R>) -> Builder<R> {
    #[cfg(target_os = "macos")]
    {
        builder
            .menu(|app| guarded_default_menu(app))
            .on_menu_event(|app, event| {
                if event.id() == QUIT_ID {
                    request_quit(app);
                } else if event.id() == NEW_ID {
                    if let Some(label) = new_document_target(focus_states(app)) {
                        let _ = app.emit_to(label.as_str(), NEW_DOCUMENT_EVENT, ());
                    }
                } else if event.id() == NEW_WINDOW_ID {
                    let _ = windows::open_window(app, None);
                }
            })
    }
    #[cfg(not(target_os = "macos"))]
    {
        builder
    }
}

/// Tauri's default menu with every predefined Quit item replaced by a custom item
/// (id [`QUIT_ID`], same label and position, `CmdOrCtrl+Q`).
pub fn guarded_default_menu<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<Menu<R>> {
    let menu = Menu::default(app)?;
    for top in menu.items()? {
        let Some(sub) = top.as_submenu() else {
            continue;
        };
        if is_file_menu_label(&sub.text()?) {
            let new = MenuItem::with_id(app, NEW_ID, "New…", true, Some("CmdOrCtrl+N"))?;
            sub.insert(&new, 0)?;
            let new_window = MenuItem::with_id(
                app,
                NEW_WINDOW_ID,
                "New Window",
                true,
                Some(NEW_WINDOW_ACCELERATOR),
            )?;
            sub.insert(&new_window, 1)?;
        }
        for (pos, item) in sub.items()?.into_iter().enumerate() {
            let MenuItemKind::Predefined(pre) = &item else {
                continue;
            };
            let text = pre.text()?;
            if !is_quit_label(&text) {
                continue;
            }
            let quit = MenuItem::with_id(app, QUIT_ID, &text, true, Some(QUIT_ACCELERATOR))?;
            sub.remove(pre)?;
            sub.insert(&quit, pos)?;
        }
    }
    Ok(menu)
}

/// Closes the windows one at a time, the focused one first. Each close emits
/// `CloseRequested`, which the UI may veto (it then calls `quit_cancelled`, which stops the
/// quit); otherwise the window's `Destroyed` event closes the next one.
/// With no window left (nothing to ask about), exits directly.
fn request_quit<R: Runtime>(app: &AppHandle<R>) {
    let order = windows::quit_order(focus_states(app));
    match app.state::<AppState>().quit.start(order) {
        Some(first) => windows::close_next(app, Some(first)),
        None => app.exit(0),
    }
}

/// Every window's label and whether it is focused.
fn focus_states<R: Runtime>(app: &AppHandle<R>) -> Vec<(String, bool)> {
    app.webview_windows()
        .into_iter()
        .map(|(label, window)| (label, window.is_focused().unwrap_or(false)))
        .collect()
}

/// The one window File ▸ New is for: the focused window, or the only window.
/// None when several windows are open and none is focused.
pub fn new_document_target(windows: Vec<(String, bool)>) -> Option<String> {
    if let [(label, _)] = windows.as_slice() {
        return Some(label.clone());
    }
    windows
        .into_iter()
        .find(|(_, focused)| *focused)
        .map(|(label, _)| label)
}

/// Whether this is the default File submenu label, with an optional mnemonic.
pub fn is_file_menu_label(text: &str) -> bool {
    matches!(text, "File" | "&File")
}

/// Whether a predefined item's label is the platform's Quit/Exit item
/// ("Quit", "Quit <App>", "&Quit", "&Exit"; `&` marks a mnemonic).
pub fn is_quit_label(text: &str) -> bool {
    let plain: String = text.chars().filter(|&c| c != '&').collect();
    let plain = plain.trim();
    plain == "Quit" || plain.starts_with("Quit ") || plain == "Exit"
}

#[cfg(test)]
mod tests {
    use super::{is_file_menu_label, is_quit_label, new_document_target};

    #[test]
    fn new_document_goes_to_the_focused_window_only() {
        let windows = vec![
            ("main".into(), false),
            ("window-2".into(), true),
            ("window-3".into(), false),
        ];
        assert_eq!(new_document_target(windows), Some("window-2".into()));
        // A lone window gets it even when the app is not active.
        assert_eq!(
            new_document_target(vec![("main".into(), false)]),
            Some("main".into())
        );
        // With several windows and none focused there is no clear target.
        let unfocused = vec![("main".into(), false), ("window-2".into(), false)];
        assert_eq!(new_document_target(unfocused), None);
        assert_eq!(new_document_target(vec![]), None);
    }

    #[test]
    fn recognises_the_file_menu() {
        for label in ["File", "&File"] {
            assert!(is_file_menu_label(label));
        }
        for label in ["Edit", "Files", "Filed", ""] {
            assert!(!is_file_menu_label(label));
        }
    }

    #[test]
    fn recognises_quit_labels_on_every_platform() {
        assert!(is_quit_label("Quit PDF Editor")); // macOS app submenu
        assert!(is_quit_label("Quit"));
        assert!(is_quit_label("&Quit")); // Linux default text
        assert!(is_quit_label("&Exit")); // Windows default text
    }

    #[test]
    fn leaves_other_items_alone() {
        for text in [
            "About PDF Editor",
            "Hide PDF Editor",
            "Close Window",
            "Quitter",
            "Copy",
            "",
        ] {
            assert!(!is_quit_label(text), "{text}");
        }
    }
}
