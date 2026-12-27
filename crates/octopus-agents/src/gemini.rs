//! Gemini CLI's sessions, as it writes them below `~/.gemini/tmp`: one JSON
//! document (older) or a line for each change (newer), which are played
//! back here the way the CLI does it. Read by [`crate::sessions`].

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::sessions::{
    Harness, MAX_TOOL_TEXT, Role, Session, Summary, Turn, clip, count, note_files, title_from,
    valid_id,
};

/// What is in a session file: what is said about it, and its messages.
#[derive(Default)]
pub(crate) struct Record {
    pub about: serde_json::Map<String, Value>,
    pub messages: Vec<Value>,
}

impl Record {
    fn put(&mut self, m: Value) {
        match self.messages.iter_mut().find(|x| x["id"] == m["id"]) {
            Some(old) => *old = m,
            None => self.messages.push(m),
        }
    }

    fn patch(&mut self, p: &Value) {
        let Some(m) = self.messages.iter_mut().find(|m| m["id"] == p["id"]) else {
            return;
        };
        if !p["content"].is_null() {
            m["content"] = p["content"].clone();
        }
        for call in p["toolCalls"].as_array().into_iter().flatten() {
            let calls = m["toolCalls"].as_array_mut().into_iter().flatten();
            for old in calls.filter(|c| c["id"] == call["id"]) {
                old["result"] = call["result"].clone();
            }
        }
    }

    fn add(&mut self, v: Value) {
        if let Some(to) = v.get("$rewindTo") {
            // To before that message; one that is not there starts anew.
            let at = self.messages.iter().position(|m| &m["id"] == to);
            self.messages.truncate(at.unwrap_or(0));
        } else if let Some(p) = v.get("$patch") {
            if p["id"].is_string() {
                self.patch(p);
            }
            for u in p["updates"].as_array().into_iter().flatten() {
                self.patch(u);
            }
            if let Some(gone) = p["removeIds"].as_array() {
                self.messages.retain(|m| !gone.contains(&m["id"]));
            }
            if let Some(order) = p["orderIds"].as_array() {
                // The named ones go to the end, in that order.
                self.messages.sort_by_key(|m| {
                    order
                        .iter()
                        .position(|o| o == &m["id"])
                        .map_or(0, |i| i + 1)
                });
            }
        } else if v["id"].is_string() && v["type"].is_string() {
            self.put(v);
        } else {
            let set = v.get("$set").is_some();
            let mut v = if set { v["$set"].clone() } else { v };
            let Some(o) = v.as_object_mut() else { return };
            if let Some(Value::Array(all)) = o.remove("messages") {
                if set {
                    self.messages.clear();
                }
                for m in all {
                    self.put(m);
                }
            }
            self.about.append(o);
        }
    }

    pub fn read(text: &str) -> Self {
        let mut r = Self::default();
        match serde_json::from_str::<Value>(text) {
            Ok(v) => r.add(v),
            Err(_) => {
                for v in text.lines().filter_map(|l| serde_json::from_str(l).ok()) {
                    r.add(v);
                }
            }
        }
        r
    }
}

/// The words of a message: text, a part, or a list of either.
fn words(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Array(all) => {
            let all: Vec<String> = all.iter().map(words).filter(|t| !t.is_empty()).collect();
            all.join("\n")
        }
        Value::Object(o) => match (o.get("text"), o.get("functionResponse")) {
            (Some(t), _) => t.as_str().unwrap_or_default().to_owned(),
            (None, Some(r)) => match &r["response"]["output"] {
                Value::String(s) => s.clone(),
                Value::Null => r["response"].to_string(),
                other => other.to_string(),
            },
            _ => String::new(),
        },
        _ => String::new(),
    }
}

/// The folder of the project whose sessions are around `path`.
fn folder(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .skip(1)
        .take(4)
        .find_map(|d| std::fs::read_to_string(d.join(".project_root")).ok())
        .map(|t| PathBuf::from(t.trim()))
        .filter(|p| !p.as_os_str().is_empty())
}

