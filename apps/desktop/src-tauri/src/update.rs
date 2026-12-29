//! The app updates itself from the project's releases (parity row O-J07).
//!
//! `octopus update --check`, which came with the app, finds the release, so
//! there is one place that knows about releases and candidates. The update
//! itself is Tauri's: the new installer or bundle must be signed by the key
//! this app was built with, for the version it says it is.

use std::process::Command;
use std::sync::Mutex;

use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_updater::{Update, UpdaterExt};

/// Where release builds find releases. Other builds do not look.
const RELEASES: Option<&str> = option_env!("OCTOPUS_RELEASES_URL");

/// The update that was found and can be installed.
#[derive(Default)]
pub struct Found(Mutex<Option<Update>>);

/// What `octopus update --check --json` says.
#[derive(serde::Deserialize)]
struct Said {
    #[serde(default)]
    latest: Option<String>,
    #[serde(default)]
    notes: Option<String>,
    #[serde(default)]
    page: Option<String>,
    #[serde(default)]
    manifest: Option<String>,
}

#[derive(serde::Serialize)]
pub struct Look {
    current: String,
    /// Whether this build knows where to look.
    looks: bool,
    newer: Option<Newer>,
}

#[derive(serde::Serialize)]
struct Newer {
    version: String,
    notes: String,
    page: Option<String>,
    /// Whether the app can install it, or the user has to.
    installs: bool,
}

/// What `octopus` said, or why it did not.
fn said(out: std::io::Result<std::process::Output>) -> Result<Said, String> {
    let out = out.map_err(|e| format!("cannot look for updates: {e}"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        let why = why.trim().trim_start_matches("Error: ");
        return Err(format!("cannot look for updates: {why}"));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("cannot look for updates: {e}"))
}

fn ask(rc: bool, releases: &str) -> Result<Said, String> {
    let mut c = Command::new(crate::octopus_exe());
    c.args(["update", "--check", "--json"])
        .env("OCTOPUS_RELEASES_URL", releases);
    if rc {
        c.arg("--rc");
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        // Without a console window.
        c.creation_flags(0x0800_0000);
    }
    said(c.output())
}

/// Whether this build has the key that its updates are signed with.
pub fn signed_build(config: &tauri::Config) -> bool {
    let updater = config.plugins.0.get("updater");
    updater
        .and_then(|u| u.get("pubkey")?.as_str())
        .is_some_and(|k| !k.is_empty())
}

#[tauri::command]
pub async fn update_check(
    app: AppHandle,
    found: State<'_, Found>,
    rc: bool,
) -> Result<Look, String> {
    let mut look = Look {
        current: app.package_info().version.to_string(),
        looks: false,
        newer: None,
    };
    let Some(releases) = RELEASES.filter(|r| !r.is_empty()) else {
        return Ok(look);
    };
    look.looks = true;
    let said = tauri::async_runtime::spawn_blocking(move || ask(rc, releases))
        .await
        .map_err(|e| e.to_string())??;
    // Newer than the app, whatever `octopus` beside it is.
    let mine = &app.package_info().version;
    let newer = |v: &String| v.parse().is_ok_and(|v| *mine < v);
    let Some(version) = said.latest.filter(newer) else {
        return Ok(look);
    };
    let mut update = None;
    if let Some(manifest) = said.manifest.filter(|_| signed_build(app.config())) {
        let at = manifest
            .parse()
            .map_err(|_| "the release has a wrong address")?;
        let quits = app.clone();
        update = app
            .updater_builder()
            .endpoints(vec![at])
            .and_then(|b| b.on_before_exit(move || crate::stop_api(&quits)).build())
            .map_err(|e| e.to_string())?
            .check()
            .await
            .map_err(|e| e.to_string())?;
    }
    look.newer = Some(Newer {
        version,
        notes: said.notes.unwrap_or_default(),
        page: said.page,
        installs: update.is_some(),
    });
    if let Ok(mut f) = found.0.lock() {
        *f = update;
    }
    Ok(look)
}

/// Fetches what was found, checks its signature, installs it and starts the
/// app again. Says how far it is in `update-progress`, from 0 to 100.
#[tauri::command]
pub async fn update_install(app: AppHandle, found: State<'_, Found>) -> Result<(), String> {
    let update = found.0.lock().ok().and_then(|f| f.clone());
    let update = update.ok_or("there is no update to install")?;
    let (mut done, mut told) = (0_u64, 0_u64);
    let bytes = update
        .download(
            |n, all| {
                done += n as u64;
                let percent = all.filter(|a| *a > 0).map_or(0, |a| done * 100 / a);
                if percent > told {
                    told = percent;
                    let _ = app.emit("update-progress", percent);
                }
            },
            || {},
        )
        .await
        .map_err(|e| format!("the update was not installed: {e}"))?;
    app.state::<crate::Closing>().all();
    // On Windows the installer takes over here, and starts the app again.
    update
        .install(bytes)
        .map_err(|e| format!("the update was not installed: {e}"))?;
    app.restart();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_octopus_says_is_read_and_why_it_failed_is_told() {
        let run = |args: &[&str]| {
            if cfg!(windows) {
                Command::new("cmd").arg("/c").args(args).output()
            } else {
                Command::new("sh").args(["-c", &args.join(" ")]).output()
            }
        };
        let none = said(run(&["echo {}"])).expect("nothing yet");
        assert!(none.latest.is_none());
        let why = said(run(&["echo Error: no network 1>&2 && exit 3"])).err();
        assert_eq!(why.as_deref(), Some("cannot look for updates: no network"));
        assert!(said(run(&["echo what"])).is_err());
    }

    /// A release without a key has no settings for the updater, which then
    /// refuses to start, and the app with it.
    #[test]
    fn the_updater_is_only_there_in_a_build_with_a_key() {
        let config = |plugins: serde_json::Value| -> tauri::Config {
            serde_json::from_value(serde_json::json!({
                "identifier": "dev.octopus.test",
                "plugins": plugins,
            }))
            .expect("a configuration")
        };
        assert!(!signed_build(&config(serde_json::json!({}))));
        assert!(!signed_build(&config(
            serde_json::json!({"updater": {"pubkey": "", "endpoints": []}})
        )));
        let with = serde_json::json!({"updater": {"pubkey": "key", "endpoints": []}});
        assert!(signed_build(&config(with.clone())));
        // What the updater reads, with and without.
        let reads = |v| serde_json::from_value::<tauri_plugin_updater::Config>(v).is_ok();
        assert!(reads(with["updater"].clone()));
        assert!(!reads(serde_json::Value::Null));
    }
}
