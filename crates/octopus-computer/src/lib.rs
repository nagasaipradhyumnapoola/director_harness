//! Other apps of the computer, for agents (row O-G04, ADR-082): which run,
//! what their windows say, and using them. Each system has its own way in,
//! the one its screen readers use, and a small helper that knows it. The
//! helper is a script in the language that comes with the system, so nothing
//! here is `unsafe` and nothing has to be installed.
//!
//! What can be done by name is done without the pointer, the keyboard or the
//! front window, so the user goes on working. The rest says so and is refused
//! until somebody asks for it with `front`.

pub mod phone;
mod read;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

pub use read::{Node, Tree, Way};

pub type Done<T = ()> = Result<T, String>;

/// The longest answer: a large app that is read whole.
const PATIENCE: Duration = Duration::from_secs(30);
/// The first answer comes after the helper is compiled.
const START: Duration = Duration::from_secs(60);
/// A helper nobody asked anything for this long is ended.
const IDLE: Duration = Duration::from_secs(300);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Window {
    pub id: i64,
    pub title: String,
    /// It is minimised.
    pub hidden: bool,
    pub front: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct App {
    /// What the app is to the system: its program, or its bundle's name.
    pub id: String,
    pub name: String,
    pub pid: u32,
    pub windows: Vec<Window>,
}

impl App {
    /// Octopus itself. An agent that could press its buttons could allow
    /// itself everything.
    pub fn is_octopus(&self) -> bool {
        // And one from before it had this name (ADR-103).
        ["octopus", "director"].iter().any(|n| {
            [
                n.to_string(),
                format!("{n}-desktop"),
                format!("dev.{n}.desktop"),
            ]
            .iter()
            .any(|n| self.program().eq_ignore_ascii_case(n))
        })
    }

    /// Why somebody should think twice before an agent may use it: it is a
    /// `terminal`, where anything can be run, holds `secrets`, or changes the
    /// `system`.
    pub fn risk(&self) -> Option<&'static str> {
        const RISKS: [(&str, &[&str]); 3] = [
            (
                "terminal",
                &[
                    "windowsterminal",
                    "cmd",
                    "powershell",
                    "pwsh",
                    "conhost",
                    "openconsole",
                    "mintty",
                    "alacritty",
                    "wezterm-gui",
                    "kitty",
                    "ghostty",
                    "konsole",
                    "xterm",
                    "gnome-terminal-server",
                    "ptyxis",
                    "com.apple.terminal",
                    "com.googlecode.iterm2",
                    "com.mitchellh.ghostty",
                    "net.kovidgoyal.kitty",
                ],
            ),
            (
                "secrets",
                &[
                    "1password",
                    "keepass",
                    "keepassxc",
                    "bitwarden",
                    "seahorse",
                    "com.1password.1password",
                    "com.bitwarden.desktop",
                    "org.keepassxc.keepassxc",
                    "com.apple.keychainaccess",
                    "com.apple.passwords",
                ],
            ),
            (
                "system",
                &[
                    "systemsettings",
                    "regedit",
                    "mmc",
                    "taskmgr",
                    "control",
                    "gnome-control-center",
                    "com.apple.systempreferences",
                    "com.apple.activitymonitor",
                ],
            ),
        ];
        let file = self.program().to_lowercase();
        RISKS
            .iter()
            .find(|(_, all)| all.contains(&file.as_str()))
            .map(|(why, _)| *why)
    }

    fn program(&self) -> &str {
        let file = self.id.rsplit(['/', '\\']).next().unwrap_or(&self.id);
        file.strip_suffix(".exe").unwrap_or(file)
    }

    /// The window that is meant: by its number or title, or else the one in
    /// front, or the first that is not minimised.
    pub fn window(&self, which: Option<&str>) -> Done<&Window> {
        let Some(w) = which else {
            let w = &self.windows;
            return w
                .iter()
                .find(|w| w.front)
                .or_else(|| w.iter().find(|w| !w.hidden))
                .or_else(|| w.first())
                .ok_or_else(|| format!("{} has no window.", self.name));
        };
        self.windows
            .iter()
            .find(|x| x.id.to_string() == w || x.title == w)
            .or_else(|| {
                let w = w.to_lowercase();
                let mut hit = self
                    .windows
                    .iter()
                    .filter(|x| x.title.to_lowercase().contains(&w));
                hit.next().filter(|_| hit.next().is_none())
            })
            .ok_or_else(|| {
                let all: Vec<String> = self
                    .windows
                    .iter()
                    .map(|w| format!("{} {:?}", w.id, w.title))
                    .collect();
                format!(
                    "{} has no such window. It has: {}",
                    self.name,
                    all.join(", ")
                )
            })
    }
}

