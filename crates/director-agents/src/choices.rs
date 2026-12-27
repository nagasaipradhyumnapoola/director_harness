//! What an agent's own interface can be told when it starts: which model,
//! and how much it may do without asking (parity rows O-A03 and O-A08,
//! ADR-066).
//!
//! Only flags the vendor documents for the interface are here. An agent
//! that is missing starts as it always does, and the app offers no choice.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use serde::Serialize;

use crate::detect::locate;
use crate::registry::AgentSpec;
use crate::settings::{self, Mode};
use crate::shim;

/// `{model}` is a placeholder. An empty list: it cannot be told.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Choices {
    pub model: &'static [&'static str],
    /// `{effort}` is a placeholder: how long it thinks.
    pub effort: &'static [&'static str],
    /// The efforts the vendor names, from little to much.
    pub efforts: &'static [&'static str],
    /// Changes files without asking; asks for the rest.
    pub edits: &'static [&'static str],
    /// Asks for nothing.
    pub full: &'static [&'static str],
    /// Prints the models it can use, one a line.
    pub list: &'static [&'static str],
    /// Names that always work, where the vendor has such.
    pub usual: &'static [&'static str],
    /// Keeps it apart from a background server that all of them share.
    pub alone: Option<&'static str>,
}

const NONE: Choices = Choices {
    model: &[],
    effort: &[],
    efforts: &[],
    edits: &[],
    full: &[],
    list: &[],
    usual: &[],
    alone: None,
};

pub fn choices(agent: &str) -> Choices {
    match agent {
        "claude" => Choices {
            model: &["--model", "{model}"],
            effort: &["--effort", "{effort}"],
            efforts: &["low", "medium", "high", "xhigh", "max"],
            edits: &["--permission-mode", "acceptEdits"],
            full: &["--dangerously-skip-permissions"],
            usual: &["fable", "opus", "sonnet", "haiku"],
            ..NONE
        },
        "codex" => Choices {
            model: &["-m", "{model}"],
            effort: &["-c", "model_reasoning_effort={effort}"],
            efforts: &["low", "medium", "high", "xhigh"],
            edits: &["--sandbox", "workspace-write"],
            full: &["--dangerously-bypass-approvals-and-sandbox"],
            alone: Some("--no-daemon"),
            ..NONE
        },
        "gemini" => Choices {
            model: &["-m", "{model}"],
            edits: &["--approval-mode", "auto_edit"],
            full: &["--approval-mode", "yolo"],
            ..NONE
        },
        "qwen" => Choices {
            model: &["-m", "{model}"],
            edits: &["--approval-mode", "auto-edit"],
            full: &["--approval-mode", "yolo"],
            ..NONE
        },
        "cursor" => Choices {
            model: &["--model", "{model}"],
            full: &["--force"],
            list: &["--list-models"],
            ..NONE
        },
        "copilot" => Choices {
            model: &["--model", "{model}"],
            edits: &["--allow-tool=write"],
            full: &["--allow-all-tools"],
            usual: &["auto"],
            ..NONE
        },
        "antigravity" => Choices {
            model: &["--model", "{model}"],
            effort: &["--effort", "{effort}"],
            efforts: &["low", "medium", "high", "xhigh", "max"],
            edits: &["--mode", "accept-edits"],
            full: &["--dangerously-skip-permissions"],
            ..NONE
        },
        "omp" => Choices {
            model: &["--model", "{model}"],
            effort: &["--thinking", "{effort}"],
            efforts: &["minimal", "low", "medium", "high", "xhigh", "max"],
            edits: &["--approval-mode", "write"],
            full: &["--approval-mode", "yolo"],
            ..NONE
        },
        "aider" => Choices {
            model: &["--model", "{model}"],
            full: &["--yes-always"],
            ..NONE
        },
        _ => NONE,
    }
}

/// A model's name goes on a command line, which `cmd.exe` may read.
pub fn check_model(m: &str) -> Result<(), String> {
    let ok = !m.is_empty()
        && m.len() <= 120
        && !m.starts_with('-')
        && m.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-/:@[]".contains(c));
    if ok {
        Ok(())
    } else {
        Err(format!("{m:?} is not a model's name"))
    }
}

/// An effort's name goes there as well. Which ones there are depends on the
/// model, so one that is not listed is the agent's to refuse.
pub fn check_effort(e: &str) -> Result<(), String> {
    let ok = !e.is_empty() && e.len() <= 20 && e.bytes().all(|c| c.is_ascii_lowercase());
    if ok {
        Ok(())
    } else {
        Err(format!("{e:?} is not an effort"))
    }
}

/// What tells `a` how long to think.
pub fn effort_args(a: &AgentSpec, effort: &str) -> Result<Vec<String>, String> {
    check_effort(effort)?;
    let how = choices(a.id).effort;
    if how.is_empty() {
        return Err(format!("{} cannot be told how long to think", a.name));
    }
    Ok(how.iter().map(|x| x.replace("{effort}", effort)).collect())
}

