//! Octopus's desktop app (spec §81-84). The window runs the React UI; the
//! app starts the local API in-process on a free loopback port and hands
//! the UI its address and token. A second window is the status island
//! (ADR-009): always on top, no frame, pinned to the top centre of the
//! screen.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod attention;
mod background;
mod update;
mod windows;

use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Mutex;

use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, RunEvent, State, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder,
};
use windows::Closing;

#[derive(Clone, serde::Serialize)]
struct Connection {
    base: String,
    token: String,
}

struct Api {
    conn: Mutex<Connection>,
    stop: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
}

#[tauri::command]
fn connection(api: State<'_, Api>) -> Result<Connection, String> {
    api.conn
        .lock()
        .map(|c| c.clone())
        .map_err(|_| "the connection is being changed".to_owned())
}

/// How often an API this app did not start is asked to prove again that it
/// holds the token. One that stops answering may be gone, and its port
/// someone else's: the token is not sent there any longer.
const RECHECK: std::time::Duration = std::time::Duration::from_secs(2);

/// While the app uses a service's API: when it no longer proves itself,
/// the app starts its own and its windows load again with that one.
fn watch_service(app: AppHandle, home: PathBuf, port: u16) {
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(RECHECK).await;
            if octopus_server::running(&home).await == Some(port) {
                continue;
            }
            let api = app.state::<Api>();
            // It blocks on starting the server, which is not done on these
            // threads.
            let h = home.clone();
            let started = tauri::async_runtime::spawn_blocking(move || {
                embedded(&h).map_err(|e| e.to_string())
            })
            .await
            .ok()
            .and_then(Result::ok);
            match (started, api.conn.lock()) {
                (Some((conn, stop)), Ok(mut c)) => {
                    *c = conn;
                    if let Ok(mut s) = api.stop.lock() {
                        *s = Some(stop);
                    }
                }
                _ => {
                    // Without an API the windows show that they cannot
                    // reach one; they never get the old port again.
                    if let Ok(mut c) = api.conn.lock() {
                        c.base = "http://127.0.0.1:0/api/v1".into();
                    }
                }
            }
            let _ = app.emit("connection-changed", ());
            return;
        }
    });
}

/// Sizes the island to its content (in CSS pixels) and centres it at the
/// top of its screen. Zero hides it.
#[tauri::command]
fn island_fit(window: WebviewWindow, width: f64, height: f64) -> Result<(), String> {
    if window.label() != "island" {
        return Err("only the island fits itself".into());
    }
    if width <= 0.0 || height <= 0.0 {
        return window.hide().map_err(|e| e.to_string());
    }
    let monitor = window
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten())
        .ok_or("no screen")?;
    let scale = monitor.scale_factor();
    let w = (width.clamp(40.0, 520.0) * scale).round() as u32;
    let h = (height.clamp(24.0, 480.0) * scale).round() as u32;
    let area = monitor.size();
    let origin = monitor.position();
    let x = origin.x + (i32::try_from(area.width).unwrap_or(0) - i32::try_from(w).unwrap_or(0)) / 2;
    window
        .set_size(PhysicalSize::new(w, h))
        .and_then(|()| window.set_position(PhysicalPosition::new(x, origin.y)))
        .and_then(|()| window.show())
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn show_main(app: AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// Ends the app, island included: it is a window too, and without this the
/// app would live on behind it, invisible.
#[tauri::command]
fn quit(app: AppHandle) {
    app.state::<Closing>().all();
    if let Some(island) = app.get_webview_window("island") {
        let _ = island.destroy();
    }
    app.exit(0);
}

/// Stops the API so it removes its server.json.
fn stop_api(app: &AppHandle) {
    let stop = app
        .state::<Api>()
        .stop
        .lock()
        .ok()
        .and_then(|mut s| s.take());
    if let Some(tx) = stop {
        let _ = tx.send(());
    }
}

/// The `octopus` CLI that runs tasks: `OCTOPUS_BIN`, else next to this
/// app, else whatever `octopus` the PATH finds.
fn octopus_exe() -> PathBuf {
    if let Some(p) = std::env::var_os("OCTOPUS_BIN") {
        return p.into();
    }
    let name = if cfg!(windows) {
        "octopus.exe"
    } else {
        "octopus"
    };
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(name)))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("octopus"))
}