/// The app that `what` names: its id, its name, or `pid:` and a number.
pub fn pick<'a>(apps: &'a [App], what: &str) -> Done<&'a App> {
    if let Some(p) = what.strip_prefix("pid:") {
        return apps
            .iter()
            .find(|a| a.pid.to_string() == p)
            .ok_or_else(|| format!("No app with a window has the number {p}."));
    }
    let low = what.to_lowercase();
    let same = |f: &dyn Fn(&App) -> bool| apps.iter().filter(|a| f(a)).collect::<Vec<_>>();
    let mut hits = same(&|a| a.id.eq_ignore_ascii_case(what) || a.name.to_lowercase() == low);
    if hits.is_empty() && !low.is_empty() {
        hits =
            same(&|a| a.name.to_lowercase().contains(&low) || a.id.to_lowercase().contains(&low));
    }
    match hits[..] {
        [one] => Ok(one),
        [] => Err(format!(
            "No app {what:?} has a window open. `octopus computer apps` lists them."
        )),
        _ => {
            let all: Vec<String> = hits
                .iter()
                .map(|a| format!("{} (pid:{})", a.name, a.pid))
                .collect();
            Err(format!(
                "Several apps are meant by {what:?}. Say which: {}",
                all.join(", ")
            ))
        }
    }
}

/// What is done in a window.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Do {
    /// `click`, `right`, `double`, `expand`, `collapse`, `set`, `add` or
    /// `scroll`, with what a reading named.
    Act {
        name: String,
        what: String,
        #[serde(default)]
        text: Option<String>,
    },
    /// Types where the cursor is.
    Type { text: String },
    /// Presses keys together, such as `ctrl+a`.
    Keys { keys: String },
    /// Clicks a place of the window, or drags from there.
    Point {
        x: f64,
        y: f64,
        #[serde(default)]
        how: Option<String>,
        #[serde(default)]
        to: Option<(f64, f64)>,
    },
}

/// Keys that end or leave the app, lock the computer or switch elsewhere.
/// What an agent may use is one app, and not the way out of it.
fn way_out(keys: &str) -> bool {
    let k: Vec<String> = keys.split('+').map(|k| k.trim().to_lowercase()).collect();
    let has = |n: &[&str]| k.iter().any(|k| n.contains(&k.as_str()));
    let cmd = has(&["cmd", "command"]);
    let alt = has(&["alt", "option"]);
    let ctrl = has(&["ctrl", "control"]);
    let f_key = k
        .iter()
        .any(|k| k.strip_prefix('f').is_some_and(|n| n.parse::<u8>().is_ok()));
    (cmd && has(&["q", "tab", "space"]))
        || (cmd && alt && has(&["esc", "escape"]))
        || (alt && has(&["f4", "tab", "esc", "escape", "space"]))
        || (ctrl && has(&["esc", "escape", "q"]))
        || (ctrl && alt && (f_key || has(&["delete", "l", "t", "backspace"])))
}

struct Helper {
    child: Child,
    to: ChildStdin,
    from: Lines<BufReader<ChildStdout>>,
    last: u64,
    used: Instant,
}

