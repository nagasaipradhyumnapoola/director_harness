//! A stand-in for Anthropic's Messages API on this computer, as strict as
//! the documentation says the real one is. It shares no code with the
//! adapter it tests.
//!
//! - It remembers what each thinking block it gave followed, and refuses the
//!   block behind anything else, changed, moved or with one before it gone.
//! - It keeps a cache: written only at a mark, read only from what a call
//!   before wrote, at most 20 blocks back from a mark.
//! - It counts what it is sent, and what that costs at Sonnet 5.6's prices.

use std::{
    collections::{HashMap, HashSet},
    io::{Read as _, Write as _},
    net::{TcpListener, TcpStream},
    sync::{Arc, Mutex},
};

use octopus_providers::{HttpProvider, accounts::Resolved, presets};
use serde_json::{Value, json};

/// A block it gave: itself, what it followed, and the block of thinking
/// before it.
struct Given {
    block: Value,
    prefix: String,
    previous: Option<String>,
}

#[derive(Default)]
pub struct Seen {
    given: HashMap<String, Given>,
    cache: HashSet<String>,
    /// Every request it took, as it came.
    pub requests: Vec<Value>,
    /// Why it refused the others.
    pub refused: Vec<String>,
    /// Blocks of thinking in each request it took.
    pub thinking: Vec<usize>,
    /// Tokens read from and written to the cache and neither, for each.
    pub tokens: Vec<(u64, u64, u64)>,
    /// What all calls cost.
    pub bill: f64,
}

pub struct StrictClaude {
    pub url: String,
    pub seen: Arc<Mutex<Seen>>,
}