/// The API, and the port of a service's API it uses instead of its own.
fn start_api() -> Result<(Api, Option<u16>), Box<dyn std::error::Error>> {
    let home = octopus_core::home::octopus_home()
        .ok_or("no home directory for Octopus's state; set OCTOPUS_HOME")?;
    let token = octopus_server::token(&home)?;
    // One that `octopus service` runs outlives the app, and its terminals
    // with it.
    if let Some(port) = tauri::async_runtime::block_on(octopus_server::running(&home)) {
        let api = Api {
            conn: Mutex::new(Connection {
                base: format!("http://127.0.0.1:{port}/api/v1"),
                token: token.trim().to_owned(),
            }),
            stop: Mutex::new(None),
        };
        return Ok((api, Some(port)));
    }
    let (conn, stop) = embedded(&home)?;
    Ok((
        Api {
            conn: Mutex::new(conn),
            stop: Mutex::new(Some(stop)),
        },
        None,
    ))
}

/// Starts the API inside the app, on a free port.
fn embedded(
    home: &std::path::Path,
) -> Result<(Connection, tokio::sync::oneshot::Sender<()>), Box<dyn std::error::Error>> {
    let home = home.to_path_buf();
    octopus_core::support::log_panics(&home);
    let token = octopus_server::token(&home)?;
    let (listener, state) =
        tauri::async_runtime::block_on(octopus_server::bind(octopus_server::Config {
            home,
            exe: octopus_exe(),
            addr: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            keys: None,
        }))?;
    let port = listener.local_addr()?.port();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    tauri::async_runtime::spawn(async move {
        let _ = octopus_server::serve(listener, state, async {
            let _ = rx.await;
        })
        .await;
    });
    Ok((
        Connection {
            base: format!("http://127.0.0.1:{port}/api/v1"),
            token: token.trim().to_owned(),
        },
        tx,
    ))
}

/// What the app keeps for its pages (which tiles, which look) from before
/// it was called Octopus (ADR-103). Before any window reads it, and only
/// when there is nothing under the new name.
fn move_pages() {
    let base = if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/WebKit"))
    } else {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
    };
    let Some(base) = base else { return };
    let (old, new) = (
        base.join("dev.director.desktop"),
        base.join("dev.octopus.desktop"),
    );
    if old.is_dir() && !new.exists() {
        let _ = std::fs::rename(old, new);
    }
}

fn main() {
    octopus_core::home::move_home();
    move_pages();
    let context = tauri::generate_context!();
    let mut app = tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(windows::places());
    // Without a key there is nothing it could install, and it does not start.
    if update::signed_build(context.config()) {
        app = app.plugin(tauri_plugin_updater::Builder::new().build());
    }
    let app = app
        .invoke_handler(tauri::generate_handler![
            connection,
            island_fit,
            show_main,
            quit,
            windows::stay,
            windows::open_window,
            windows::show_window,
            windows::close_window,
            windows::name_window,
            attention::notify,
            attention::badge,
            background::awake,
            background::closing_stays,
            update::update_check,
            update::update_install
        ])
        .setup(|app| {
            let (api, service) = start_api()?;
            app.manage(api);
            if let (Some(port), Some(home)) = (service, octopus_core::home::octopus_home()) {
                watch_service(app.handle().clone(), home, port);
            }
            app.manage(Closing::default());
            app.manage(background::Awake::default());
            app.manage(background::Stays::default());
            app.manage(update::Found::default());
            WebviewWindowBuilder::new(app, "island", WebviewUrl::App("island.html".into()))
                .title("Octopus status")
                .inner_size(300.0, 56.0)
                .decorations(false)
                .transparent(true)
                .shadow(false)
                .always_on_top(true)
                .skip_taskbar(true)
                .resizable(false)
                .focused(false)
                .visible(false)
                .build()?;
            Ok(())
        })
        .build(context)
        .expect("starting Octopus");
    app.run(|handle, event| {
        if let RunEvent::Exit = event {
            stop_api(handle);
        }
        // Its icon in the Dock was clicked after the window was put away.
        #[cfg(target_os = "macos")]
        if let RunEvent::Reopen { .. } = event {
            show_main(handle.clone());
        }
        let RunEvent::WindowEvent { label, event, .. } = &event else {
            return;
        };
        match event {
            // The UI is asked first, so it can remind of files that are not
            // saved and of work that was not pushed (spec §73). Closing
            // again closes whatever it does, so a UI that hangs cannot keep
            // the window open. With the main one, the app ends.
            tauri::WindowEvent::CloseRequested { api, .. }
                if label == "main" || windows::is_work(label) =>
            {
                if label == "main" && background::put_away(handle) {
                    api.prevent_close();
                    return;
                }
                let first = handle.state::<Closing>().ask(label);
                if first && handle.emit_to(label.as_str(), "closing", ()).is_ok() {
                    api.prevent_close();
                } else if label == "main" {
                    quit(handle.clone());
                }
            }
            tauri::WindowEvent::Destroyed if windows::is_work(label) => {
                windows::gone(handle, label);
            }
            _ => {}
        }
    });
}