/// Another helper than the system's own, as a list of words in JSON: for tests,
/// which must not touch anybody's apps.
pub const HELPER: &str = "OCTOPUS_COMPUTER_HELPER";

pub struct Desktop {
    /// Where the helper's files are put.
    dir: PathBuf,
    now: tokio::sync::Mutex<Option<Helper>>,
    /// What was read of each window, by program and window.
    seen: Mutex<HashMap<(u32, i64), Tree>>,
}

impl Desktop {
    pub fn new(dir: &Path) -> Self {
        Self {
            dir: dir.to_owned(),
            now: tokio::sync::Mutex::new(None),
            seen: Mutex::default(),
        }
    }

    fn command(&self) -> Done<Command> {
        if let Ok(own) = std::env::var(HELPER) {
            let words: Vec<String> =
                serde_json::from_str(&own).map_err(|e| format!("{HELPER}: {e}"))?;
            let (program, args) = words.split_first().ok_or("no helper is named")?;
            let mut c = Command::new(program);
            c.args(args);
            return Ok(c);
        }
        let put = |name: &str, text: &str| -> Done<PathBuf> {
            std::fs::create_dir_all(&self.dir)
                .and_then(|()| std::fs::write(self.dir.join(name), text))
                .map(|()| self.dir.join(name))
                .map_err(|e| format!("{}: {e}", self.dir.display()))
        };
        if cfg!(windows) {
            put("windows.cs", include_str!("windows.cs"))?;
            let f = put("windows.ps1", include_str!("windows.ps1"))?;
            // By its full path: another program of that name in the project
            // must not be taken for it.
            let root = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
            let mut c = Command::new(
                Path::new(&root).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"),
            );
            c.args(["-NoLogo", "-NoProfile", "-NonInteractive"])
                .args(["-ExecutionPolicy", "Bypass", "-File"])
                .arg(f);
            #[cfg(windows)]
            c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
            Ok(c)
        } else if cfg!(target_os = "macos") {
            let f = put("macos.js", include_str!("macos.js"))?;
            let mut c = Command::new("/usr/bin/osascript");
            c.args(["-l", "JavaScript"]).arg(f);
            Ok(c)
        } else if cfg!(target_os = "linux") {
            let f = put("linux.py", include_str!("linux.py"))?;
            // The system's own: that of an environment lacks the bindings.
            let own = Path::new("/usr/bin/python3");
            let mut c = Command::new(if own.exists() {
                own
            } else {
                Path::new("python3")
            });
            c.arg("-I").arg(f).env("NO_AT_BRIDGE", "1");
            Ok(c)
        } else {
            Err("Octopus cannot use the apps of this system.".into())
        }
    }

    async fn start(&self) -> Done<Helper> {
        let mut c = self.command()?;
        c.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut child = c
            .spawn()
            .map_err(|e| format!("The helper for apps did not start: {e}"))?;
        let (Some(to), Some(from)) = (child.stdin.take(), child.stdout.take()) else {
            return Err("The helper for apps did not start.".into());
        };
        Ok(Helper {
            child,
            to,
            from: BufReader::new(from).lines(),
            last: 0,
            used: Instant::now(),
        })
    }

