//! Phones that are programs (row O-G05, ADR-083): Android's emulators
//! through `adb` and the simulators of Xcode through `simctl`, both of which
//! come with the tools for making apps. An Android phone on a cable is in the
//! list too; it is somebody's own, so the server asks before an agent uses it.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::process::Command;

use crate::{Done, Node, Tree, Way, lock};

const PATIENCE: Duration = Duration::from_secs(30);
/// An app of some size on its way in.
const INSTALL: Duration = Duration::from_secs(300);
/// An emulator that starts for the first time.
const BOOT: Duration = Duration::from_secs(300);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Phone {
    /// What `adb` or `simctl` calls it. One that is off goes by its name.
    pub id: String,
    pub name: String,
    /// `android` or `ios`.
    pub system: String,
    pub on: bool,
    /// Not a program but a thing on a cable.
    pub real: bool,
}

/// What is done with a phone. Places go from 0 to 1, from the top left.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum Do {
    Tap {
        x: f64,
        y: f64,
    },
    /// Taps what a reading named.
    Press {
        name: String,
    },
    Swipe {
        from: (f64, f64),
        to: (f64, f64),
        #[serde(default)]
        ms: Option<u32>,
    },
    Type {
        text: String,
    },
    /// `back`, `home`, `recents`, `enter`, `delete`, `tab`, `power`, `menu`,
    /// `volume_up` or `volume_down`.
    Button {
        button: String,
    },
    /// `portrait`, `landscape`, `upside_down` or `landscape_right`.
    Rotate {
        to: String,
    },
    /// Opens an address, also one of an app.
    Open {
        url: String,
    },
    Install {
        file: PathBuf,
    },
    /// Starts an app by its package or bundle name.
    Launch {
        app: String,
    },
}

fn home() -> Option<PathBuf> {
    ["HOME", "USERPROFILE"]
        .iter()
        .find_map(|k| std::env::var_os(k).filter(|v| !v.is_empty()))
        .map(PathBuf::from)
}

/// A program of Android's kit: from where the kit is, or the PATH.
fn tool(folder: &str, name: &str) -> Option<PathBuf> {
    let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
    let kits = ["ANDROID_HOME", "ANDROID_SDK_ROOT"]
        .iter()
        .filter_map(|k| std::env::var_os(k).filter(|v| !v.is_empty()))
        .map(PathBuf::from);
    let usual = home().into_iter().flat_map(|h| {
        [
            h.join("AppData/Local/Android/Sdk"),
            h.join("Library/Android/sdk"),
            h.join("Android/Sdk"),
        ]
    });
    let path = std::env::var_os("PATH");
    let path = path
        .iter()
        .flat_map(std::env::split_paths)
        .filter(|d| d.is_absolute())
        .map(|d| d.join(&file));
    // The kit somebody named goes before one that is only found.
    let kit = |k: PathBuf| k.join(folder).join(&file);
    kits.map(kit)
        .chain(path)
        .chain(usual.map(kit))
        .find(|p| p.is_file())
}

fn command(program: &Path) -> Command {
    let mut c = Command::new(program);
    c.stdin(Stdio::null()).kill_on_drop(true);
    #[cfg(windows)]
    c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    c
}

async fn run(program: &Path, args: &[&str], patience: Duration) -> Done<Vec<u8>> {
    let name = program
        .file_stem()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned();
    let out = tokio::time::timeout(patience, command(program).args(args).output())
        .await
        .map_err(|_| format!("{name} did not answer in time."))?
        .map_err(|e| format!("{name} did not start: {e}"))?;
    if out.status.success() {
        return Ok(out.stdout);
    }
    let said = if out.stderr.is_empty() {
        &out.stdout
    } else {
        &out.stderr
    };
    let said: String = String::from_utf8_lossy(said)
        .trim()
        .chars()
        .take(600)
        .collect();
    Err(format!("{name}: {said}"))
}

const NO_ADB: &str = "Android's adb is not here. It comes with Android Studio, or with its command line tools; set ANDROID_HOME when they are in a folder of their own.";
const IOS_TAP: &str = "Apple's tools do not tap or type in a simulator. Open the Simulator app and use `director computer --app Simulator`, which can.";