/// What it answers to the request of this number, and why it stops. It seals
/// the thinking itself.
type Script = dyn Fn(usize, &Value) -> (Vec<Value>, &'static str) + Send + Sync;

impl StrictClaude {
    pub fn start(
        script: impl Fn(usize, &Value) -> (Vec<Value>, &'static str) + Send + Sync + 'static,
    ) -> Self {
        let l = TcpListener::bind("127.0.0.1:0").expect("a port");
        let url = format!("http://{}", l.local_addr().expect("address"));
        let seen = Arc::new(Mutex::new(Seen::default()));
        let (to, script): (_, Arc<Script>) = (seen.clone(), Arc::new(script));
        std::thread::spawn(move || {
            for c in l.incoming().flatten() {
                let (to, script) = (to.clone(), script.clone());
                std::thread::spawn(move || answer(c, &to, &*script));
            }
        });
        Self { url, seen }
    }

    pub fn provider(&self, model: &str) -> HttpProvider {
        provider("anthropic", model, &self.url)
    }
}

pub fn provider(preset: &str, model: &str, url: &str) -> HttpProvider {
    HttpProvider::from_resolved(Resolved {
        preset: presets::find(preset).expect("a preset"),
        model: model.into(),
        account: None,
        base_url: url.into(),
        key: None,
    })
    .expect("a provider")
}

fn answer(mut c: TcpStream, seen: &Mutex<Seen>, script: &Script) {
    let mut raw = Vec::new();
    let mut part = [0u8; 65_536];
    let body = loop {
        let n = c.read(&mut part).unwrap_or(0);
        raw.extend_from_slice(&part[..n]);
        let head = raw.windows(4).position(|w| w == b"\r\n\r\n");
        if let Some(h) = head {
            let long: usize = String::from_utf8_lossy(&raw[..h])
                .to_lowercase()
                .lines()
                .find_map(|l| l.strip_prefix("content-length:")?.trim().parse().ok())
                .unwrap_or(0);
            if raw.len() >= h + 4 + long {
                break raw[h + 4..h + 4 + long].to_vec();
            }
        }
        if n == 0 {
            return;
        }
    };
    let req: Value = serde_json::from_slice(&body).expect("json");
    let mut s = seen.lock().expect("lock");
    let (status, out) = match s.take(&req) {
        Ok(()) => {
            let n = s.requests.len() - 1;
            let (content, stop) = script(n, &req);
            ("200 OK", s.give(&req, content, stop))
        }
        Err(why) => {
            s.refused.push(why.clone());
            let e = json!({"type": "error", "error": {"type": "invalid_request_error", "message": why}});
            ("400 Bad Request", e)
        }
    };
    drop(s);
    let out = out.to_string();
    let _ = write!(
        c,
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\
         connection: close\r\n\r\n{out}",
        out.len()
    );
}

fn thinks(b: &Value) -> bool {
    matches!(b["type"].as_str(), Some("thinking" | "redacted_thinking"))
}

fn seal(b: &Value) -> String {
    let key = if b["type"] == "thinking" {
        "signature"
    } else {
        "data"
    };
    b[key].as_str().unwrap_or_default().to_owned()
}

/// Without the marks for the cache, which are not content.
fn plain(b: &Value) -> Value {
    let mut b = b.clone();
    if let Some(o) = b.as_object_mut() {
        o.remove("cache_control");
    }
    b
}

/// A text of about 2.5 characters a token.
fn tokens(chars: usize) -> u64 {
    (chars as u64 * 2).div_ceil(5)
}

fn blocks(req: &Value) -> Vec<(String, Value)> {
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let mut all: Vec<(String, Value)> = Vec::new();
    all.extend(list(&req["tools"]).into_iter().map(|b| ("tools".into(), b)));
    all.extend(
        list(&req["system"])
            .into_iter()
            .map(|b| ("system".into(), b)),
    );
    for m in list(&req["messages"]) {
        let role = m["role"].as_str().unwrap_or_default().to_owned();
        all.extend(list(&m["content"]).into_iter().map(|b| (role.clone(), b)));
    }
    all
}

impl Seen {
    /// Nothing it sealed is known to it any more.
    #[allow(dead_code, reason = "not every test that includes this file needs it")]
    pub fn forget(&mut self) {
        self.given.clear();
    }

    fn take(&mut self, req: &Value) -> Result<(), String> {
        let messages = req["messages"].as_array().ok_or("no messages")?;
        if messages.last().is_none_or(|m| m["role"] != "user") {
            return Err("the last message must be the user's".into());
        }
        for (i, m) in messages.iter().enumerate() {
            let content = m["content"].as_array().ok_or("no content")?;
            if content.is_empty() {
                return Err(format!("messages.{i}: content must not be empty"));
            }
            let answers: Vec<&str> = messages
                .get(i + 1)
                .and_then(|n| n["content"].as_array())
                .into_iter()
                .flatten()
                .filter_map(|b| b["tool_use_id"].as_str())
                .collect();
            for b in content {
                if b["type"] == "tool_use" && !answers.contains(&b["id"].as_str().unwrap_or("")) {
                    return Err(format!("messages.{i}: a tool_use without its tool_result"));
                }
            }
        }
        let all = blocks(req);
        let marks: Vec<usize> = (0..all.len())
            .filter(|i| all[*i].1.get("cache_control").is_some())
            .collect();
        if marks.len() > 4 {
            return Err("at most 4 blocks with cache_control".into());
        }
        let (mut prefix, mut previous) = (String::new(), None);
        let mut at = Vec::with_capacity(all.len());
        let mut count = 0;
        for (i, (role, b)) in all.iter().enumerate() {
            let marked = marks.contains(&i);
            if b["type"] == "text" {
                let t = b["text"].as_str().unwrap_or_default();
                if t.is_empty() || (marked && t.trim().is_empty()) {
                    return Err("text content blocks must be non-empty".into());
                }
            }
            if thinks(b) {
                count += 1;
                let id = seal(b);
                let bad = |what: &str| {
                    Err(format!(
                        "block {i}: Invalid `signature` in `thinking` block. {what}"
                    ))
                };
                let Some(g) = self.given.get(&id) else {
                    return bad("Nobody here wrote it.");
                };
                if marked || role != "assistant" || g.block != *b {
                    return bad("It cannot be modified, marked or moved.");
                }
                if g.prefix != prefix || g.previous != previous {
                    return bad("The block is bound to a different conversation.");
                }
                previous = Some(id);
            } else {
                // Thinking is not compared as content; its order is.
                prefix.push_str(&format!("{role} {}\n", plain(b)));
            }
            let whole = format!("{prefix}|{}", previous.as_deref().unwrap_or("-"));
            at.push((whole, plain(b).to_string().len()));
        }
        let hit = marks
            .iter()
            .flat_map(|m| (0..20).filter_map(move |back| m.checked_sub(back)))
            .filter(|i| self.cache.contains(&at[*i].0))
            .max();
        let up_to = |i: usize| tokens(at[..i].iter().map(|a| a.1).sum());
        let sum = |from: usize, to: usize| up_to(to) - up_to(from);
        let read_to = hit.map_or(0, |i| i + 1);
        let marked_to = marks.last().map_or(0, |m| m + 1).max(read_to);
        let (read, written, rest) = (
            sum(0, read_to),
            sum(read_to, marked_to),
            sum(marked_to, at.len()),
        );
        for m in marks {
            self.cache.insert(at[m].0.clone());
        }
        self.tokens.push((read, written, rest));
        self.thinking.push(count);
        self.requests.push(req.clone());
        Ok(())
    }

    fn give(&mut self, req: &Value, mut content: Vec<Value>, stop: &str) -> Value {
        let mut prefix = String::new();
        let mut previous = None;
        for (role, b) in blocks(req) {
            if thinks(&b) {
                previous = Some(seal(&b));
            } else {
                prefix.push_str(&format!("{role} {}\n", plain(&b)));
            }
        }
        for b in &mut content {
            if thinks(b) {
                let id = format!("sealed-{}-{}", self.given.len(), "s".repeat(200));
                let key = if b["type"] == "thinking" {
                    "signature"
                } else {
                    "data"
                };
                b[key] = json!(id);
                let g = Given {
                    block: b.clone(),
                    prefix: prefix.clone(),
                    previous: previous.replace(id.clone()),
                };
                self.given.insert(id, g);
            } else {
                prefix.push_str(&format!("assistant {b}\n"));
            }
        }
        let (read, written, rest) = self.tokens[self.tokens.len() - 1];
        let out = tokens(content.iter().map(|b| b.to_string().len()).sum());
        self.bill += (rest as f64).mul_add(
            2.0,
            (written as f64).mul_add(2.5, (read as f64).mul_add(0.1, out as f64 * 10.0)),
        ) / 1_000_000.0;
        json!({
            "id": "msg", "type": "message", "role": "assistant", "content": content,
            "stop_reason": stop,
            "usage": {"input_tokens": rest, "cache_creation_input_tokens": written,
                      "cache_read_input_tokens": read, "output_tokens": out}
        })
    }
}

/// A thought without words, as Claude sends it when nobody asked to see it.
pub fn thought() -> Value {
    json!({"type": "thinking", "thinking": ""})
}

pub fn uses(id: impl Into<String>, name: &str, input: Value) -> Value {
    json!({"type": "tool_use", "id": id.into(), "name": name, "input": input})
}