    /// One question and its answer. The next waits: an app is used by one at
    /// a time.
    async fn ask(&self, mut q: Value) -> Done<Value> {
        let mut now = self.now.lock().await;
        let (mut h, patience) = match now.take() {
            Some(h) => (h, PATIENCE),
            None => (self.start().await?, START),
        };
        h.last += 1;
        q["id"] = json!(h.last);
        let answer = tokio::time::timeout(patience, async {
            let gone = |e: std::io::Error| format!("The helper for apps ended: {e}");
            h.to.write_all(format!("{q}\n").as_bytes())
                .await
                .map_err(gone)?;
            h.to.flush().await.map_err(gone)?;
            while let Some(line) = h.from.next_line().await.map_err(gone)? {
                // Whatever else a library prints is not for us.
                let Ok(v) = serde_json::from_str::<Value>(&line) else {
                    continue;
                };
                if v["id"] == q["id"] {
                    return Ok(v);
                }
            }
            Err(String::new())
        })
        .await;
        match answer {
            Ok(Ok(mut v)) => {
                h.used = Instant::now();
                *now = Some(h);
                match v["error"].as_str() {
                    Some(e) => Err(e.to_owned()),
                    None => Ok(v["ok"].take()),
                }
            }
            Ok(Err(why)) if !why.is_empty() => Err(why),
            Ok(Err(_)) => {
                // It ended without a word to us; what it told its user helps.
                let said = tokio::time::timeout(Duration::from_secs(3), h.child.wait_with_output())
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .map(|o| String::from_utf8_lossy(&o.stderr).trim().to_owned())
                    .unwrap_or_default();
                let said: String = said.chars().take(600).collect();
                Err(format!("The helper for apps ended. {said}"))
            }
            // Dropped, and with it ended: its answer would come for the next.
            Err(_) => Err("The app did not answer in time.".into()),
        }
    }

    /// Ends the helper when nobody needs it any more.
    pub async fn rest(&self) {
        let mut now = self.now.lock().await;
        if now.as_ref().is_some_and(|h| h.used.elapsed() > IDLE) {
            *now = None;
            lock(&self.seen).clear();
        }
    }

    /// Whether it works here, and what is missing when not.
    pub async fn check(&self) -> Done<Value> {
        self.ask(json!({"do": "check"})).await
    }

    /// The apps that have a window, without Octopus.
    pub async fn apps(&self) -> Done<Vec<App>> {
        let v = self.ask(json!({"do": "apps"})).await?;
        let all: Vec<App> = serde_json::from_value(v).map_err(|e| e.to_string())?;
        Ok(all.into_iter().filter(|a| !a.is_octopus()).collect())
    }

    pub async fn launch(&self, name: &str) -> Done {
        self.ask(json!({"do": "launch", "name": name}))
            .await
            .map(drop)
    }

    /// What a window says, as lines.
    pub async fn read(&self, app: &App, w: &Window, how: &Way) -> Done<Vec<String>> {
        let v = self
            .ask(json!({"do": "read", "pid": app.pid, "window": w.id, "title": w.title, "menus": how.menus}))
            .await?;
        let nodes: Vec<Node> =
            serde_json::from_value(v["nodes"].clone()).map_err(|e| e.to_string())?;
        let mut seen = lock(&self.seen);
        let tree = seen.entry((app.pid, w.id)).or_default();
        let mut lines = tree.lines(&nodes, how);
        if let Some(n) = v["more"].as_u64().filter(|n| *n > 0) {
            lines.push(format!("… {n} more parts are not shown"));
        }
        Ok(lines)
    }

    /// Whether this window was read, so that what changes in it can be told.
    pub fn was_read(&self, app: &App, w: &Window) -> bool {
        lock(&self.seen)
            .get(&(app.pid, w.id))
            .is_some_and(Tree::was_read)
    }

    /// Does something in a window. True when that is in front afterwards.
    pub async fn act(&self, app: &App, w: &Window, what: &Do, front: bool) -> Done<bool> {
        let mut q = json!({"pid": app.pid, "window": w.id, "title": w.title, "front": front});
        match what {
            Do::Act { name, what, text } => {
                let node = lock(&self.seen)
                    .get(&(app.pid, w.id))
                    .and_then(|t| t.node(name))
                    .ok_or_else(|| {
                        format!("Nothing here is called {name}. Read the window first.")
                    })?;
                q["do"] = json!("act");
                q["what"] = json!(what);
                q["text"] = json!(text);
                q["path"] = json!(node.path);
                q["role"] = json!(node.role);
                q["name"] = json!(node.name);
            }
            Do::Type { text } => {
                q["do"] = json!("type");
                q["text"] = json!(text);
            }
            Do::Keys { keys } => {
                if way_out(keys) {
                    return Err(format!(
                        "{keys} closes or leaves the app, or locks the computer. That is for the user to do."
                    ));
                }
                q["do"] = json!("keys");
                q["keys"] = json!(keys);
            }
            Do::Point { x, y, how, to } => {
                q["do"] = json!("point");
                q["x"] = json!(x);
                q["y"] = json!(y);
                q["how"] = json!(how);
                if let Some((x, y)) = to {
                    q["to_x"] = json!(x);
                    q["to_y"] = json!(y);
                }
            }
        }
        Ok(self.ask(q).await?["front"] == true)
    }

