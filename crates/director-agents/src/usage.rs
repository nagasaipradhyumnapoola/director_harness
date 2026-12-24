//! What the agent CLIs used (rows O-A04 and O-A16): the tokens they noted in
//! their own session files, and how much of the account's limits is gone,
//! where the CLI says so itself. Nobody's server is asked and no login is
//! read.

use std::collections::BTreeMap;
use std::io::BufRead;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::gemini::Record;
use crate::sessions::{Harness, session_files, subagent_files};
use crate::settings;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tokens {
    /// Read anew, without what came from the cache.
    pub input: u64,
    pub output: u64,
    /// Read from the cache.
    pub cached: u64,
    /// Written to the cache.
    pub kept: u64,
}

impl Tokens {
    pub fn add(&mut self, o: Self) {
        self.input += o.input;
        self.output += o.output;
        self.cached += o.cached;
        self.kept += o.kept;
    }

    const fn is_empty(self) -> bool {
        self.input + self.output + self.cached + self.kept == 0
    }
}

/// The tokens of one day (UTC) and model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Used {
    pub agent: String,
    /// The account's name; the CLI's usual one without.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    pub day: String,
    pub model: String,
    pub tokens: Tokens,
}

/// One limit of an account and how much of it is gone.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Window {
    /// How long it is, in minutes: 300 for five hours.
    pub minutes: u64,
    pub used_percent: f64,
    /// Seconds since 1970.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Limits {
    pub windows: Vec<Window>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// What is left of what was bought beside the plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credits: Option<String>,
    /// When the CLI said so, as it wrote it.
    pub at: String,
}

type Days = BTreeMap<(String, String), Tokens>;

fn n(v: &Value, k: &str) -> u64 {
    v[k].as_u64().unwrap_or(0)
}

fn note(days: &mut Days, at: &str, model: &str, t: Tokens) {
    if let Some(day) = at.get(..10).filter(|_| !t.is_empty()) {
        days.entry((day.to_owned(), model.to_owned()))
            .or_default()
            .add(t);
    }
}

fn claude(lines: impl Iterator<Item = Value>, days: &mut Days) {
    // An answer is written in several lines, each with the count so far.
    let mut answers: BTreeMap<String, (String, String, Tokens)> = BTreeMap::new();
    for (i, v) in lines.enumerate() {
        let (m, at) = (&v["message"], v["timestamp"].as_str());
        let (Some(model), Some(at)) = (m["model"].as_str(), at) else {
            continue;
        };
        if v["type"] != "assistant" || model.starts_with('<') {
            continue;
        }
        let u = &m["usage"];
        let t = Tokens {
            input: n(u, "input_tokens"),
            output: n(u, "output_tokens"),
            cached: n(u, "cache_read_input_tokens"),
            kept: n(u, "cache_creation_input_tokens"),
        };
        let id = m["id"]
            .as_str()
            .map_or_else(|| i.to_string(), str::to_owned);
        answers.insert(id, (at.to_owned(), model.to_owned(), t));
    }
    for (at, model, t) in answers.into_values() {
        note(days, &at, &model, t);
    }
}

fn codex(lines: impl Iterator<Item = Value>, days: &mut Days) -> Option<Limits> {
    let mut model = "unknown".to_owned();
    let mut before = Tokens::default();
    let mut limits = None;
    for v in lines {
        let p = &v["payload"];
        if v["type"] == "turn_context" {
            if let Some(m) = p["model"].as_str() {
                model = m.to_owned();
            }
            continue;
        }
        if p["type"] != "token_count" {
            continue;
        }
        let at = v["timestamp"].as_str().unwrap_or_default();
        let all = &p["info"]["total_token_usage"];
        if all.is_object() {
            let cached = n(all, "cached_input_tokens");
            let now = Tokens {
                input: n(all, "input_tokens").saturating_sub(cached),
                output: n(all, "output_tokens"),
                cached,
                kept: 0,
            };
            // The same count can come twice, and starts anew after a fork.
            let less = |a: u64, b: u64| a.checked_sub(b).unwrap_or(a);
            let new = Tokens {
                input: less(now.input, before.input),
                output: less(now.output, before.output),
                cached: less(now.cached, before.cached),
                kept: 0,
            };
            before = now;
            note(days, at, &model, new);
        }
        limits = codex_limits(&p["rate_limits"], at).or(limits);
    }
    limits
}