fn adb() -> Done<PathBuf> {
    tool("platform-tools", "adb").ok_or_else(|| NO_ADB.into())
}

/// One word for the shell of the phone, whatever is in it.
fn quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The devices in the answer of `adb devices -l`, with their state.
fn devices(text: &str) -> Vec<(String, String, String)> {
    text.lines()
        .filter(|l| !l.starts_with('*') && !l.starts_with("List of"))
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let (id, state) = (w.next()?, w.next()?);
            let model = w
                .find_map(|x| x.strip_prefix("model:"))
                .unwrap_or(id)
                .replace('_', " ");
            Some((id.to_owned(), state.to_owned(), model))
        })
        .collect()
}

/// The simulators in the answer of `simctl list devices available -j`.
fn simulators(v: &Value) -> Vec<Phone> {
    let mut out = Vec::new();
    for (system, all) in v["devices"].as_object().into_iter().flatten() {
        let Some((_, version)) = system.split_once("SimRuntime.") else {
            continue;
        };
        for d in all.as_array().into_iter().flatten() {
            let (Some(id), Some(name)) = (d["udid"].as_str(), d["name"].as_str()) else {
                continue;
            };
            out.push(Phone {
                id: id.to_owned(),
                name: format!(
                    "{name}, {}",
                    version.replacen('-', " ", 1).replace('-', ".")
                ),
                system: "ios".into(),
                on: d["state"] == "Booted",
                real: false,
            });
        }
    }
    out
}

fn attribute(tag: &str, key: &str) -> Option<String> {
    let from = tag.find(&format!(" {key}=\""))? + key.len() + 3;
    let to = from + tag[from..].find('"')?;
    let s = tag[from..to]
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&#10;", "\n")
        .replace("&amp;", "&");
    Some(s).filter(|s| !s.is_empty())
}

/// What is on the screen, from the XML of `uiautomator dump`, and where.
fn screen(xml: &str) -> Vec<(Node, [i64; 4])> {
    let mut out = Vec::new();
    // How many children each open node had so far.
    let mut open: Vec<i64> = vec![0];
    let mut path: Vec<i64> = Vec::new();
    for tag in xml.split('<').skip(1) {
        if tag.starts_with("/node") {
            open.pop();
            path.pop();
            continue;
        }
        if !tag.starts_with("node ") {
            continue;
        }
        let i = open.last_mut().map_or(0, |n| {
            *n += 1;
            *n - 1
        });
        path.push(i);
        let is = |k: &str| attribute(tag, k).as_deref() == Some("true");
        let class = attribute(tag, "class").unwrap_or_default();
        let kind = class.rsplit('.').next().unwrap_or_default();
        let role = match kind {
            "EditText" | "AutoCompleteTextView" => "textbox".to_owned(),
            "TextView" => "text".to_owned(),
            "ImageButton" => "button".to_owned(),
            "ImageView" => "image".to_owned(),
            k => k.to_lowercase(),
        };
        let mut state = Vec::new();
        for (k, word) in [
            ("checked", "checked"),
            ("selected", "selected"),
            ("focused", "focused"),
            ("password", "password"),
        ] {
            if is(k) {
                state.push(word.to_owned());
            }
        }
        if !is("enabled") {
            state.push("disabled".into());
        }
        let said = attribute(tag, "text").filter(|_| !is("password"));
        let called = attribute(tag, "content-desc").or_else(|| attribute(tag, "hint"));
        let field = role == "textbox";
        let id =
            attribute(tag, "resource-id").and_then(|r| r.rsplit('/').next().map(str::to_owned));
        let clicks = is("clickable") || is("checkable") || field;
        let (name, value) = if field {
            (called.or(id), said)
        } else {
            match (called, said) {
                (Some(c), s) => (Some(c.clone()), s.filter(|s| *s != c)),
                (None, Some(s)) => (Some(s), None),
                (None, None) => (id.filter(|_| clicks), None),
            }
        };
        let at: Vec<i64> = attribute(tag, "bounds")
            .unwrap_or_default()
            .split(|c: char| !c.is_ascii_digit() && c != '-')
            .filter_map(|n| n.parse().ok())
            .collect();
        if let [a, b, c, d] = at[..] {
            out.push((
                Node {
                    path: path.clone(),
                    role,
                    name,
                    value,
                    state,
                    acts: if clicks {
                        vec!["click".into()]
                    } else {
                        Vec::new()
                    },
                },
                [a, b, c, d],
            ));
        }
        if tag.trim_end().ends_with("/>") {
            path.pop();
        } else {
            open.push(0);
        }
    }
    out
}

