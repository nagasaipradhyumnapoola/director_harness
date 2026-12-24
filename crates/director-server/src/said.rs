//! Agents that say themselves when they work, are done or need the user
//! (row O-A12, ADR-068), instead of Director guessing it from what they
//! print.
//!
//! Nothing of the user's is changed: each is given something with its start,
//! in a way its vendor documents. Claude Code and Droid get one more settings
//! file, whose hooks are added to the user's own; Gemini CLI and Qwen Code a
//! file of defaults; Copilot CLI a plugin; Pi an extension; Codex a `notify`
//! program, unless the user has one. All run `director agent-said`, which
//! finds this server anew each time, so a restart loses nothing.

use director_agents::{mcp::plain_word, settings};
use director_core::home::Project;
use director_terminal::Told;

use super::terminal::{plain, put};
use super::*;

/// What the hooks call. A name of its own: an older `director` in front on
/// the PATH would not know the command, and its exit code would stop the
/// agent's turn.
pub(super) const NAME: &str = "director-said";

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/terminals/{id}/said", post(said))
}

async fn said(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(mut b): Json<Told>,
) -> ApiResult {
    b.session = b.session.filter(|x| director_agents::sessions::valid_id(x));
    b.asks = b
        .asks
        .map(|t| director_core::prompt::first_line(&t, 200))
        .filter(|t| !t.is_empty());
    s.0.terminals.told(&id, b)?;
    Ok(Json(json!({})))
}

/// Puts the program the hooks call into `dir`.
pub(super) fn put_program(s: &AppState, dir: &Path) -> Result<(), ApiError> {
    let exe = plain(&s.0.exe).display().to_string();
    let quoted = if cfg!(windows) {
        exe.replace('\\', "/")
    } else {
        exe.replace('\'', r"'\''")
    };
    put(
        &dir.join(NAME),
        &format!("#!/bin/sh\nexec '{quoted}' agent-said \"$@\"\n"),
    )?;
    if cfg!(windows) {
        let text = format!("@\"{exe}\" agent-said %*\r\n");
        put(&dir.join(format!("{NAME}.cmd")), &text)?;
    }
    Ok(())
}

/// The folder with that program, for the PATH of an agent.
pub(super) fn folder(s: &AppState) -> PathBuf {
    plain(&s.0.home.join("said-bin"))
}

/// Where an agent keeps its settings, as it will be started.
fn settings_of(s: &AppState, agent: &str, usual: &str) -> Option<PathBuf> {
    settings::own_folder(&s.0.home, agent)
        .or_else(|| settings::user_folder().map(|h| h.join(usual)))
}

/// Whether one of these files sets a status line, or cannot be understood.
fn has_line(files: &[PathBuf]) -> bool {
    files.iter().any(|f| match std::fs::read(f) {
        Ok(b) => serde_json::from_slice::<Value>(&b).map_or(true, |v| !v["statusLine"].is_null()),
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    })
}

/// These events, each with the one program.
fn hooks(on: &[&str], each: &Value) -> Value {
    json!({"hooks": on.iter().map(|e| ((*e).to_owned(), json!([each]))).collect::<serde_json::Map<_, _>>()})
}

const EVENTS: [&str; 4] = ["SessionStart", "UserPromptSubmit", "Stop", "Notification"];

fn claude_settings(line: bool) -> Value {
    let one = json!({"type": "command", "command": NAME, "async": true, "timeout": 15});
    let mut v = hooks(&EVENTS, &json!({"hooks": [one]}));
    if line {
        v["statusLine"] = json!({"type": "command", "command": format!("{NAME} --line")});
    }
    v
}

/// What an agent is started with so that it tells.
#[derive(Debug, Default, PartialEq)]
pub(super) struct Tells {
    pub(super) args: Vec<String>,
    /// Settings for one that reads them from a file of defaults, or null.
    pub(super) settings: Value,
}

/// Nothing when it cannot be done safely: the agent starts all the same.
/// `batch`: `cmd.exe` reads the command line.
pub(super) fn tells(s: &AppState, p: &Project, agent: &str, batch: bool) -> Tells {
    let args = match agent {
        "claude" => claude(s, p, batch),
        "codex" => codex(s, batch),
        "droid" => droid(s, batch),
        "copilot" => copilot(s, batch),
        "pi" => pi(s, batch),
        "gemini" | "qwen" => {
            if put_program(s, &folder(s)).is_err() {
                return Tells::default();
            }
            return Tells {
                args: Vec::new(),
                settings: defaults(agent),
            };
        }
        _ => None,
    };
    Tells {
        args: args.unwrap_or_default(),
        settings: Value::Null,
    }
}