fn codex_limits(r: &Value, at: &str) -> Option<Limits> {
    let windows: Vec<Window> = ["primary", "secondary"]
        .iter()
        .filter_map(|k| {
            let w = &r[*k];
            Some(Window {
                used_percent: w["used_percent"].as_f64()?,
                minutes: w["window_minutes"].as_u64()?,
                resets_at: w["resets_at"].as_u64(),
            })
        })
        .collect();
    let c = &r["credits"];
    let credits = if c["unlimited"] == true {
        Some("unlimited".to_owned())
    } else {
        c["balance"]
            .as_str()
            .filter(|_| c["has_credits"] == true)
            .map(str::to_owned)
    };
    (!windows.is_empty() || credits.is_some()).then(|| Limits {
        windows,
        plan: r["plan_type"].as_str().map(str::to_owned),
        credits,
        at: at.to_owned(),
    })
}

fn gemini(text: &str, days: &mut Days) {
    for m in Record::read(text).messages {
        let t = &m["tokens"];
        let cached = n(t, "cached");
        let tokens = Tokens {
            input: (n(t, "input") + n(t, "tool")).saturating_sub(cached),
            output: n(t, "output") + n(t, "thoughts"),
            cached,
            kept: 0,
        };
        let at = m["timestamp"].as_str().unwrap_or_default();
        note(days, at, m["model"].as_str().unwrap_or("unknown"), tokens);
    }
}

fn file(h: Harness, path: &Path, days: &mut Days) -> Option<Limits> {
    if h == Harness::Gemini {
        gemini(&std::fs::read_to_string(path).ok()?, days);
        return None;
    }
    // Only lines that can hold a count are taken apart: the files are long.
    let hold: &[&str] = match h {
        Harness::ClaudeCode => &["\"usage\""],
        _ => &["token_count", "turn_context"],
    };
    let f = std::fs::File::open(path).ok()?;
    let lines = std::io::BufReader::new(f)
        .lines()
        .map_while(Result::ok)
        .filter(|l| hold.iter().any(|w| l.contains(w)))
        .filter_map(|l| serde_json::from_str(&l).ok());
    if h == Harness::ClaudeCode {
        claude(lines, days);
        None
    } else {
        codex(lines, days)
    }
}

/// The folders of `h`: the usual one, and those of the accounts made here.
fn roots(home: &Path, h: Harness) -> Vec<(Option<String>, PathBuf)> {
    let own = settings::accounts(home, h.agent_id())
        .into_iter()
        .filter_map(|a| {
            let d = settings::account_dir(home, h.agent_id(), &a).ok()?;
            Some((Some(a), h.root_in(&d)))
        });
    h.root().map(|r| (None, r)).into_iter().chain(own).collect()
}

/// One account and what is known of its limits.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Account {
    pub agent: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub account: Option<String>,
    #[serde(flatten)]
    pub limits: Limits,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Report {
    pub used: Vec<Used>,
    pub limits: Vec<Account>,
}

/// What was used since `since`, a day as in `2026-12-24`.
pub fn report(home: &Path, since: &str, from: SystemTime) -> Report {
    let mut out = Report::default();
    for h in Harness::ALL {
        for (account, root) in roots(home, h) {
            let mut days = Days::new();
            let mut limits: Option<Limits> = None;
            let files = session_files(h, &root);
            let below = files.iter().flat_map(|f| subagent_files(h, f));
            for f in files.iter().cloned().chain(below) {
                let at = f.metadata().and_then(|m| m.modified());
                if !at.is_ok_and(|t| t >= from) {
                    continue;
                }
                if let Some(l) = file(h, &f, &mut days)
                    && limits.as_ref().is_none_or(|o| o.at < l.at)
                {
                    limits = Some(l);
                }
            }
            if h == Harness::ClaudeCode {
                limits = said(home, h.agent_id(), account.as_deref());
            }
            let agent = h.agent_id().to_owned();
            out.used.extend(
                days.into_iter()
                    .filter(|((day, _), _)| day.as_str() >= since)
                    .map(|((day, model), tokens)| Used {
                        agent: agent.clone(),
                        account: account.clone(),
                        day,
                        model,
                        tokens,
                    }),
            );
            out.limits.extend(limits.map(|limits| Account {
                agent,
                account,
                limits,
            }));
        }
    }
    out
}

fn said_file(home: &Path, agent: &str, account: Option<&str>) -> PathBuf {
    // An account's name has no `@`.
    let name = account.map_or_else(|| agent.to_owned(), |a| format!("{agent}@{a}"));
    home.join("limits").join(format!("{name}.json"))
}

fn said(home: &Path, agent: &str, account: Option<&str>) -> Option<Limits> {
    serde_json::from_slice(&std::fs::read(said_file(home, agent, account)).ok()?).ok()
}