    /// A window as PNG in base64.
    pub async fn picture(&self, app: &App, w: &Window) -> Done<String> {
        let v = self
            .ask(json!({"do": "picture", "pid": app.pid, "window": w.id, "title": w.title}))
            .await?;
        v["png"]
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| "There is no picture.".into())
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn app(id: &str, name: &str, pid: u32) -> App {
        let w = |id, title: &str, hidden| Window {
            id,
            title: title.into(),
            hidden,
            front: false,
        };
        App {
            id: id.into(),
            name: name.into(),
            pid,
            windows: vec![
                w(1, "Old", true),
                w(2, "Letter to Ann", false),
                w(3, "Letters", false),
            ],
        }
    }

    #[test]
    fn an_app_is_found_by_what_people_call_it() {
        let all = [
            app(r"C:\Windows\notepad.exe", "Notepad", 7),
            app(r"C:\a\code.exe", "Code", 8),
            app(r"C:\b\code.exe", "Code", 9),
        ];
        assert_eq!(pick(&all, "notepad").expect("name").pid, 7);
        assert_eq!(pick(&all, "note").expect("part of it").pid, 7);
        assert_eq!(pick(&all, "pid:9").expect("number").pid, 9);
        assert_eq!(pick(&all, r"c:\A\code.exe").expect("id").pid, 8);
        assert!(pick(&all, "code").expect_err("two").contains("pid:8"));
        assert!(pick(&all, "").is_err() && pick(&all, "x").is_err());
    }

    #[test]
    fn a_window_is_the_one_that_is_meant() {
        let a = app("x", "Writer", 1);
        assert_eq!(a.window(None).expect("first shown").id, 2);
        assert_eq!(a.window(Some("3")).expect("number").id, 3);
        assert_eq!(a.window(Some("to ann")).expect("part").id, 2);
        let e = a.window(Some("letter")).expect_err("two");
        assert!(e.contains("Letters"), "{e}");
    }

    #[test]
    fn octopus_is_not_for_agents() {
        for id in [
            r"C:\Program Files\Octopus\octopus-desktop.exe",
            r"C:\x\Octopus.exe",
            "/usr/bin/octopus",
            "dev.octopus.desktop",
            "dev.director.desktop",
        ] {
            assert!(app(id, "Octopus", 1).is_octopus(), "{id}");
        }
        assert!(!app("/usr/bin/directory-viewer", "Folders", 1).is_octopus());
    }

    #[test]
    fn some_apps_deserve_a_second_thought() {
        let risk = |id: &str| app(id, "x", 1).risk();
        assert_eq!(risk(r"C:\Windows\System32\cmd.exe"), Some("terminal"));
        assert_eq!(risk("com.apple.Terminal"), Some("terminal"));
        assert_eq!(risk("/usr/bin/keepassxc"), Some("secrets"));
        assert_eq!(risk(r"C:\Windows\notepad.exe"), None);
    }

    #[test]
    fn keys_that_leave_the_app_are_the_users() {
        for k in [
            "alt+F4",
            "Alt+Tab",
            "cmd+q",
            "cmd+option+esc",
            "ctrl+alt+delete",
            "ctrl+alt+F2",
            "Ctrl+Esc",
        ] {
            assert!(way_out(k), "{k}");
        }
        for k in ["ctrl+a", "Enter", "f4", "shift+tab", "cmd+s", "alt+f"] {
            assert!(!way_out(k), "{k}");
        }
    }
}
