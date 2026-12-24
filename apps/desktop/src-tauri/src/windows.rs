//! Windows beside the main one, for a project or some of its agents (parity
//! row O-J06). The UI says what each one shows; here they are opened, closed
//! and put where they were the last time.

use std::collections::HashSet;
use std::sync::{Mutex, PoisonError};

use tauri::plugin::TauriPlugin;
use tauri::{
    AppHandle, Emitter, Manager, Runtime, State, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};
use tauri_plugin_window_state::StateFlags;

/// Said to the main window, with the name of the one that was closed.
const GONE: &str = "window-gone";

/// `work-1` to `work-9`, which are the names the UI gives.
pub fn is_work(label: &str) -> bool {
    label
        .strip_prefix("work-")
        .is_some_and(|n| matches!(n.as_bytes(), [b'1'..=b'9']))
}

/// Which windows were asked to close and have not answered yet.
#[derive(Default)]
pub struct Closing(Mutex<Asked>);

#[derive(Default)]
struct Asked {
    windows: HashSet<String>,
    /// The app ends, and no window is gone for its own sake.
    all: bool,
}

impl Closing {
    fn with<T>(&self, f: impl FnOnce(&mut Asked) -> T) -> T {
        f(&mut self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// Whether this is the first time.
    pub fn ask(&self, label: &str) -> bool {
        self.with(|a| a.windows.insert(label.to_owned()))
    }

    pub fn all(&self) {
        self.with(|a| a.all = true);
    }

    /// Forgets a window; true when it was closed while the app goes on.
    fn left(&self, label: &str) -> bool {
        self.with(|a| {
            a.windows.remove(label);
            !a.all
        })
    }
}

/// Keeps where the windows are. The island finds its own place.
pub fn places<R: Runtime>() -> TauriPlugin<R> {
    tauri_plugin_window_state::Builder::new()
        .with_state_flags(StateFlags::SIZE | StateFlags::POSITION | StateFlags::MAXIMIZED)
        .with_denylist(&["island"])
        .build()
}

/// Opens one, unless it is open. Not on the main thread, which on Windows
/// would wait for itself.
#[tauri::command]
pub async fn open_window(app: AppHandle, name: String, title: String) -> Result<(), String> {
    if !is_work(&name) {
        return Err(format!("no window is called {name}"));
    }
    if app.get_webview_window(&name).is_some() {
        return Ok(());
    }
    let page = WebviewUrl::App(format!("index.html?window={name}").into());
    WebviewWindowBuilder::new(&app, &name, page)
        .title(title)
        .inner_size(960.0, 680.0)
        .min_inner_size(520.0, 360.0)
        .theme(Some(tauri::Theme::Dark))
        .background_color(tauri::window::Color(10, 10, 11, 255))
        // The page takes files that are dropped on it.
        .disable_drag_drop_handler()
        .build()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub fn show_window(app: AppHandle, name: String) {
    if let Some(w) = app.get_webview_window(&name).filter(|_| is_work(&name)) {
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

/// Closes the window that asks for it.
#[tauri::command]
pub fn close_window(window: WebviewWindow) -> Result<(), String> {
    if !is_work(window.label()) {
        return Err("only a window beside the main one closes this way".into());
    }
    window.destroy().map_err(|e| e.to_string())
}

/// Names the window that asks for it.
#[tauri::command]
pub fn name_window(window: WebviewWindow, title: String) -> Result<(), String> {
    if !is_work(window.label()) {
        return Err("the main window keeps its name".into());
    }
    let title: String = title
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .collect();
    window.set_title(&title).map_err(|e| e.to_string())
}

/// The user chose not to close after all.
#[tauri::command]
pub fn stay(window: WebviewWindow, closing: State<'_, Closing>) {
    closing.left(window.label());
}

pub fn gone(app: &AppHandle, label: &str) {
    if app.state::<Closing>().left(label) {
        let _ = app.emit_to("main", GONE, label);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_names_the_ui_gives_are_windows() {
        for ok in ["work-1", "work-9"] {
            assert!(is_work(ok), "{ok}");
        }
        for no in [
            "main", "island", "work-", "work-0", "work-10", "work-a", "work--1",
        ] {
            assert!(!is_work(no), "{no}");
        }
    }

    #[test]
    fn closing_again_closes_and_the_end_of_the_app_forgets_no_window() {
        let c = Closing::default();
        assert!(c.ask("work-1"));
        assert!(!c.ask("work-1"), "the second time it closes");
        assert!(c.ask("main"), "each window for itself");
        assert!(c.left("work-1"));
        assert!(c.ask("work-1"), "asked anew after staying");
        c.all();
        assert!(!c.left("work-1"));
    }
}
