//! Agents that work while nobody looks: the computer stays awake for them,
//! and closing the window need not end them.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError, mpsc};

#[cfg(windows)]
use tauri::Emitter;
use tauri::{AppHandle, Manager, State};

#[cfg(windows)]
use crate::windows::Closing;

/// What keeps the computer awake now. Dropping the sender lets it sleep.
#[derive(Default)]
pub struct Awake(Mutex<Option<(bool, mpsc::Sender<()>)>>);

/// Keeps the computer awake while `on`, with its screen when `screen`.
/// Closing the lid or telling it to sleep still does what it always does.
#[tauri::command]
pub async fn awake(state: State<'_, Awake>, on: bool, screen: bool) -> Result<(), String> {
    let mut now = state.0.lock().unwrap_or_else(PoisonError::into_inner);
    if now.as_ref().map(|(s, _)| *s) == on.then_some(screen) {
        return Ok(());
    }
    *now = None;
    if !on {
        return Ok(());
    }
    let (stop, wait) = mpsc::channel::<()>();
    let (tell, told) = mpsc::channel();
    // Windows remembers it for a thread, so one has to be there as long.
    std::thread::Builder::new()
        .name("awake".into())
        .spawn(move || {
            let held = keepawake::Builder::default()
                .idle(true)
                .display(screen)
                .reason("Agents are working")
                .app_name("Octopus")
                .app_reverse_domain("dev.octopus.desktop")
                .create();
            let _ = tell.send(held.as_ref().map(|_| ()).map_err(ToString::to_string));
            if held.is_ok() {
                let _ = wait.recv();
            }
        })
        .map_err(|e| e.to_string())?;
    told.recv().map_err(|e| e.to_string())??;
    *now = Some((screen, stop));
    Ok(())
}

/// Whether closing the main window leaves the app running.
#[derive(Default)]
pub struct Stays {
    on: AtomicBool,
    /// It was said once where the app went.
    said: AtomicBool,
    note: Mutex<String>,
}

/// What the tray says, in the language of the app.
#[derive(serde::Deserialize)]
pub struct Words {
    open: String,
    end: String,
    note: String,
}

#[tauri::command]
pub fn closing_stays(
    app: AppHandle,
    state: State<'_, Stays>,
    on: bool,
    words: Words,
) -> Result<(), String> {
    state.on.store(on, Ordering::Relaxed);
    *state.note.lock().unwrap_or_else(PoisonError::into_inner) = words.note;
    #[cfg(windows)]
    tray(&app, on, &words.open, &words.end).map_err(|e| e.to_string())?;
    #[cfg(not(windows))]
    let _ = (app, words.open, words.end);
    Ok(())
}

#[cfg(windows)]
fn tray(app: &AppHandle, on: bool, open: &str, end: &str) -> tauri::Result<()> {
    use tauri::menu::{MenuBuilder, MenuItemBuilder};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    const ID: &str = "octopus";
    let _ = app.remove_tray_by_id(ID);
    if !on {
        return Ok(());
    }
    let menu = MenuBuilder::new(app)
        .item(&MenuItemBuilder::with_id("open", open).build(app)?)
        .item(&MenuItemBuilder::with_id("end", end).build(app)?)
        .build()?;
    let mut icon = TrayIconBuilder::with_id(ID)
        .tooltip("Octopus")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, e| match e.id().as_ref() {
            "open" => crate::show_main(app.clone()),
            "end" => leave(app),
            _ => {}
        })
        .on_tray_icon_event(|icon, e| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = e
            {
                crate::show_main(icon.app_handle().clone());
            }
        });
    if let Some(i) = app.default_window_icon() {
        icon = icon.icon(i.clone());
    }
    icon.build(app).map(|_| ())
}

/// Ends the app the way closing its window does, reminders included.
#[cfg(windows)]
fn leave(app: &AppHandle) {
    crate::show_main(app.clone());
    app.state::<Closing>().ask("main");
    if app.emit_to("main", "closing", ()).is_err() {
        crate::quit(app.clone());
    }
}

/// Puts the main window away instead of closing it; false when it closes.
/// Without a tray that is sure to be there, it only becomes small.
pub fn put_away(app: &AppHandle) -> bool {
    let state = app.state::<Stays>();
    let Some(main) = app.get_webview_window("main") else {
        return false;
    };
    if !state.on.load(Ordering::Relaxed) {
        return false;
    }
    let done = if cfg!(target_os = "linux") {
        main.minimize()
    } else {
        main.hide()
    };
    if done.is_err() {
        return false;
    }
    if !state.said.swap(true, Ordering::Relaxed) {
        let note = state
            .note
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let _ = crate::attention::notify(app.clone(), "Octopus", &note, false);
    }
    true
}