/// What is said for one start alone. An empty model or effort is the
/// agent's usual one.
#[derive(Debug, Clone, Copy, Default)]
pub struct Told<'a> {
    pub model: Option<&'a str>,
    pub effort: Option<&'a str>,
    pub mode: Option<Mode>,
}

/// How an agent starts this time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Start {
    pub args: Vec<String>,
    /// It will ask for nothing.
    pub full: bool,
}

/// What this start says goes before what the user chose for the agent. A
/// choice the agent cannot be told is refused when asked for now, and left
/// out when it was saved.
pub fn start(home: &Path, a: &AgentSpec, told: Told<'_>) -> Result<Start, String> {
    let Told {
        model,
        effort,
        mode,
    } = told;
    let can = choices(a.id);
    let saved = settings::load(home)?.remove(a.id).unwrap_or_default();
    let mut out = Start::default();
    let model = model.map(str::to_owned).or(saved.model);
    if let Some(m) = model.filter(|m| !m.is_empty()) {
        check_model(&m)?;
        if can.model.is_empty() {
            return Err(format!("{} cannot be told which model to use", a.name));
        }
        out.args
            .extend(can.model.iter().map(|x| x.replace("{model}", &m)));
    }
    let effort = effort.map(str::to_owned).or(saved.effort);
    if let Some(e) = effort.filter(|e| !e.is_empty()) {
        out.args.extend(effort_args(a, &e)?);
    }
    let flags = match mode.or(saved.permissions) {
        None | Some(Mode::Ask) => return Ok(out),
        Some(Mode::Edits) => can.edits,
        Some(Mode::Full) => can.full,
    };
    if flags.is_empty() {
        return match mode {
            Some(_) => Err(format!("{} cannot be started that way", a.name)),
            None => Ok(out),
        };
    }
    out.full = flags == can.full;
    out.args.extend(flags.iter().map(|x| (*x).to_owned()));
    Ok(out)
}

/// What keeps this agent apart from a server that others of it share, unless
/// the user wants it shared. What it is told at its start, such as whom to
/// tell when it is done, a server that runs already does not hear.
pub fn alone(home: &Path, a: &AgentSpec) -> Option<&'static str> {
    let shared = settings::load(home).is_ok_and(|s| s.get(a.id).is_some_and(|s| s.shared_server));
    choices(a.id).alone.filter(|_| !shared)
}

/// Whether the program names `flag` in its help: an older one would not
/// start with it. Asked once for each version of it.
pub fn knows(exe: &Path, flag: &'static str) -> bool {
    type Seen = Vec<((PathBuf, Option<SystemTime>, &'static str), bool)>;
    static SEEN: Mutex<Seen> = Mutex::new(Vec::new());
    let when = std::fs::metadata(exe).and_then(|m| m.modified()).ok();
    let key = (exe.to_owned(), when, flag);
    let seen = || SEEN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, yes)) = seen().iter().find(|(k, _)| *k == key) {
        return *yes;
    }
    let yes = help(exe).is_some_and(|t| t.contains(flag));
    seen().push((key, yes));
    yes
}

/// What it prints for `--help`, of which there is no end for some programs
/// that do not know the word.
fn help(exe: &Path) -> Option<String> {
    const MOST: u64 = 256 * 1024;
    let mut cmd = shim::command(exe, &["--help".to_owned()]).into_std();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let out = child.stdout.take()?;
    let (tell, told) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut b = Vec::new();
        let _ = out.take(MOST).read_to_end(&mut b);
        let _ = tell.send(b);
    });
    let b = told.recv_timeout(Duration::from_secs(5)).ok();
    let _ = child.kill();
    let _ = child.wait();
    b.map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// What the agent and the app can be asked for.
#[derive(Debug, Serialize)]
pub struct Offer {
    pub model: bool,
    /// How long it can be told to think.
    pub efforts: &'static [&'static str],
    pub edits: bool,
    pub full: bool,
    /// Whether it can share one background server with others of it.
    pub shared: bool,
    pub accounts: Vec<String>,
    /// What the user chose, for its next start.
    pub now: settings::AgentSettings,
}

pub fn offer(home: &Path, all: &settings::Settings, a: &AgentSpec) -> Offer {
    let can = choices(a.id);
    Offer {
        model: !can.model.is_empty(),
        efforts: can.efforts,
        edits: !can.edits.is_empty(),
        full: !can.full.is_empty(),
        shared: can.alone.is_some(),
        accounts: settings::accounts(home, a.id),
        now: all.get(a.id).cloned().unwrap_or_default(),
    }
}

/// The models the agent says it can use, and the names that always work.
pub async fn models(a: &AgentSpec) -> Vec<String> {
    let can = choices(a.id);
    let mut out: Vec<String> = can.usual.iter().map(|m| (*m).to_owned()).collect();
    let Some(exe) = locate(a).filter(|_| !can.list.is_empty()) else {
        return out;
    };
    let args: Vec<String> = can.list.iter().map(|x| (*x).to_owned()).collect();
    let mut cmd = shim::command(&exe, &args);
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    if let Ok(Ok(o)) = tokio::time::timeout(Duration::from_secs(15), cmd.output()).await
        && o.status.success()
    {
        out.extend(listed(&String::from_utf8_lossy(&o.stdout)));
    }
    out
}

