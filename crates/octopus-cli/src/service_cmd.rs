//! `octopus service`: Octopus's API at login, apart from the desktop app
//! (O-I03). The app uses a server that is already running instead of its
//! own, so terminals and work go on after the app is closed.
//!
//! What starts it is the user's own: a file in the Startup folder on
//! Windows, a systemd user service (or an autostart entry) on Linux, a
//! LaunchAgent on macOS. Nothing needs administrator rights.

use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use serde::Serialize;
use serde_json::json;

macro_rules! say {
    ($($t:tt)*) => {
        println!("{}", octopus_core::skill_assist::printable(&format!($($t)*), true))
    };
}

#[derive(Args)]
pub struct ServiceArgs {
    #[arg(long, global = true)]
    json: bool,
    #[command(subcommand)]
    command: ServiceCommand,
}

#[derive(Subcommand)]
enum ServiceCommand {
    /// Start Octopus's API at login, and now. The desktop app then uses it,
    /// so terminals and work go on after the app is closed.
    Install,
    /// Stop starting it at login, and stop it: its terminals end.
    Uninstall,
    /// Whether it starts at login, and whether it runs.
    Status,
    /// On a copy of a machine: give it a token of its own and forget the
    /// phones that reach the other. With OCTOPUS_INSTANCE_ID set, a copy
    /// does that by itself when it starts.
    ResetIdentity {
        /// Without this it only says what it would do.
        #[arg(long)]
        yes: bool,
    },
}

/// Where a test puts the entry instead of the user's own folders. It is
/// then a file in it, never a systemd unit or LaunchAgent.
const PLACE_ENV: &str = "OCTOPUS_AUTOSTART_DIR";
const SYSTEMD_UNIT: &str = "octopus-serve.service";
const LAUNCH_AGENT: &str = "dev.octopus.serve";
/// The same three from before the program had this name (ADR-103).
const OLD_FILE: &str = if cfg!(windows) {
    "Director server.vbs"
} else {
    "director-serve.desktop"
};
const OLD_UNIT: &str = "director-serve.service";
const OLD_AGENT: &str = "dev.director.serve.plist";

/// What starts the API at login.
enum Entry {
    /// A file the system runs at login: the Startup folder's `.vbs`, or an
    /// XDG autostart `.desktop`.
    File(PathBuf),
    Systemd(PathBuf),
    LaunchAgent(PathBuf),
}

impl Entry {
    fn path(&self) -> &Path {
        match self {
            Self::File(p) | Self::Systemd(p) | Self::LaunchAgent(p) => p,
        }
    }

    /// The one that started the program at login under its old name.
    fn before(&self) -> Self {
        match self {
            Self::File(p) => Self::File(p.with_file_name(OLD_FILE)),
            Self::Systemd(p) => Self::Systemd(p.with_file_name(OLD_UNIT)),
            Self::LaunchAgent(p) => Self::LaunchAgent(p.with_file_name(OLD_AGENT)),
        }
    }

    /// Has the system forget it, and removes its file.
    fn remove(&self) -> Result<()> {
        let p = self.path();
        match self {
            Self::Systemd(_) if p.is_file() => {
                let unit = p.file_name().unwrap_or_default().to_string_lossy();
                let _ = systemctl(&["disable", "--now", &unit]);
            }
            Self::LaunchAgent(_) if p.is_file() => {
                let _ = std::process::Command::new("launchctl")
                    .arg("unload")
                    .arg(p)
                    .status();
            }
            _ => {}
        }
        match std::fs::remove_file(p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(e).with_context(|| format!("removing {}", p.display()))
            }
            _ => Ok(()),
        }
    }
}

fn file_name() -> &'static str {
    if cfg!(windows) {
        "Octopus server.vbs"
    } else {
        "octopus-serve.desktop"
    }
}

