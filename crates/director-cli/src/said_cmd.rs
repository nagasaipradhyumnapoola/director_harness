//! `director agent-said`: what the hooks of an agent in one of Director's
//! terminals call (ADR-068). It tells the API how the agent does, keeps what
//! the agent says of its account's limits, and prints a status line where
//! that is asked for.
//!
//! It never fails: the exit code of a hook could stop the agent's turn.

use std::io::Read;
use std::path::Path;

use chrono::{SecondsFormat, Utc};
use director_agents::{settings, usage};
use director_core::notes;
use serde_json::{Value, json};

/// Longer input is not read: an answer of the agent's is part of it.
const MOST: u64 = 4 * 1024 * 1024;

/// What the API is to be told about an event; `None` for one that says
/// nothing.
fn news(v: &Value) -> Option<Value> {
    // Codex: `notify` has one kind of event.
    if v["type"] == "agent-turn-complete" {
        return Some(json!({"session": v["thread-id"], "stage": "done"}));
    }
    let session = &v["session_id"];
    let on = v["hook_event_name"].as_str()?;
    Some(match on {
        "SessionStart" => json!({"session": session}),
        // `BeforeAgent` and `AfterAgent` are Gemini CLI's words for it.
        "UserPromptSubmit" | "BeforeAgent" => json!({"session": session, "stage": "working"}),
        "StopFailure" => json!({"session": session, "stage": "done"}),
        "Stop" | "AfterAgent" => {
            let left = v["background_tasks"].as_array();
            // Agents of its own still work, and wake it when they are done.
            let goes_on = left.is_some_and(|all| {
                all.iter().any(|t| {
                    matches!(
                        t["type"].as_str(),
                        Some("subagent" | "workflow" | "teammate")
                    )
                })
            });
            json!({"session": session, "stage": if goes_on { "working" } else { "done" },
                "holds": left.is_some_and(|all| !all.is_empty())})
        }
        "Notification" => match v["notification_type"].as_str()? {
            "permission_prompt"
            | "ToolPermission"
            | "elicitation_dialog"
            | "elicitation_url_dialog"
            | "agent_needs_input" => json!({"session": session, "asks": v["message"]}),
            "idle_prompt" => json!({"session": session, "stage": "done"}),
            _ => return None,
        },
        _ => return None,
    })
}

/// The account an agent runs as, by the folder it was given.
fn account(home: &Path, agent: &str) -> Option<String> {
    let dir = std::env::var_os(settings::account_var(agent)?)?;
    settings::accounts(home, agent)
        .into_iter()
        .find(|a| settings::account_dir(home, agent, a).is_ok_and(|d| d == dir))
}

/// One line for the bottom of Claude Code's screen.
fn line(v: &Value) -> String {
    let mut out: Vec<String> = Vec::new();
    out.extend(v["model"]["display_name"].as_str().map(str::to_owned));
    if let Some(p) = v["context_window"]["used_percentage"].as_f64() {
        out.push(format!("context {p:.0}%"));
    }
    for (k, name) in [("five_hour", "5 hours"), ("seven_day", "7 days")] {
        if let Some(p) = v["rate_limits"][k]["used_percentage"].as_f64() {
            out.push(format!("{name} {p:.0}%"));
        }
    }
    director_core::skill_assist::printable(&out.join(" \u{b7} "), false)
}

pub async fn run(args: Vec<String>) {
    let status = args.first().is_some_and(|a| a == "--line");
    let text = match args.last().filter(|_| !status) {
        // Codex gives it as the last argument.
        Some(a) => a.clone(),
        None => {
            let mut b = Vec::new();
            let _ = std::io::stdin().take(MOST).read_to_end(&mut b);
            String::from_utf8_lossy(&b).into_owned()
        }
    };
    let Ok(v) = serde_json::from_str::<Value>(text.trim_start_matches('\u{feff}')) else {
        return;
    };
    if status {
        println!("{}", line(&v));
        let now = Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true);
        if let Some(l) = usage::claude_limits(&v, &now)
            && let Some(home) = director_core::home::director_home()
        {
            let _ = usage::keep(&home, "claude", account(&home, "claude").as_deref(), &l);
        }
        return;
    }
    if let (Some(n), Ok(id)) = (news(&v), std::env::var(notes::TERMINAL)) {
        let _ = crate::team_cmd::tell(&format!("/terminals/{id}/said"), &n).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_an_agent_says_is_understood() {
        let e = |name: &str, more: Value| {
            let mut v = json!({"session_id": "s1", "hook_event_name": name});
            for (k, x) in more.as_object().expect("fields") {
                v[k] = x.clone();
            }
            news(&v)
        };
        let stage = |v: Option<Value>| v.map(|v| v["stage"].clone());
        assert_eq!(
            stage(e("UserPromptSubmit", json!({}))),
            Some(json!("working"))
        );
        assert_eq!(stage(e("Stop", json!({}))), Some(json!("done")));
        // A server it left running is no work; an agent it waits for is.
        let with = |t: &str| json!({"background_tasks": [{"type": t}]});
        let left = e("Stop", with("shell")).expect("news");
        assert_eq!(
            (&left["stage"], &left["holds"]),
            (&json!("done"), &json!(true))
        );
        assert_eq!(e("Stop", json!({})).expect("news")["holds"], false);
        assert_eq!(stage(e("Stop", with("subagent"))), Some(json!("working")));
        let asks = e(
            "Notification",
            json!({"notification_type": "permission_prompt", "message": "Claude needs your permission"}),
        );
        assert_eq!(
            asks,
            Some(json!({"session": "s1", "asks": "Claude needs your permission"}))
        );
        assert_eq!(
            e("Notification", json!({"notification_type": "auth_success"})),
            None
        );
        assert_eq!(e("PreToolUse", json!({})), None);
        // Gemini CLI has words of its own.
        assert_eq!(stage(e("BeforeAgent", json!({}))), Some(json!("working")));
        assert_eq!(stage(e("AfterAgent", json!({}))), Some(json!("done")));
        let v = json!({"notification_type": "ToolPermission", "message": "Run it?"});
        assert_eq!(e("Notification", v).expect("news")["asks"], "Run it?");
        assert_eq!(
            news(&json!({"type": "agent-turn-complete", "thread-id": "t1"})),
            Some(json!({"session": "t1", "stage": "done"}))
        );
    }

    #[test]
    fn the_status_line_says_what_is_known() {
        let v = json!({"model": {"display_name": "Opus"}, "context_window": {"used_percentage": 8.4},
            "rate_limits": {"five_hour": {"used_percentage": 23.5}}});
        assert_eq!(line(&v), "Opus \u{b7} context 8% \u{b7} 5 hours 24%");
        assert_eq!(line(&json!({})), "");
    }
}