/// Width and height, from the head of a PNG.
fn size(png: &[u8]) -> Option<(u32, u32)> {
    let n = |i: usize| Some(u32::from_be_bytes(png.get(i..i + 4)?.try_into().ok()?));
    png.starts_with(b"\x89PNG").then_some(())?;
    Some((n(16)?, n(20)?))
}

fn key(button: &str) -> Done<&'static str> {
    Ok(match button {
        "back" => "KEYCODE_BACK",
        "home" => "KEYCODE_HOME",
        "recents" => "KEYCODE_APP_SWITCH",
        "enter" => "KEYCODE_ENTER",
        "delete" => "KEYCODE_DEL",
        "tab" => "KEYCODE_TAB",
        "power" => "KEYCODE_POWER",
        "menu" => "KEYCODE_MENU",
        "volume_up" => "KEYCODE_VOLUME_UP",
        "volume_down" => "KEYCODE_VOLUME_DOWN",
        b => return Err(format!("A phone has no button {b}.")),
    })
}

/// What was last seen of each phone.
#[derive(Default)]
struct Seen {
    size: Option<(u32, u32)>,
    tree: Tree,
}

#[derive(Default)]
pub struct Phones {
    seen: Mutex<HashMap<String, Seen>>,
}

impl Phones {
    /// All that can be used, those that are on first.
    pub async fn list(&self) -> Vec<Phone> {
        self.all().await.0
    }

    /// The same, and why Apple's tools could not say theirs.
    async fn all(&self) -> (Vec<Phone>, Option<String>) {
        let (android, ios) = tokio::join!(android(), ios());
        let (mut all, mut trouble) = (android.unwrap_or_default(), None);
        match ios {
            Ok(l) => all.extend(l),
            Err(e) => trouble = Some(e),
        }
        all.sort_by_key(|p| !p.on);
        (all, trouble)
    }

    /// The phone that is meant, by its id or name. Without one, the only one
    /// that is on.
    pub async fn find(&self, which: Option<&str>) -> Done<Phone> {
        let (all, trouble) = self.all().await;
        // Nobody is told that there is none when nobody could look.
        pick(&all, which).cloned().map_err(|e| match trouble {
            Some(t) if all.is_empty() => format!("{e} {t}"),
            _ => e,
        })
    }