fn entry() -> Result<Entry> {
    if let Some(d) = std::env::var_os(PLACE_ENV) {
        return Ok(Entry::File(PathBuf::from(d).join(file_name())));
    }
    if cfg!(windows) {
        let appdata = std::env::var_os("APPDATA").context("APPDATA is not set")?;
        let d = PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs\Startup");
        return Ok(Entry::File(d.join(file_name())));
    }
    let home = dirs_home()?;
    if cfg!(target_os = "macos") {
        return Ok(Entry::LaunchAgent(
            home.join("Library/LaunchAgents")
                .join(format!("{LAUNCH_AGENT}.plist")),
        ));
    }
    if systemd_user() {
        return Ok(Entry::Systemd(
            home.join(".config/systemd/user").join(SYSTEMD_UNIT),
        ));
    }
    Ok(Entry::File(
        home.join(".config/autostart").join(file_name()),
    ))
}

fn dirs_home() -> Result<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .context("HOME is not set")
}

fn systemd_user() -> bool {
    std::process::Command::new("systemctl")
        .args(["--user", "show-environment"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// What the entry says: run this program's `serve`, for this home.
fn text(entry: &Entry, exe: &Path) -> Result<String> {
    let exe = exe.to_str().context("Octopus's path is not text")?;
    let home = std::env::var("OCTOPUS_HOME").ok();
    for p in std::iter::once(exe).chain(home.as_deref()) {
        if p.chars().any(char::is_control) {
            bail!("{p:?} has a control character, which no start-up entry can hold");
        }
    }
    Ok(match entry {
        Entry::File(_) if cfg!(windows) => {
            let q = |s: &str| s.replace('"', "\"\"");
            let mut t = String::from(
                "' Written by `octopus service install`; `octopus service uninstall` removes it.\r\n\
                 Set s = CreateObject(\"WScript.Shell\")\r\n",
            );
            if let Some(h) = &home {
                t.push_str(&format!(
                    "s.Environment(\"Process\")(\"OCTOPUS_HOME\") = \"{}\"\r\n",
                    q(h)
                ));
            }
            t.push_str(&format!(
                "s.Run \"\"\"{}\"\" serve --port 0\", 0, False\r\n",
                q(exe)
            ));
            t
        }
        Entry::File(_) => {
            let env = home
                .map(|h| format!("env OCTOPUS_HOME={} ", desktop_quote(&h)))
                .unwrap_or_default();
            format!(
                "[Desktop Entry]\n\
                 Type=Application\n\
                 Name=Octopus server\n\
                 Comment=Written by `octopus service install`\n\
                 Exec={env}{} serve --port 0\n\
                 NoDisplay=true\n\
                 X-GNOME-Autostart-enabled=true\n",
                desktop_quote(exe)
            )
        }
        Entry::Systemd(_) => {
            let env = home
                .map(|h| format!("Environment=\"OCTOPUS_HOME={}\"\n", unit_quote(&h)))
                .unwrap_or_default();
            format!(
                "# Written by `octopus service install`; `octopus service uninstall` removes it.\n\
                 [Unit]\n\
                 Description=Octopus API\n\n\
                 [Service]\n\
                 {env}ExecStart=\"{}\" serve --port 0\n\
                 Restart=on-failure\n\
                 RestartSec=10\n\n\
                 [Install]\n\
                 WantedBy=default.target\n",
                unit_quote(exe)
            )
        }
        Entry::LaunchAgent(_) => {
            let x = |s: &str| {
                s.replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;")
            };
            let env = home
                .map(|h| {
                    format!(
                        "  <key>EnvironmentVariables</key>\n  <dict><key>OCTOPUS_HOME</key><string>{}</string></dict>\n",
                        x(&h)
                    )
                })
                .unwrap_or_default();
            format!(
                "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
                 <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
                 <plist version=\"1.0\"><dict>\n\
                 \x20 <key>Label</key><string>{LAUNCH_AGENT}</string>\n\
                 \x20 <key>ProgramArguments</key><array><string>{}</string><string>serve</string><string>--port</string><string>0</string></array>\n\
                 {env}\
                 \x20 <key>RunAtLoad</key><true/>\n\
                 \x20 <key>KeepAlive</key><dict><key>SuccessfulExit</key><false/></dict>\n\
                 </dict></plist>\n",
                x(exe)
            )
        }
    })
}

/// A word of a `.desktop` file's `Exec`, quoted as that format wants. A
/// `%` there starts a field code, even inside quotes.
fn desktop_quote(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '`' | '$' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '%' => out.push_str("%%"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// Text inside double quotes of a systemd unit, where `%` starts a
/// specifier and `$` a variable, also inside quotes.
fn unit_quote(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '"' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '%' => out.push_str("%%"),
            '$' => out.push_str("$$"),
            c => out.push(c),
        }
    }
    out
}

/// Whether the API that runs for `home` is one this program runs, and not
/// the desktop app's own.
fn ours(home: &Path) -> bool {
    let info = octopus_server::server_dir(home).join("server.json");
    let Ok(b) = std::fs::read(info) else {
        return false;
    };
    let v: serde_json::Value = serde_json::from_slice(&b).unwrap_or_default();
    let exe = std::env::current_exe().ok();
    v["exe"]
        .as_str()
        .zip(exe)
        .is_some_and(|(e, me)| Path::new(e) == me.as_path())
}

#[derive(Serialize)]
struct State {
    installed: bool,
    entry: PathBuf,
    running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    port: Option<u16>,
}

pub async fn run(args: ServiceArgs) -> Result<()> {
    let home = octopus_core::home::octopus_home()
        .context("no home directory for Octopus's state; set OCTOPUS_HOME")?;
    let e = entry()?;
    match args.command {
        ServiceCommand::Install => install(&home, &e).await?,
        ServiceCommand::Uninstall => uninstall(&home, &e).await?,
        ServiceCommand::Status => {}
        ServiceCommand::ResetIdentity { yes } => {
            return reset_identity(&home, yes, args.json).await;
        }
    }
    let port = octopus_server::running(&home).await;
    let s = State {
        installed: e.path().is_file(),
        entry: e.path().to_path_buf(),
        running: port.is_some(),
        port,
    };
    if args.json {
        println!("{}", serde_json::to_string_pretty(&json!(s))?);
        return Ok(());
    }
    match (s.installed, s.port) {
        (true, Some(p)) => say!(
            "Octopus's API starts at login ({}) and runs on port {p}. The desktop app uses it.",
            s.entry.display()
        ),
        (true, None) => say!(
            "Octopus's API starts at login ({}), but it is not running now.",
            s.entry.display()
        ),
        (false, Some(p)) => say!("Octopus's API runs on port {p}, but does not start at login."),
        (false, None) => say!("Octopus's API does not start at login, and is not running."),
    }
    Ok(())
}

async fn reset_identity(home: &Path, yes: bool, json: bool) -> Result<()> {
    if octopus_server::running(home).await.is_some() {
        bail!("Octopus runs here. Stop it first: it holds the identity it started with");
    }
    if !yes {
        bail!(
            "this makes a new token for Octopus's API here, and phones that reach this computer \
             have to pair again. Add --yes to do it"
        );
    }
    let old = octopus_core::identity::reset(home)?;
    if json {
        println!("{}", json!({ "replaced": old }));
        return Ok(());
    }
    match old {
        Some(o) => say!(
            "The next start makes a new identity. The old one is in {}.",
            o.display()
        ),
        None => say!("There was no identity yet."),
    }
    Ok(())
}

async fn install(home: &Path, e: &Entry) -> Result<()> {
    let exe = std::env::current_exe()?;
    let p = e.path();
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).with_context(|| format!("creating {}", d.display()))?;
    }
    std::fs::write(p, text(e, &exe)?).with_context(|| format!("writing {}", p.display()))?;
    // Two for one home would take each other's record.
    e.before().remove()?;
    let other = octopus_server::running(home).await.is_some() && !ours(home);
    if other {
        say!(
            "The desktop app's own API runs now. This one starts at your next login; to start \
             it sooner, quit the app and run `octopus service install` again."
        );
    }
    match e {
        Entry::Systemd(_) => {
            systemctl(&["daemon-reload"])?;
            if other {
                systemctl(&["enable", SYSTEMD_UNIT])?;
            } else {
                systemctl(&["enable", "--now", SYSTEMD_UNIT])?;
            }
        }
        Entry::LaunchAgent(_) if other => {}
        Entry::LaunchAgent(path) => {
            let _ = std::process::Command::new("launchctl")
                .arg("unload")
                .arg(path)
                .stderr(Stdio::null())
                .status();
            let ok = std::process::Command::new("launchctl")
                .args(["load", "-w"])
                .arg(path)
                .status()?
                .success();
            if !ok {
                bail!("launchctl did not load {}", path.display());
            }
        }
        Entry::File(path) => {
            if octopus_server::running(home).await.is_none() {
                start_now(path, &exe)?;
            }
        }
    }
    if other {
        return Ok(());
    }
    // It writes where it listens once it does.
    for _ in 0..40 {
        if octopus_server::running(home).await.is_some() {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    bail!("it starts at login now, but did not start yet; try `octopus serve --port 0` to see why")
}

/// Runs the entry once, as login would, apart from this process.
fn start_now(entry: &Path, exe: &Path) -> Result<()> {
    let mut c = if cfg!(windows) {
        let mut c = std::process::Command::new("wscript.exe");
        c.arg("//B").arg(entry);
        c
    } else {
        let mut c = std::process::Command::new(exe);
        c.args(["serve", "--port", "0"]);
        c
    };
    c.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .context("starting Octopus's API")?;
    Ok(())
}

fn systemctl(args: &[&str]) -> Result<()> {
    let ok = std::process::Command::new("systemctl")
        .arg("--user")
        .args(args)
        .stdin(Stdio::null())
        .status()?
        .success();
    if !ok {
        bail!("systemctl --user {} failed", args.join(" "));
    }
    Ok(())
}

async fn uninstall(home: &Path, e: &Entry) -> Result<()> {
    e.before().remove()?;
    e.remove()?;
    stop(home).await
}

/// Stops the API that this program runs as a service, never another one:
/// the desktop app's own server is the app.
async fn stop(home: &Path) -> Result<()> {
    if octopus_server::running(home).await.is_none() {
        return Ok(());
    }
    let info = octopus_server::server_dir(home).join("server.json");
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&info)?)?;
    let exe = std::env::current_exe()?;
    let same = v["exe"]
        .as_str()
        .is_some_and(|e| Path::new(e) == exe.as_path());
    let Some(pid) = v["pid"].as_u64().filter(|_| same) else {
        say!("The API that runs now is the desktop app's own; it was left running.");
        return Ok(());
    };
    let pid = pid.to_string();
    let ok = if cfg!(windows) {
        std::process::Command::new("taskkill")
            .args(["/PID", &pid, "/T", "/F"])
            .stdout(Stdio::null())
            .status()?
            .success()
    } else {
        std::process::Command::new("kill")
            .arg(&pid)
            .status()?
            .success()
    };
    if !ok {
        bail!("could not stop process {pid}");
    }
    for _ in 0..40 {
        if octopus_server::running(home).await.is_none() {
            let _ = std::fs::remove_file(&info);
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    bail!("process {pid} did not stop")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_quoted_for_where_they_go() {
        assert_eq!(unit_quote(r#"/a b/%h/$X/"q"\"#), r#"/a b/%%h/$$X/\"q\"\\"#);
        assert_eq!(desktop_quote("/a b/%f/$X"), r#""/a b/%%f/\$X""#);
    }
}