fn defaults(agent: &str) -> Value {
    // Without a time limit: one counts it in seconds, the other did not.
    let one = json!({"hooks": [{"type": "command", "command": NAME}]});
    if agent == "gemini" {
        hooks(
            &["SessionStart", "BeforeAgent", "AfterAgent", "Notification"],
            &one,
        )
    } else {
        let mut on = EVENTS.to_vec();
        on.push("StopFailure");
        hooks(&on, &one)
    }
}

/// What an agent inside WSL is told with. `None` for one that would need to
/// start a program of Windows by its path, or whose own settings decide.
pub(super) fn tells_inside(s: &AppState, p: &Project, agent: &str) -> Tells {
    match agent {
        // Whether the user has a status line there is not known from here.
        "claude" => Tells {
            args: told_by(s, "claude.json", &claude_settings(false).to_string(), false)
                .map(|f| vec!["--settings".into(), f])
                .unwrap_or_default(),
            settings: Value::Null,
        },
        "codex" | "pi" => Tells::default(),
        _ => tells(s, p, agent, false),
    }
}

/// Writes `text` for an agent into the folder, and says where, when that can
/// be said on its command line.
fn told_by(s: &AppState, file: &str, text: &str, batch: bool) -> Option<String> {
    let file = folder(s).join(file);
    let path = file.to_str()?.to_owned();
    if batch && !plain_word(&path) {
        return None;
    }
    put_program(s, &folder(s)).ok()?;
    std::fs::create_dir_all(file.parent()?).ok()?;
    put(&file, text).ok()?;
    Some(path)
}

fn droid(s: &AppState, batch: bool) -> Option<Vec<String>> {
    let one = json!({"hooks": [{"type": "command", "command": NAME, "timeout": 15}]});
    let text = hooks(&EVENTS, &one).to_string();
    let path = told_by(s, "droid.json", &text, batch)?;
    Some(vec!["--settings".into(), path])
}

fn copilot(s: &AppState, batch: bool) -> Option<Vec<String>> {
    let mut v = hooks(
        &EVENTS,
        &json!({"type": "command", "command": NAME, "timeoutSec": 15}),
    );
    v["version"] = json!(1);
    told_by(s, "copilot/hooks.json", &v.to_string(), batch)?;
    let about = json!({"name": "director", "version": "1.0.0", "hooks": "hooks.json",
        "description": "Tells Director when the agent works, is done or asks"});
    let path = told_by(s, "copilot/plugin.json", &about.to_string(), batch)?;
    let dir = Path::new(&path).parent()?.to_str()?;
    Some(vec![format!("--plugin-dir={dir}")])
}

fn pi(s: &AppState, batch: bool) -> Option<Vec<String>> {
    let exe = json!(plain(&s.0.exe).to_str()?);
    let text = include_str!("said_pi.js").replace("\"DIRECTOR\"", &exe.to_string());
    let path = told_by(s, "pi.js", &text, batch)?;
    Some(vec!["--extension".into(), path])
}

fn claude(s: &AppState, p: &Project, batch: bool) -> Option<Vec<String>> {
    let repo = p.repo.join(".claude");
    let mine = settings_of(s, "claude", ".claude")?;
    let line = !has_line(&[
        mine.join("settings.json"),
        repo.join("settings.json"),
        repo.join("settings.local.json"),
    ]);
    let name = if line {
        "claude-line.json"
    } else {
        "claude.json"
    };
    let path = told_by(s, name, &claude_settings(line).to_string(), batch)?;
    Some(vec!["--settings".into(), path])
}

fn codex(s: &AppState, batch: bool) -> Option<Vec<String>> {
    if batch {
        return None;
    }
    let own = settings_of(s, "codex", ".codex")?.join("config.toml");
    let text = std::fs::read_to_string(own).unwrap_or_default();
    let taken = text
        .lines()
        .any(|l| l.trim_start().starts_with("notify") && l.contains('='));
    if taken {
        return None;
    }
    // It starts the program itself, without a shell.
    let exe = json!(plain(&s.0.exe).to_str()?.replace('\\', "/"));
    Some(vec!["-c".into(), format!("notify=[{exe}, \"agent-said\"]")])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_line_of_the_user_s_stays() {
        let t = tempfile::tempdir().expect("tmp");
        let f = t.path().join("settings.json");
        assert!(!has_line(std::slice::from_ref(&f)));
        std::fs::write(&f, r#"{"model":"opus"}"#).expect("write");
        assert!(!has_line(std::slice::from_ref(&f)));
        std::fs::write(&f, r#"{"statusLine":{"type":"command","command":"x"}}"#).expect("write");
        assert!(has_line(std::slice::from_ref(&f)));
        // What cannot be read may hold one.
        std::fs::write(&f, "{ // mine").expect("write");
        assert!(has_line(std::slice::from_ref(&f)));
        assert!(claude_settings(false)["statusLine"].is_null());
        assert_eq!(
            claude_settings(true)["statusLine"]["command"],
            "director-said --line"
        );
    }
}