    /// Switches an emulator on, without a window unless one is wanted, and
    /// waits until it can be used.
    pub async fn start(&self, p: &Phone, window: bool) -> Done<Phone> {
        if p.system == "ios" {
            let x = Path::new("/usr/bin/xcrun");
            if !p.on {
                run(x, &["simctl", "boot", &p.id], PATIENCE).await?;
                // The Mac is busy with it, and answers late.
                run(x, &["simctl", "bootstatus", &p.id], BOOT).await?;
            }
            // Also for one that is on without a window.
            if window {
                run(Path::new("/usr/bin/open"), &["-a", "Simulator"], PATIENCE).await?;
            }
            let mut on = p.clone();
            on.on = true;
            return Ok(on);
        }
        if p.on {
            return Ok(p.clone());
        }
        let emulator = tool("emulator", "emulator")
            .ok_or("Android's emulator is not here. Android Studio installs it.")?;
        let mut c = command(&emulator);
        c.args(["-avd", &p.name, "-no-boot-anim"]);
        if !window {
            c.args(["-no-window", "-no-audio"]);
        }
        // It goes on when Director ends, like one that Android Studio opened.
        c.stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(false);
        #[cfg(unix)]
        c.process_group(0);
        let mut child = c
            .spawn()
            .map_err(|e| format!("The emulator did not start: {e}"))?;
        let until = Instant::now() + BOOT;
        let adb = adb()?;
        while Instant::now() < until {
            if let Ok(Some(s)) = child.try_wait() {
                return Err(format!(
                    "The emulator ended at once ({s}). Start it in Android Studio to see why."
                ));
            }
            for x in android().await.unwrap_or_default() {
                if x.on && x.name == p.name {
                    let up = run(
                        &adb,
                        &["-s", &x.id, "shell", "getprop", "sys.boot_completed"],
                        PATIENCE,
                    )
                    .await;
                    if up.is_ok_and(|o| o.trim_ascii() == b"1") {
                        return Ok(x);
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        Err("The emulator did not become ready in time.".into())
    }

    /// Switches an emulator off. A phone of somebody's stays on.
    pub async fn stop(&self, p: &Phone) -> Done {
        if p.real {
            return Err("That is a phone and not an emulator.".into());
        }
        lock(&self.seen).remove(&p.id);
        if p.system == "ios" {
            return run(
                Path::new("/usr/bin/xcrun"),
                &["simctl", "shutdown", &p.id],
                PATIENCE,
            )
            .await
            .map(drop);
        }
        run(&adb()?, &["-s", &p.id, "emu", "kill"], PATIENCE)
            .await
            .map(drop)
    }

    /// Its screen as PNG.
    pub async fn picture(&self, p: &Phone) -> Done<Vec<u8>> {
        on(p)?;
        let png = if p.system == "ios" {
            let f = tempfile::Builder::new()
                .suffix(".png")
                .tempfile()
                .map_err(|e| e.to_string())?;
            let at = f.path().to_string_lossy().into_owned();
            run(
                Path::new("/usr/bin/xcrun"),
                &["simctl", "io", &p.id, "screenshot", "--type=png", &at],
                // The first one after a start takes long on a slow Mac.
                3 * PATIENCE,
            )
            .await?;
            std::fs::read(f.path()).map_err(|e| e.to_string())?
        } else {
            run(
                &adb()?,
                &["-s", &p.id, "exec-out", "screencap", "-p"],
                PATIENCE,
            )
            .await?
        };
        let size = size(&png).ok_or("The phone gave no picture.")?;
        lock(&self.seen).entry(p.id.clone()).or_default().size = Some(size);
        Ok(png)
    }

    async fn dump(&self, p: &Phone) -> Done<Vec<(Node, [i64; 4])>> {
        on(p)?;
        if p.system == "ios" {
            return Err("Apple's tools do not tell what a simulator shows. Take a picture, or use `director computer --app Simulator`.".into());
        }
        let out = run(
            &adb()?,
            &["-s", &p.id, "exec-out", "uiautomator", "dump", "/dev/tty"],
            PATIENCE,
        )
        .await?;
        let xml = String::from_utf8_lossy(&out);
        if !xml.contains("<hierarchy") {
            return Err(format!(
                "The phone does not tell what it shows now: {}",
                xml.trim().chars().take(200).collect::<String>()
            ));
        }
        Ok(screen(&xml))
    }

    /// What the screen says, as lines.
    pub async fn read(&self, p: &Phone, how: &Way) -> Done<Vec<String>> {
        let nodes: Vec<Node> = self.dump(p).await?.into_iter().map(|(n, _)| n).collect();
        let mut seen = lock(&self.seen);
        Ok(seen
            .entry(p.id.clone())
            .or_default()
            .tree
            .lines(&nodes, how))
    }

    /// Where a place from 0 to 1 is in dots.
    async fn dots(&self, p: &Phone, (x, y): (f64, f64)) -> Done<(String, String)> {
        if !(0.0..=1.0).contains(&x) || !(0.0..=1.0).contains(&y) {
            return Err("A place goes from 0 to 1, from the top left.".into());
        }
        let known = lock(&self.seen).get(&p.id).and_then(|s| s.size);
        let (w, h) = match known {
            Some(s) => s,
            None => {
                self.picture(p).await?;
                lock(&self.seen)
                    .get(&p.id)
                    .and_then(|s| s.size)
                    .ok_or("The phone gave no picture.")?
            }
        };
        let at = |v: f64, n: u32| {
            let last = f64::from(n.saturating_sub(1));
            format!("{:.0}", (v * f64::from(n)).min(last))
        };
        Ok((at(x, w), at(y, h)))
    }

    pub async fn act(&self, p: &Phone, what: &Do) -> Done {
        on(p)?;
        if p.system == "ios" {
            let x = Path::new("/usr/bin/xcrun");
            return match what {
                Do::Open { url } => run(x, &["simctl", "openurl", &p.id, url], PATIENCE).await,
                Do::Install { file } => {
                    let f = file.to_string_lossy();
                    run(x, &["simctl", "install", &p.id, &f], INSTALL).await
                }
                Do::Launch { app } => run(x, &["simctl", "launch", &p.id, app], PATIENCE).await,
                _ => Err(IOS_TAP.into()),
            }
            .map(drop);
        }
        let adb = adb()?;
        if let Do::Install { file } = what {
            let f = file.to_string_lossy();
            return run(&adb, &["-s", &p.id, "install", "-r", &f], INSTALL)
                .await
                .map(drop);
        }
        // `adb shell` hands one line to the phone's shell.
        let line = match what {
            Do::Tap { x, y } => {
                let (x, y) = self.dots(p, (*x, *y)).await?;
                format!("input tap {x} {y}")
            }
            Do::Press { name } => {
                let want = lock(&self.seen)
                    .get(&p.id)
                    .and_then(|s| s.tree.node(name))
                    .ok_or_else(|| {
                        format!("Nothing here is called {name}. Read the screen first.")
                    })?;
                // It may have moved since it was read, and something else
                // may be in its place.
                let now = self.dump(p).await?;
                let same = |n: &Node| n.role == want.role && n.name == want.name;
                let (_, [a, b, c, d]) = now
                    .iter()
                    .find(|(n, _)| same(n) && n.path == want.path)
                    .or_else(|| {
                        let mut all = now.iter().filter(|(n, _)| same(n) && n.name.is_some());
                        all.next().filter(|_| all.next().is_none())
                    })
                    .ok_or("It is no longer there. Read the screen again.")?;
                format!("input tap {} {}", (a + c) / 2, (b + d) / 2)
            }
            Do::Swipe { from, to, ms } => {
                let (a, b) = self.dots(p, *from).await?;
                let (c, d) = self.dots(p, *to).await?;
                let ms = ms.unwrap_or(300).clamp(20, 10_000);
                format!("input swipe {a} {b} {c} {d} {ms}")
            }
            Do::Type { text } => {
                if !text.chars().all(|c| c == ' ' || c.is_ascii_graphic()) {
                    return Err("adb types only plain letters, digits and signs, on one line. Press enter with `button enter`.".into());
                }
                // `input` takes %s for a blank, so a % of its own before an
                // s must not stand in one word with it.
                let words = text.replace("%s", "%\u{0}s");
                let parts: Vec<String> = words
                    .split('\u{0}')
                    .filter(|t| !t.is_empty())
                    .map(|t| format!("input text {}", quoted(&t.replace(' ', "%s"))))
                    .collect();
                if parts.is_empty() {
                    return Ok(());
                }
                parts.join(" && ")
            }
            Do::Button { button } => format!("input keyevent {}", key(button)?),
            Do::Rotate { to } => {
                let n = match to.as_str() {
                    "portrait" => 0,
                    "landscape" | "landscape_left" => 1,
                    "upside_down" => 2,
                    "landscape_right" => 3,
                    t => return Err(format!("A phone cannot be turned to {t}.")),
                };
                format!(
                    "settings put system accelerometer_rotation 0 && settings put system user_rotation {n}"
                )
            }
            Do::Open { url } => {
                format!("am start -a android.intent.action.VIEW -d {}", quoted(url))
            }
            Do::Launch { app } => {
                format!(
                    "monkey -p {} -c android.intent.category.LAUNCHER 1",
                    quoted(app)
                )
            }
            Do::Install { .. } => return Ok(()),
        };
        let out = run(&adb, &["-s", &p.id, "shell", &line], PATIENCE).await?;
        if matches!(what, Do::Rotate { .. })
            && let Some(s) = lock(&self.seen).get_mut(&p.id)
        {
            s.size = None;
        }
        // `am` says that it failed, and still ends well.
        let said = String::from_utf8_lossy(&out);
        match said.lines().find(|l| l.starts_with("Error")) {
            Some(e) => Err(e.trim().to_owned()),
            None => Ok(()),
        }
    }

    /// The last lines of its log.
    pub async fn log(&self, p: &Phone, lines: u32) -> Done<String> {
        on(p)?;
        let n = lines.clamp(1, 5000).to_string();
        let out = if p.system == "ios" {
            run(
                Path::new("/usr/bin/xcrun"),
                &[
                    "simctl", "spawn", &p.id, "log", "show", "--last", "1m", "--style", "compact",
                ],
                PATIENCE,
            )
            .await?
        } else {
            run(&adb()?, &["-s", &p.id, "logcat", "-d", "-t", &n], PATIENCE).await?
        };
        let all = String::from_utf8_lossy(&out);
        let all: Vec<&str> = all.lines().collect();
        let from = all.len().saturating_sub(lines.clamp(1, 5000) as usize);
        Ok(all[from..].join("\n"))
    }
}

fn on(p: &Phone) -> Done {
    if p.on {
        return Ok(());
    }
    Err(format!(
        "{} is off. `director phone start` switches it on.",
        p.name
    ))
}

fn pick<'a>(all: &'a [Phone], which: Option<&str>) -> Done<&'a Phone> {
    let names = |l: &[&Phone]| {
        l.iter()
            .map(|p| format!("{} ({})", p.name, p.id))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let hits: Vec<&Phone> = match which {
        Some(w) => {
            let same = |p: &&Phone| p.id == w || p.name.eq_ignore_ascii_case(w);
            let mut h: Vec<&Phone> = all.iter().filter(same).collect();
            if h.is_empty() {
                let w = w.to_lowercase();
                h = all
                    .iter()
                    .filter(|p| p.name.to_lowercase().contains(&w))
                    .collect();
            }
            h
        }
        // Somebody's own phone is never meant by saying nothing.
        None => all.iter().filter(|p| p.on && !p.real).collect(),
    };
    match (&hits[..], which) {
        ([one], _) => Ok(one),
        ([], Some(w)) => Err(format!(
            "There is no phone {w:?}. `director phone list` shows them."
        )),
        ([], None) => Err("No emulator is on. `director phone list` shows them, and `director phone start` switches one on.".into()),
        (many, _) => Err(format!("Which one? {}", names(many))),
    }
}

async fn android() -> Done<Vec<Phone>> {
    let adb = adb()?;
    let out = run(&adb, &["devices", "-l"], PATIENCE).await?;
    let mut all = Vec::new();
    for (id, state, model) in devices(&String::from_utf8_lossy(&out)) {
        let real = !id.starts_with("emulator-");
        let name = if real {
            model
        } else {
            let own = run(&adb, &["-s", &id, "emu", "avd", "name"], PATIENCE).await;
            own.ok()
                .and_then(|o| {
                    let o = String::from_utf8_lossy(&o).into_owned();
                    o.lines().next().map(|l| l.trim().to_owned())
                })
                .filter(|n| !n.is_empty() && n != "OK")
                .unwrap_or(model)
        };
        all.push(Phone {
            id,
            name,
            system: "android".into(),
            on: state == "device",
            real,
        });
    }
    if let Some(e) = tool("emulator", "emulator")
        && let Ok(o) = run(&e, &["-list-avds"], PATIENCE).await
    {
        for name in String::from_utf8_lossy(&o).lines().map(str::trim) {
            // Newer ones say more than names there.
            let plain = !name.is_empty() && !name.contains([' ', '|']);
            if plain && !all.iter().any(|p| p.name == name) {
                all.push(Phone {
                    id: name.to_owned(),
                    name: name.to_owned(),
                    system: "android".into(),
                    on: false,
                    real: false,
                });
            }
        }
    }
    Ok(all)
}

async fn ios() -> Done<Vec<Phone>> {
    if !cfg!(target_os = "macos") {
        return Ok(Vec::new());
    }
    let out = run(
        Path::new("/usr/bin/xcrun"),
        &["simctl", "list", "devices", "available", "-j"],
        3 * PATIENCE,
    )
    .await?;
    Ok(simulators(
        &serde_json::from_slice(&out).map_err(|e| e.to_string())?,
    ))
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn devices_and_simulators_are_listed() {
        let d = devices(
            "* daemon started successfully\nList of devices attached\nemulator-5554 device product:sdk model:sdk_gphone64 transport_id:1\nR58M unauthorized usb:1-1\n\n",
        );
        assert_eq!(
            d[0],
            (
                "emulator-5554".into(),
                "device".into(),
                "sdk gphone64".into()
            )
        );
        assert_eq!(d[1].1, "unauthorized");
        let s = simulators(
            &json!({"devices": {"com.apple.CoreSimulator.SimRuntime.iOS-26-1": [
                {"udid": "A-1", "name": "iPhone 17", "state": "Booted"}, {"udid": "A-2", "name": "iPad", "state": "Shutdown"}]}}),
        );
        assert_eq!((s[0].name.as_str(), s[0].on), ("iPhone 17, iOS 26.1", true));
        assert!(!s[1].on);
    }

    #[test]
    fn a_phone_on_a_cable_is_never_meant_by_saying_nothing() {
        let p = |id: &str, on, real| Phone {
            id: id.into(),
            name: format!("Phone {id}"),
            system: "android".into(),
            on,
            real,
        };
        let all = [
            p("R58", true, true),
            p("emulator-5554", true, false),
            p("Pixel", false, false),
        ];
        assert_eq!(pick(&all, None).expect("the emulator").id, "emulator-5554");
        assert_eq!(pick(&all, Some("R58")).expect("by id").id, "R58");
        assert!(
            pick(&all, Some("phone"))
                .expect_err("three")
                .contains("R58")
        );
        assert!(
            pick(&all[..1], None)
                .expect_err("none")
                .contains("No emulator")
        );
    }

    const XML: &str = r#"<?xml version='1.0'?><hierarchy rotation="0"><node index="0" text="" class="android.widget.FrameLayout" clickable="false" enabled="true" bounds="[0,0][1080,2400]"><node index="0" text="Sign in &amp; go" class="android.widget.Button" resource-id="app:id/go" clickable="true" enabled="true" bounds="[40,100][500,200]" /><node index="1" text="hunter2" content-desc="Password" class="android.widget.EditText" password="true" clickable="true" enabled="true" bounds="[40,300][500,400]" /></node></hierarchy>UI hierchary dumped to: /dev/tty"#;

    #[test]
    fn a_screen_reads_as_lines() {
        let s = screen(XML);
        assert_eq!(s[1].1, [40, 100, 500, 200]);
        assert_eq!(
            (&s[1].0.path[..], &s[2].0.path[..]),
            (&[0, 0][..], &[0, 1][..])
        );
        let nodes: Vec<Node> = s.into_iter().map(|(n, _)| n).collect();
        let lines = Tree::default().lines(&nodes, &Way::default());
        assert_eq!(
            lines,
            [
                "button \"Sign in & go\" [e1]",
                "textbox \"Password\" [e2] (password)"
            ]
        );
    }

    #[test]
    fn words_reach_the_phone_as_they_are() {
        assert_eq!(quoted("it's $(x)"), r"'it'\''s $(x)'");
        assert!(key("back").is_ok() && key("reboot").is_err());
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend(1080u32.to_be_bytes());
        png.extend(2400u32.to_be_bytes());
        assert_eq!(size(&png), Some((1080, 2400)));
        assert_eq!(size(b"error: closed"), None);
    }
}
