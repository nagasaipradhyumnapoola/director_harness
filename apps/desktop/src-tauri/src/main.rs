//! Director's desktop app (spec §81-84). The window runs the React UI; the
//! app starts the local API in-process on a free loopback port and hands
//! the UI its address and token. A second window is the status island
//! (ADR-009): always on top, no frame, pinned to the top centre of the
//! screen.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, RunEvent, State, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder,
};

#[derive(Clone, serde::Serialize)]
struct Connection {
    base: String,
    token: String,
}

struct Api {
    conn: Connection,
    stop: Mutex<Option<tokio::sync::oneshot::Sender<()>>>,
}

#[tauri::command]
fn connection(api: State<'_, Api>) -> Connection {
    api.conn.clone()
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

/// Whether the window was asked to close and the UI has not answered yet.
#[derive(Default)]
struct Closing(AtomicBool);

/// Ends the app, island included: it is a window too, and without this the
/// app would live on behind it, invisible.
#[tauri::command]
fn quit(app: AppHandle) {
    if let Some(island) = app.get_webview_window("island") {
        let _ = island.destroy();
    }
    app.exit(0);
}

/// The user chose not to close after all.
#[tauri::command]
fn stay(closing: State<'_, Closing>) {
    closing.0.store(false, Ordering::SeqCst);
}

/// The `director` CLI that runs tasks: `DIRECTOR_BIN`, else next to this
/// app, else whatever `director` the PATH finds.
fn director_exe() -> PathBuf {
    if let Some(p) = std::env::var_os("DIRECTOR_BIN") {
        return p.into();
    }
    let name = if cfg!(windows) {
        "director.exe"
    } else {
        "director"
    };
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join(name)))
        .filter(|p| p.is_file())
        .unwrap_or_else(|| PathBuf::from("director"))
}

fn start_api() -> Result<Api, Box<dyn std::error::Error>> {
    let home = director_core::home::director_home()
        .ok_or("no home directory for Director's state; set DIRECTOR_HOME")?;
    let token = director_server::token(&home)?;
    // One that `director service` runs outlives the app, and its terminals
    // with it.
    if let Some(port) = tauri::async_runtime::block_on(director_server::running(&home)) {
        return Ok(Api {
            conn: Connection {
                base: format!("http://127.0.0.1:{port}/api/v1"),
                token: token.trim().to_owned(),
            },
            stop: Mutex::new(None),
        });
    }
    let (listener, state) =
        tauri::async_runtime::block_on(director_server::bind(director_server::Config {
            home,
            exe: director_exe(),
            addr: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
            keys: None,
        }))?;
    let port = listener.local_addr()?.port();
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    tauri::async_runtime::spawn(async move {
        let _ = director_server::serve(listener, state, async {
            let _ = rx.await;
        })
        .await;
    });
    Ok(Api {
        conn: Connection {
            base: format!("http://127.0.0.1:{port}/api/v1"),
            token: token.trim().to_owned(),
        },
        stop: Mutex::new(Some(tx)),
    })
}

fn main() {
    let app = tauri::Builder::default()
        .invoke_handler(tauri::generate_handler![
            connection, island_fit, show_main, quit, stay
        ])
        .setup(|app| {
            app.manage(start_api()?);
            app.manage(Closing::default());
            WebviewWindowBuilder::new(app, "island", WebviewUrl::App("island.html".into()))
                .title("Director status")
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
        .build(tauri::generate_context!())
        .expect("starting Director");
    app.run(|handle, event| {
        if let RunEvent::Exit = event {
            // Stop the API so it removes its server.json.
            if let Some(tx) = handle
                .state::<Api>()
                .stop
                .lock()
                .ok()
                .and_then(|mut s| s.take())
            {
                let _ = tx.send(());
            }
        }
        // Closing the main window quits. The UI is asked first, so it can
        // remind of work that was not pushed (spec §73); closing again quits
        // whatever it does, so a UI that hangs cannot keep the app open.
        if let RunEvent::WindowEvent {
            label,
            event: tauri::WindowEvent::CloseRequested { api, .. },
            ..
        } = &event
            && label == "main"
        {
            let asked = handle.state::<Closing>().0.swap(true, Ordering::SeqCst);
            if !asked && handle.emit_to("main", "closing", ()).is_ok() {
                api.prevent_close();
            } else {
                quit(handle.clone());
            }
        }
    });
}