/// What Claude Code tells its status line about limits, read from `v`.
/// `at` is the time now.
pub fn claude_limits(v: &Value, at: &str) -> Option<Limits> {
    let windows: Vec<Window> = [("five_hour", 300), ("seven_day", 10_080)]
        .iter()
        .filter_map(|(k, minutes)| {
            let w = &v["rate_limits"][*k];
            Some(Window {
                minutes: *minutes,
                used_percent: w["used_percentage"].as_f64()?,
                resets_at: w["resets_at"].as_u64(),
            })
        })
        .collect();
    (!windows.is_empty()).then(|| Limits {
        windows,
        at: at.to_owned(),
        ..Limits::default()
    })
}

/// Keeps what an agent said of its limits.
pub fn keep(home: &Path, agent: &str, account: Option<&str>, l: &Limits) -> std::io::Result<()> {
    if let Some(a) = account {
        settings::check_account(a).map_err(std::io::Error::other)?;
    }
    let f = said_file(home, agent, account);
    std::fs::create_dir_all(f.parent().unwrap_or(home))?;
    // Several terminals of one account say it at the same time.
    let tmp = f.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_vec(l)?)?;
    std::fs::rename(&tmp, &f)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn values(text: &str) -> impl Iterator<Item = Value> {
        text.lines().filter_map(|l| serde_json::from_str(l).ok())
    }

    #[test]
    fn an_answer_in_several_lines_counts_once() {
        let mut d = Days::new();
        let line = |id: &str, out: u64, day: &str| {
            json!({"type":"assistant","timestamp":format!("{day}T10:00:00Z"),"message":{"id":id,"model":"claude-opus-5-6",
                "usage":{"input_tokens":3,"output_tokens":out,"cache_read_input_tokens":100,"cache_creation_input_tokens":7}}})
            .to_string()
        };
        let text = [
            line("a", 1, "2026-12-23"),
            line("a", 9, "2026-12-23"),
            line("b", 5, "2026-12-24"),
        ];
        claude(values(&text.join("\n")), &mut d);
        let first = d[&("2026-12-23".to_owned(), "claude-opus-5-6".to_owned())];
        assert_eq!(
            first,
            Tokens {
                input: 3,
                output: 9,
                cached: 100,
                kept: 7
            }
        );
        assert_eq!(d.len(), 2);
    }

    #[test]
    fn codex_says_how_much_of_its_limits_is_gone() {
        let count = |i: u64, c: u64, o: u64| {
            json!({"timestamp":"2026-12-24T10:00:00Z","type":"event_msg","payload":{"type":"token_count",
                "info":{"total_token_usage":{"input_tokens":i,"cached_input_tokens":c,"output_tokens":o}},
                "rate_limits":{"primary":{"used_percent":i as f64 / 10.0,"window_minutes":300,"resets_at":1_798_000_000_u64},
                    "secondary":{"used_percent":4.0,"window_minutes":10080},"plan_type":"plus",
                    "credits":{"has_credits":true,"unlimited":false,"balance":"12.50"}}}})
            .to_string()
        };
        let turn = json!({"type":"turn_context","payload":{"model":"gpt-5.5-codex"}}).to_string();
        let text = [
            turn,
            count(100, 40, 10),
            count(100, 40, 10),
            count(300, 140, 30),
        ];
        let mut d = Days::new();
        let l = codex(values(&text.join("\n")), &mut d).expect("limits");
        assert_eq!(
            d[&("2026-12-24".to_owned(), "gpt-5.5-codex".to_owned())],
            Tokens {
                input: 160,
                output: 30,
                cached: 140,
                kept: 0
            }
        );
        assert_eq!(l.windows[0].used_percent, 30.0);
        assert_eq!(l.windows[0].resets_at, Some(1_798_000_000));
        assert_eq!(
            (l.plan.as_deref(), l.credits.as_deref()),
            (Some("plus"), Some("12.50"))
        );
    }

    #[test]
    fn what_claude_code_says_is_kept_by_account() {
        let t = tempfile::tempdir().expect("tmp");
        let v = json!({"rate_limits":{"five_hour":{"used_percentage":23.5,"resets_at":1_738_425_600_u64}}});
        let l = claude_limits(&v, "2026-12-24T10:00:00Z").expect("limits");
        assert_eq!(l.windows.len(), 1);
        keep(t.path(), "claude", Some("work"), &l).expect("keep");
        assert_eq!(said(t.path(), "claude", Some("work")), Some(l.clone()));
        assert_eq!(said(t.path(), "claude", None), None);
        assert!(keep(t.path(), "claude", Some("../x"), &l).is_err());
        assert_eq!(claude_limits(&json!({}), ""), None);
    }
}