pub(crate) fn parse(path: &Path, text: &str) -> Session {
    let r = Record::read(text);
    let about = |k: &str| r.about.get(k).and_then(Value::as_str).map(str::to_owned);
    let mut s = Summary {
        harness: Some(Harness::Gemini),
        native_id: about("sessionId")
            .filter(|i| valid_id(i))
            .unwrap_or_default(),
        cwd: folder(path).or_else(|| Some(r.about.get("directories")?.get(0)?.as_str()?.into())),
        started_at: about("startTime"),
        updated_at: about("lastUpdated"),
        path: path.to_owned(),
        ..Summary::default()
    };
    let mut turns = Vec::new();
    let mut files = BTreeSet::new();
    for m in &r.messages {
        let at = m["timestamp"].as_str().map(str::to_owned);
        if at > s.updated_at {
            s.updated_at.clone_from(&at);
        }
        let role = match m["type"].as_str() {
            Some("user") => Role::User,
            Some("gemini") => Role::Assistant,
            // What the CLI itself told the user.
            _ => continue,
        };
        let text = words(&m["content"]);
        // The CLI's own words about the folder and the date.
        let own = role == Role::User && text.trim_start().starts_with("<session_context>");
        if !text.trim().is_empty() && !own {
            turns.push(Turn {
                role,
                text,
                tool: None,
                at: at.clone(),
            });
        }
        if let Some(model) = m["model"].as_str() {
            s.model = Some(model.to_owned());
        }
        for c in m["toolCalls"].as_array().into_iter().flatten() {
            note_files(&c["args"], &mut files);
            turns.push(Turn {
                role: Role::Tool,
                text: clip(&c["args"].to_string(), MAX_TOOL_TEXT),
                tool: c["name"].as_str().map(str::to_owned),
                at: at.clone(),
            });
            let result = words(&c["result"]);
            if !result.is_empty() {
                turns.push(Turn {
                    role: Role::ToolResult,
                    text: clip(&result, MAX_TOOL_TEXT),
                    tool: None,
                    at: at.clone(),
                });
            }
        }
    }
    s.messages = count(&turns);
    s.title = about("summary").or_else(|| title_from(&turns));
    Session {
        summary: s,
        turns,
        files: files.into_iter().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINES: &str = r#"{"sessionId":"a1b2","projectHash":"x","startTime":"2026-12-20T10:00:00Z","lastUpdated":"2026-12-20T10:00:00Z","kind":"main"}
{"id":"0","timestamp":"2026-12-20T10:00:01Z","type":"user","content":[{"text":"<session_context>Today is Sunday"}]}
{"id":"1","timestamp":"2026-12-20T10:00:02Z","type":"user","content":[{"text":"Add a cart"}]}
{"id":"2","timestamp":"2026-12-20T10:00:03Z","type":"gemini","content":"On it.","model":"gemini-3-pro","toolCalls":[{"id":"c1","name":"write_file","args":{"file_path":"cart.py"},"status":"success"}]}
{"$patch":{"updates":[{"id":"2","toolCalls":[{"id":"c1","result":[{"functionResponse":{"response":{"output":"written"}}}]}]}]}}
{"id":"3","timestamp":"2026-12-20T10:01:00Z","type":"user","content":"Forget this"}
{"id":"4","timestamp":"2026-12-20T10:01:05Z","type":"gemini","content":"Forgotten"}
{"$rewindTo":"3"}
{"id":"5","timestamp":"2026-12-20T10:02:00Z","type":"info","content":"Update available"}
{"$set":{"lastUpdated":"2026-12-20T10:03:00Z","summary":"A cart for the shop"}}
"#;

    #[test]
    fn a_gemini_session_is_played_back() {
        let t = tempfile::tempdir().expect("tmp");
        let chats = t.path().join("tmp").join("shop").join("chats");
        std::fs::create_dir_all(&chats).expect("dir");
        std::fs::write(chats.with_file_name(".project_root"), "/work/shop\n").expect("root");
        let s = parse(&chats.join("session-2026-12-20T10-00-a1b2.jsonl"), LINES);
        let m = &s.summary;
        assert_eq!(m.reference(), "gemini:a1b2");
        assert_eq!(m.title.as_deref(), Some("A cart for the shop"));
        assert_eq!(m.cwd.as_deref(), Some(Path::new("/work/shop")));
        assert_eq!(m.model.as_deref(), Some("gemini-3-pro"));
        assert_eq!(m.updated_at.as_deref(), Some("2026-12-20T10:03:00Z"));
        let said: Vec<_> = s.turns.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(
            said,
            [
                "Add a cart",
                "On it.",
                r#"{"file_path":"cart.py"}"#,
                "written"
            ]
        );
        assert_eq!(s.files, ["cart.py"]);
        assert_eq!(m.messages, 2);
    }

    #[test]
    fn an_older_file_is_one_document() {
        let doc = r#"{"sessionId":"z9","projectHash":"x","startTime":"2026-01-02T10:00:00Z","lastUpdated":"2026-01-02T10:01:00Z","messages":[
          {"id":"1","timestamp":"2026-01-02T10:00:02Z","type":"user","content":"Hello"},
          {"id":"2","timestamp":"2026-01-02T10:00:03Z","type":"gemini","content":"Hi","model":"gemini-2.5-pro"}]}"#;
        let s = parse(Path::new("session-z9.json"), doc);
        assert_eq!(s.summary.messages, 2);
        assert_eq!(s.summary.title.as_deref(), Some("Hello"));
        assert_eq!(s.summary.cwd, None);
    }
}
