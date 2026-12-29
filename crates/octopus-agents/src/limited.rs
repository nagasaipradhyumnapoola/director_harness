//! An agent whose account has nothing left of its plan (row O-A05, ADR-094):
//! how that is told from what it says, which accounts it happened to, and
//! which of the user's other accounts can go on.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::settings;
use crate::usage::Account;

/// How long an account is passed over when nobody said when it begins anew.
const UNKNOWN: u64 = 3600;
/// Longer than this is an answer about limits, not the news of one.
const NEWS: usize = 400;

/// A chat that stopped at the limit of its account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Limited {
    /// Tells it from the others of this chat: two can come in one second.
    #[serde(default)]
    pub n: u64,
    /// Seconds since 1970, as `until`.
    pub at: u64,
    /// When the account begins anew, if somebody said so.
    pub until: Option<u64>,
    /// The user wants it to go on by itself then.
    #[serde(default)]
    pub goes_on: bool,
}

/// Whether `text` says that the plan's limit is reached; and when it ends,
/// where that is in it.
#[must_use]
pub fn said(text: &str) -> Option<Option<u64>> {
    let t = text.trim();
    let lines = t.lines().filter(|l| !l.trim().is_empty()).count();
    // More lines than that tell of something, or repeat it.
    if !(1..=2).contains(&lines) || t.chars().count() > NEWS {
        return None;
    }
    let low = t.to_lowercase().replace('\u{2019}', "'");
    let has = |w: &str| low.contains(w);
    let news = has("usage limit reached")
        || has("usage_limit_reached")
        || has("session limit reached")
        || has("weekly limit reached")
        || ((has("you've hit your") || has("you've reached your") || has("you have reached your"))
            && has("limit"));
    news.then(|| {
        // Claude Code ends it with `|` and the time.
        let end = low.rsplit_once('|')?.1.trim();
        let digits: String = end.chars().take_while(char::is_ascii_digit).collect();
        digits.parse().ok().filter(|t| *t > 1_000_000_000)
    })
}

/// A notice as a person reads it, without the time that Claude Code writes
/// after it for programs.
#[must_use]
pub fn plain(text: &str) -> &str {
    match (said(text), text.rsplit_once('|')) {
        (Some(Some(_)), Some((words, _))) => words.trim_end(),
        _ => text,
    }
}

type Hits = BTreeMap<String, u64>;

fn key(agent: &str, account: Option<&str>) -> String {
    // An account's name has no `@`.
    account.map_or_else(|| agent.to_owned(), |a| format!("{agent}@{a}"))
}

fn file(home: &Path) -> std::path::PathBuf {
    home.join("limits").join("reached.json")
}

fn hits(home: &Path) -> Hits {
    let read = std::fs::read(file(home)).ok();
    read.and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Notes that this account has nothing left until `until`.
pub fn note(
    home: &Path,
    agent: &str,
    account: Option<&str>,
    until: Option<u64>,
    now: u64,
) -> std::io::Result<()> {
    let mut all = hits(home);
    all.retain(|_, t| *t > now);
    all.insert(key(agent, account), until.unwrap_or(now + UNKNOWN));
    let f = file(home);
    std::fs::create_dir_all(f.parent().unwrap_or(home))?;
    let tmp = f.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec(&all)?)?;
    std::fs::rename(&tmp, &f)
}

/// When this account begins anew, as its agent told its limits.
#[must_use]
pub fn ends(limits: &[Account], agent: &str, account: Option<&str>, now: u64) -> Option<u64> {
    let its = limits
        .iter()
        .find(|l| l.agent == agent && l.account.as_deref() == account)?;
    let full = its.limits.windows.iter().filter(|w| w.used_percent >= 99.5);
    // All that are full have to begin anew.
    full.filter_map(|w| w.resets_at).filter(|t| *t > now).max()
}

/// Whether nothing speaks against going on as this account.
fn free(home: &Path, limits: &[Account], agent: &str, account: Option<&str>, now: u64) -> bool {
    let noted = hits(home)
        .get(&key(agent, account))
        .is_some_and(|t| *t > now);
    !noted && ends(limits, agent, account, now).is_none()
}

/// The accounts that `agent` could go on as instead of `than`, the next one
/// first; nothing in it is the agent's usual sign-in.
#[must_use]
pub fn others(
    home: &Path,
    limits: &[Account],
    agent: &str,
    than: Option<&str>,
    now: u64,
) -> Vec<Option<String>> {
    if settings::account_var(agent).is_none() {
        return Vec::new();
    }
    let mut all = vec![None];
    all.extend(settings::accounts(home, agent).into_iter().map(Some));
    let at = all.iter().position(|a| a.as_deref() == than).unwrap_or(0);
    all.rotate_left(at);
    all.retain(|a| a.as_deref() != than && free(home, limits, agent, a.as_deref(), now));
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::{Limits, Window};

    #[test]
    fn a_limit_is_told_from_other_words() {
        for (t, end) in [
            (
                "Claude AI usage limit reached|1799000000",
                Some(1_799_000_000),
            ),
            ("You've hit your session limit · resets 3pm", None),
            ("You\u{2019}ve hit your usage limit. Upgrade to Pro", None),
            ("Error: usage_limit_reached", None),
            ("You have reached your weekly limit.", None),
        ] {
            assert_eq!(said(t), Some(end), "{t}");
        }
        for t in [
            "",
            "I added a rate limit to the API",
            "The model is overloaded",
            "You've hit your stride",
        ] {
            assert_eq!(said(t), None, "{t}");
        }
        let long = format!("You've hit your usage limit. {}", "x".repeat(NEWS));
        assert_eq!(said(&long), None, "an answer about limits");
        let told = "It said:\n\nYou've hit your usage limit.\n\nSo I stopped.";
        assert_eq!(said(told), None, "what was said before");
    }

    #[test]
    fn the_next_account_with_something_left_goes_on() {
        let home = tempfile::tempdir().expect("home");
        let h = home.path();
        for a in ["one", "two", "three"] {
            settings::make_account(h, "codex", a).expect("make");
        }
        let names = |than: Option<&str>, limits: &[Account], now: u64| {
            let all = others(h, limits, "codex", than, now);
            all.into_iter()
                .map(|a| a.unwrap_or_else(|| "usual".into()))
                .collect::<Vec<_>>()
        };
        assert_eq!(names(Some("one"), &[], 100), ["three", "two", "usual"]);
        note(h, "codex", Some("three"), Some(200), 100).expect("note");
        note(h, "codex", None, None, 100).expect("note");
        assert_eq!(names(Some("one"), &[], 100), ["two"]);
        assert_eq!(names(Some("one"), &[], 201), ["three", "two"]);
        assert_eq!(
            names(Some("one"), &[], 100 + UNKNOWN),
            ["three", "two", "usual"]
        );

        let full = Account {
            agent: "codex".into(),
            account: Some("two".into()),
            limits: Limits {
                windows: vec![
                    Window {
                        minutes: 300,
                        used_percent: 100.0,
                        resets_at: Some(500),
                    },
                    Window {
                        minutes: 10_080,
                        used_percent: 40.0,
                        resets_at: Some(900),
                    },
                ],
                ..Limits::default()
            },
        };
        assert_eq!(
            ends(std::slice::from_ref(&full), "codex", Some("two"), 100),
            Some(500)
        );
        assert!(names(Some("one"), std::slice::from_ref(&full), 100).is_empty());
        assert_eq!(names(Some("one"), &[full], 501), ["three", "two"]);
        assert!(
            others(h, &[], "aider", None, 1).is_empty(),
            "it has no accounts"
        );
    }
}