/// Names out of a list such as `gpt-5 - GPT-5 (default)` a line, without
/// its headings.
fn listed(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.trim().trim_start_matches(['*', '•']).trim();
        let (name, rest) = line.split_once(' ').unwrap_or((line, ""));
        let is_name = check_model(name).is_ok()
            && (rest.is_empty() && !name.ends_with(':') || rest.trim_start().starts_with('-'));
        if is_name && !out.iter().any(|m| m == name) && out.len() < 200 {
            out.push(name.to_owned());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::registry::{AGENTS, find};

    fn of(id: &str) -> &'static AgentSpec {
        find(id).expect("an agent")
    }

    #[test]
    fn this_start_goes_before_what_was_saved() {
        let t = tempfile::tempdir().expect("tmp");
        let home = t.path();
        let told = |model, mode| Told {
            model,
            mode,
            ..Told::default()
        };
        let args = |id: &str, model, mode| start(home, of(id), told(model, mode)).map(|s| s.args);
        assert_eq!(args("claude", None, None), Ok(vec![]));
        let mut s = settings::Settings::new();
        s.insert(
            "claude".into(),
            settings::AgentSettings {
                permissions: Some(Mode::Full),
                model: Some("opus".into()),
                effort: Some("high".into()),
                ..Default::default()
            },
        );
        settings::save(home, &s).expect("save");
        let all = start(home, of("claude"), Told::default()).expect("saved");
        assert!(all.full);
        assert_eq!(
            all.args,
            [
                "--model",
                "opus",
                "--effort",
                "high",
                "--dangerously-skip-permissions"
            ]
        );
        let effort = |id: &str, e| {
            let told = Told {
                model: Some(""),
                effort: Some(e),
                mode: Some(Mode::Ask),
            };
            start(home, of(id), told).map(|s| s.args)
        };
        assert_eq!(effort("claude", ""), Ok(vec![]));
        assert_eq!(
            effort("codex", "low").expect("given"),
            ["-c", "model_reasoning_effort=low"]
        );
        assert!(effort("goose", "low").is_err());
        assert!(effort("claude", "high & more").is_err());
        s.get_mut("claude").expect("there").effort = None;
        settings::save(home, &s).expect("save");
        assert_eq!(args("claude", Some(""), Some(Mode::Ask)), Ok(vec![]));
        assert_eq!(
            args("claude", Some("sonnet"), Some(Mode::Edits)).expect("given"),
            ["--model", "sonnet", "--permission-mode", "acceptEdits"]
        );
    }

    #[test]
    fn what_an_agent_cannot_be_told_is_refused_not_dropped() {
        let t = tempfile::tempdir().expect("tmp");
        let home = t.path();
        let model = |m| Told {
            model: Some(m),
            ..Told::default()
        };
        assert!(start(home, of("goose"), model("x")).is_err());
        let edits = Told {
            mode: Some(Mode::Edits),
            ..Told::default()
        };
        assert!(start(home, of("cursor"), edits).is_err());
        for bad in ["-x", "a b", "a&b", "a%b", "a\"b", "a\nb"] {
            assert!(start(home, of("claude"), model(bad)).is_err(), "{bad:?}");
        }
        assert!(check_model("opus[1m]").is_ok());
        assert!(check_model("openai/gpt-5:high").is_ok());
    }

    #[test]
    fn codex_shares_its_server_only_when_the_user_wants_it() {
        let t = tempfile::tempdir().expect("tmp");
        let home = t.path();
        assert_eq!(alone(home, of("codex")), Some("--no-daemon"));
        assert_eq!(alone(home, of("claude")), None);
        let mut s = settings::Settings::new();
        s.entry("codex".into()).or_default().shared_server = true;
        settings::save(home, &s).expect("save");
        assert_eq!(alone(home, of("codex")), None);
        assert!(!knows(&home.join("nothing"), "--no-daemon"));
    }

    #[test]
    fn every_choice_is_of_an_agent_with_an_interface() {
        for a in AGENTS {
            let c = choices(a.id);
            if c != NONE {
                assert!(a.tui.is_some(), "{}", a.id);
                assert!(c.model.contains(&"{model}"), "{}", a.id);
                assert_eq!(c.effort.is_empty(), c.efforts.is_empty(), "{}", a.id);
            }
        }
    }

    #[test]
    fn a_list_of_models_is_read_without_its_headings() {
        let text = "Available models\n\nauto - Auto\n* gpt-5 - GPT-5 (default)\nsonnet-4\nTip: use --model\nDone:\n";
        assert_eq!(listed(text), ["auto", "gpt-5", "sonnet-4"]);
    }
}
