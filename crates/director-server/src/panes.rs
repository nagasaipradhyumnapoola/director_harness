//! Tiles for the teammates an agent starts (row O-A02, ADR-067). Claude
//! Code opens a pane of `tmux` for each. An agent started as the lead of a
//! team finds a `tmux` in front of its PATH that passes each command here,
//! and what would be a pane is a terminal of the grid.
//!
//! It is as much of tmux as that takes: panes are opened, named, typed in,
//! read, listed and ended. How they are laid out is the grid's to say, so
//! those commands succeed and do nothing. An agent reaches the terminals of
//! its own team only.

use std::collections::BTreeMap;

use super::terminal::{Open, plain, with_env};
use super::*;
use director_terminal::{Info, Spec, pane};

/// Teammates one lead has at the same time.
const MOST: usize = 12;
const SESSION: &str = "director";

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/terminals/{id}/tmux", post(tmux))
}

#[derive(Deserialize)]
struct Asked {
    args: Vec<String>,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize)]
struct Said {
    out: String,
    err: String,
    code: u8,
}

fn out(text: impl Into<String>) -> Said {
    Said {
        out: text.into(),
        ..Said::default()
    }
}

fn no(text: impl Into<String>) -> Said {
    Said {
        err: text.into(),
        code: 1,
        ..Said::default()
    }
}

async fn tmux(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Asked>,
) -> ApiResult {
    let me = s.0.terminals.info(&id)?;
    if !me.team && me.lead.is_none() {
        return Err(ApiError::bad("this terminal is not one of a team"));
    }
    Ok(Json(json!(run(&s, &me, &b.args).await?)))
}

/// A command's flags with their values, and the rest of it.
#[derive(Debug, Default, PartialEq, Eq)]
struct Words {
    flags: BTreeMap<char, Vec<String>>,
    rest: Vec<String>,
}

impl Words {
    fn has(&self, f: char) -> bool {
        self.flags.contains_key(&f)
    }
    fn get(&self, f: char) -> Option<&str> {
        self.flags.get(&f)?.last().map(String::as_str)
    }
}

/// `valued` are the flags that take a value.
fn words(args: &[String], valued: &str) -> Words {
    let mut w = Words::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let Some(flags) = a.strip_prefix('-').filter(|f| !f.is_empty()) else {
            w.rest.push(a.clone());
            break;
        };
        if flags == "-" {
            break;
        }
        for (at, f) in flags.char_indices() {
            let v = w.flags.entry(f).or_default();
            if valued.contains(f) {
                let joined = &flags[at + f.len_utf8()..];
                let value = if joined.is_empty() {
                    it.next().cloned().unwrap_or_default()
                } else {
                    joined.to_owned()
                };
                v.push(value);
                break;
            }
        }
    }
    w.rest.extend(it.cloned());
    w
}

/// Everybody in the team of `me`, the lead first.
fn team(s: &AppState, me: &Info) -> Vec<Info> {
    let lead = me.lead.as_ref().unwrap_or(&me.id);
    let mut all: Vec<Info> =
        s.0.terminals
            .list()
            .into_iter()
            .filter(|t| &t.id == lead || t.lead.as_ref() == Some(lead))
            .collect();
    all.sort_by_key(|t| t.lead.is_some());
    all
}

/// `format` with what is known of a pane, and nothing for the rest.
fn fill(format: &str, t: &Info, index: usize) -> String {
    let mut text = String::new();
    let mut rest = format;
    while let Some(at) = rest.find('#') {
        text.push_str(&rest[..at]);
        let from = &rest[at + 1..];
        let (name, after) = match from.strip_prefix('{').and_then(|f| f.split_once('}')) {
            Some(x) => x,
            None => {
                let mut c = from.chars();
                let name = match c.next() {
                    Some('D') => "pane_id",
                    Some('S') => "session_name",
                    Some('P') => "pane_index",
                    Some('T') => "pane_title",
                    Some('I') => "window_index",
                    Some('#') => "#",
                    _ => {
                        text.push('#');
                        rest = from;
                        continue;
                    }
                };
                (name, c.as_str())
            }
        };
        match name {
            "#" => text.push('#'),
            "pane_id" => text.push_str(&pane(&t.id)),
            "pane_index" => text.push_str(&index.to_string()),
            "pane_title" => text.push_str(&t.title),
            "pane_active" => text.push(if index == 0 { '1' } else { '0' }),
            "pane_dead" => text.push(if t.running { '0' } else { '1' }),
            "session_name" | "client_session" => text.push_str(SESSION),
            "session_id" => text.push_str("$0"),
            "window_id" => text.push_str("@0"),
            "window_index" => text.push('0'),
            "window_name" => text.push_str("team"),
            "window_panes" => text.push('1'),
            "pane_width" | "window_width" | "client_width" => text.push_str("200"),
            "pane_height" | "window_height" | "client_height" => text.push_str("50"),
            _ => {}
        }
        rest = after;
    }
    text.push_str(rest);
    text
}

/// What a key of `send-keys` types.
fn key(name: &str) -> Vec<u8> {
    let named: &[u8] = match name {
        "Enter" | "C-m" | "KPEnter" => b"\r",
        "Escape" | "C-[" => b"\x1b",
        "Space" => b" ",
        "Tab" | "C-i" => b"\t",
        "BTab" => b"\x1b[Z",
        "BSpace" => b"\x7f",
        "DC" => b"\x1b[3~",
        "Up" => b"\x1b[A",
        "Down" => b"\x1b[B",
        "Right" => b"\x1b[C",
        "Left" => b"\x1b[D",
        "Home" => b"\x1b[H",
        "End" => b"\x1b[F",
        _ => {
            if let Some(c) = name.strip_prefix("C-").filter(|c| c.len() == 1) {
                return vec![c.as_bytes()[0].to_ascii_uppercase() & 0x1f];
            }
            return name.as_bytes().to_vec();
        }
    };
    named.to_vec()
}

async fn run(s: &AppState, me: &Info, args: &[String]) -> Result<Said, ApiError> {
    // Of tmux itself: which server to talk to. There is one.
    let global = words(args, "LSfcT");
    if global.has('V') {
        return Ok(out("tmux 3.4\n"));
    }
    let Some((command, args)) = global.rest.split_first() else {
        return Ok(no("a command is missing\n"));
    };
    let team = team(s, me);
    // One of the team's by its id; the caller's for any other way to say it.
    let target = |w: &Words| -> Result<(usize, Info), Said> {
        let named = w.get('t').filter(|t| t.starts_with('%'));
        let own = pane(&me.id);
        let id = named.unwrap_or(&own);
        team.iter()
            .cloned()
            .enumerate()
            .find(|(_, t)| pane(&t.id) == id)
            .ok_or_else(|| no(format!("can't find pane: {id}\n")))
    };
    macro_rules! found {
        ($e:expr) => {
            match $e {
                Ok(x) => x,
                Err(said) => return Ok(said),
            }
        };
    }
    let terminals = &s.0.terminals;
    Ok(match command.as_str() {
        "display-message" | "display" => {
            let w = words(args, "tcdF");
            let (i, t) = found!(target(&w));
            if !w.has('p') {
                return Ok(Said::default());
            }
            let format = w.get('F').map(str::to_owned);
            let format = format.unwrap_or_else(|| w.rest.join(" "));
            out(fill(&format, &t, i) + "\n")
        }
        "split-window" | "splitw" | "new-window" | "neww" => {
            let w = words(args, "tlpcFen");
            if team
                .iter()
                .filter(|t| t.lead.is_some() && t.running)
                .count()
                >= MOST
            {
                return Ok(no(format!("no space for a new pane: {MOST} are open\n")));
            }
            let made = found!(
                member(s, me, &team, &w).map_err(|e| no(format!("create pane failed: {}\n", e.1)))
            );
            if w.has('P') {
                out(fill(w.get('F').unwrap_or("#{pane_id}"), &made, team.len()) + "\n")
            } else {
                Said::default()
            }
        }
        "send-keys" | "send" => {
            let w = words(args, "tN");
            let (_, t) = found!(target(&w));
            let bytes: Vec<u8> = if w.has('l') {
                w.rest.join(" ").into_bytes()
            } else {
                w.rest.iter().flat_map(|k| key(k)).collect()
            };
            match terminals.keys(&t.id, bytes).await {
                Ok(()) => Said::default(),
                Err(e) => no(format!("{e}\n")),
            }
        }
        "select-pane" | "selectp" => {
            let w = words(args, "tTP");
            let (_, t) = found!(target(&w));
            // The lead keeps the name the user knows it by.
            if let Some(title) = w.get('T').filter(|_| t.lead.is_some()) {
                terminals.rename(&t.id, title)?;
            }
            Said::default()
        }
        "list-panes" | "lsp" => {
            let w = words(args, "tFf");
            let format = w.get('F').unwrap_or("#{pane_index}: [200x50] #{pane_id}");
            let lines = team.iter().enumerate();
            out(lines
                .map(|(i, t)| fill(format, t, i) + "\n")
                .collect::<String>())
        }
        "list-windows" | "lsw" | "list-sessions" | "ls" => {
            let w = words(args, "tFf");
            let format = w.get('F').unwrap_or("#{session_name}: 1 windows");
            out(fill(format, &team[0], 0) + "\n")
        }
        "capture-pane" | "capturep" => {
            let w = words(args, "tbES");
            let (_, t) = found!(target(&w));
            out(terminals.text(&t.id, 200)?)
        }
        "kill-pane" | "killp" => {
            let w = words(args, "t");
            let (_, t) = found!(target(&w));
            if t.lead.is_none() {
                return Ok(no("the lead of a team is ended by the user\n"));
            }
            let all = terminals.clone();
            tokio::task::spawn_blocking(move || all.close(&t.id))
                .await
                .map_err(ApiError::internal)??;
            Said::default()
        }
        "has-session" | "has" | "resize-pane" | "resizep" | "select-layout" | "selectl"
        | "select-window" | "selectw" | "rename-window" | "renamew" | "set-option" | "set"
        | "set-window-option" | "setw" | "set-environment" | "setenv" | "break-pane" | "breakp"
        | "join-pane" | "joinp" | "move-pane" | "movep" | "swap-pane" | "swapp"
        | "refresh-client" | "refresh" | "set-hook" | "bind-key" | "bind" => Said::default(),
        "show-options" | "show" | "show-window-options" | "showw" => Said::default(),
        other => no(format!("unknown command: {other}\n")),
    })
}

/// Opens a teammate's terminal: in the lead's workspace, with what the lead
/// was given and no more.
fn member(s: &AppState, me: &Info, team: &[Info], w: &Words) -> Result<Info, ApiError> {
    let lead = &team[0];
    let p = project(s, &lead.owner)?;
    let shell = terminal::for_commands()
        .ok_or_else(|| ApiError::bad("there is no shell for its command here"))?;
    let mut spec: Spec = with_env(
        s,
        &p,
        &Open::in_shell(shell),
        // As the agent that starts it, not as the user's own shell.
        director_core::secrets::For::Agent,
    )?;
    if !cfg!(windows) {
        // A login shell may set PATH anew, and what the lead has is right.
        spec.args.clear();
    }
    for e in w.flags.get(&'e').into_iter().flatten() {
        if let Some((k, v)) = e.split_once('=') {
            spec.env.push((k.to_owned(), v.into()));
        }
    }
    if let Some(c) = w.rest.first() {
        // tmux gives one word to a shell, and runs several as they are.
        let line = if w.rest.len() == 1 {
            c.clone()
        } else {
            let quoted = |x: &String| format!("'{}'", x.replace('\'', r"'\''"));
            w.rest.iter().map(quoted).collect::<Vec<_>>().join(" ")
        };
        spec.args.extend(["-c".into(), line.into()]);
    }
    terminal::as_team(s, &mut spec)?;
    spec.kind = "agent".into();
    spec.title = format!("Teammate {}", team.len());
    spec.lead = Some(lead.id.clone());
    spec.place = lead.place.clone();
    spec.memory_limit = lead.memory_limit;
    // Only a folder of the workspace: elsewhere its work would be lost.
    let root = match (&lead.place, w.get('c')) {
        (_, Some(c)) if Path::new(c).is_dir() => PathBuf::from(c),
        _ => s.0.terminals.folder(&me.id)?.unwrap_or(p.repo),
    };
    spec.cwd = Some(plain(&root));
    Ok(s.0.terminals.open(spec)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(line: &str, valued: &str) -> Words {
        words(
            &line.split(' ').map(str::to_owned).collect::<Vec<_>>(),
            valued,
        )
    }

    fn info() -> Info {
        serde_json::from_value(json!({
            "id": "00000000000000ff", "owner": "x", "title": "tester", "kind": "agent",
            "started_at": chrono::Utc::now(), "running": true, "exit_code": null,
            "memory_limit": null, "here": true,
        }))
        .expect("info")
    }

    #[test]
    fn flags_are_read_the_way_tmux_reads_them() {
        let x = w("-t %1 -h -l 70% -P -F #{pane_id}", "tlpcFe");
        assert_eq!(x.get('t'), Some("%1"));
        assert_eq!(x.get('l'), Some("70%"));
        assert_eq!(x.get('F'), Some("#{pane_id}"));
        assert!(x.has('h') && x.has('P') && x.rest.is_empty());
        // Together, with a value joined on, and an end.
        let x = w("-dPl30 -- claude --agent-id a", "tl");
        assert!(x.has('d') && x.has('P'));
        assert_eq!(x.get('l'), Some("30"));
        assert_eq!(x.rest, ["claude", "--agent-id", "a"]);
        // What follows the first word is that command's own.
        let x = w("-L swarm send-keys -t %2 ls Enter", "LS");
        assert_eq!(x.rest, ["send-keys", "-t", "%2", "ls", "Enter"]);
    }

    #[test]
    fn a_format_names_the_pane() {
        let t = info();
        assert_eq!(fill("#{pane_id}", &t, 1), "%255");
        assert_eq!(fill("#D #S:#I.#P", &t, 2), "%255 director:0.2");
        assert_eq!(
            fill("[#{pane_title}] #{nothing} 5# ##", &t, 0),
            "[tester]  5# #"
        );
        assert_eq!(fill("#{cut", &t, 0), "#{cut");
    }

    #[test]
    fn keys_are_keys_and_the_rest_is_text() {
        assert_eq!(key("Enter"), b"\r");
        assert_eq!(key("C-c"), [3]);
        assert_eq!(key("Escape"), [0x1b]);
        assert_eq!(key("cd /x && claude"), b"cd /x && claude");
    }
}
