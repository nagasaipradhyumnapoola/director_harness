//! Signed webhooks (parity row O-H02, ADR-052). Another program's call
//! starts an automation only when it is signed with the secret made for
//! exactly that automation. The check is made on the user's computer, also
//! for calls a relay passed on: a relay can lose a call but not make one.
//!
//! What a call says is data. A bot, or a run that only looks, gets it.

use std::collections::BTreeMap;
use std::path::Path;

use chrono::{DateTime, Duration, Utc};
use director_tools::hmac_sha256_hex;
use serde::{Deserialize, Serialize};

/// Largest body taken.
pub const MAX_BODY: usize = 256 * 1024;
/// The headers that matter, in lowercase; no other is kept.
pub const HEADERS: [&str; 8] = [
    "x-hub-signature-256",
    "x-github-event",
    "linear-signature",
    "x-gitlab-token",
    "x-gitlab-event",
    "x-gitlab-event-uuid",
    "x-director-signature",
    "x-director-timestamp",
];
/// How old a call signed Director's own way may be. A relay keeps calls for
/// a computer that is asleep.
const MAX_AGE_HOURS: i64 = 72;
const SEEN: &str = "hooks-seen.json";
/// Signatures remembered, and for how long: longer than a call may be old.
const KEPT: usize = 5_000;
const KEPT_DAYS: i64 = 30;

/// Where an automation can be called.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hook {
    /// Part of its address at a relay, so that it cannot be guessed.
    pub id: String,
    /// The address at the project's relay, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// A call as it came in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Call {
    pub headers: BTreeMap<String, String>,
    pub body: String,
}

/// A call whose signature is right.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signed {
    /// The same for the same call sent again.
    pub key: String,
    /// What happened, as the service calls it.
    pub event: Option<String>,
    /// A service trying out the address; there is nothing to do.
    pub ping: bool,
}

/// The keychain entry of an automation's webhook secret.
pub fn entry(project: &str, automation: &str) -> String {
    format!("hook:{project}:{automation}")
}

/// The environment variable that holds it instead, for a computer without
/// a keychain.
pub fn variable(automation: &str) -> String {
    let name: String = automation
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("DIRECTOR_HOOK_{}", name.to_ascii_uppercase())
}

/// 32 random bytes as text.
pub fn new_secret() -> Result<String, String> {
    random(32)
}

pub fn new_id() -> Result<String, String> {
    random(12)
}

fn random(n: usize) -> Result<String, String> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).map_err(|e| e.to_string())?;
    Ok(b.iter().map(|x| format!("{x:02x}")).collect())
}

/// Compares without telling by its time how much was right.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |n, (x, y)| n | (x ^ y)) == 0
}

/// Checks a call against the secret. GitHub, Linear and GitLab sign as each
/// of them does. Anything else signs `timestamp.body` with HMAC-SHA256 and
/// sends `X-Director-Timestamp` (seconds) and `X-Director-Signature` (hex).
pub fn check(secret: &str, call: &Call, now: DateTime<Utc>) -> Result<Signed, String> {
    let get = |n: &str| call.headers.get(n).map(|v| v.trim());
    let no = || Err("the signature is wrong or missing".to_owned());
    if secret.is_empty() || call.body.len() > MAX_BODY {
        return no();
    }
    let of_body = hmac_sha256_hex(secret.as_bytes(), call.body.as_bytes());
    let event = get("x-github-event")
        .or_else(|| get("x-gitlab-event"))
        .map(|e| e.chars().filter(|c| !c.is_control()).take(60).collect());
    let signed = |key: &str| {
        Ok(Signed {
            key: key.to_ascii_lowercase(),
            ping: event.as_deref() == Some("ping"),
            event: event.clone(),
        })
    };
    if let Some(s) = get("x-hub-signature-256") {
        let s = s
            .strip_prefix("sha256=")
            .unwrap_or_default()
            .to_ascii_lowercase();
        return if same(&s, &of_body) { signed(&s) } else { no() };
    }
    if let Some(s) = get("linear-signature") {
        let s = s.to_ascii_lowercase();
        return if same(&s, &of_body) { signed(&s) } else { no() };
    }
    if let (Some(s), Some(at)) = (get("x-director-signature"), get("x-director-timestamp")) {
        let s = s.to_ascii_lowercase();
        let want = hmac_sha256_hex(secret.as_bytes(), format!("{at}.{}", call.body).as_bytes());
        if !same(&s, &want) {
            return no();
        }
        let old = at
            .parse::<i64>()
            .ok()
            .and_then(|t| DateTime::from_timestamp(t, 0))
            .is_none_or(|t| {
                now - t > Duration::hours(MAX_AGE_HOURS) || t - now > Duration::hours(1)
            });
        return if old {
            Err("the call is too old".into())
        } else {
            signed(&s)
        };
    }
    if let Some(t) = get("x-gitlab-token") {
        // GitLab sends the secret itself and signs nothing: the same body
        // with the same event counts as the same call.
        let key = format!(
            "{of_body}{}",
            get("x-gitlab-event-uuid").unwrap_or_default()
        );
        return if same(t, secret) { signed(&key) } else { no() };
    }
    no()
}

/// Whether this call is new, and remembers it.
pub fn first_time(state: &Path, key: &str, now: DateTime<Utc>) -> Result<bool, String> {
    let file = state.join(SEEN);
    let mut seen: Vec<(DateTime<Utc>, String)> = match std::fs::read(&file) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{SEEN}: {e}"))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(format!("{SEEN}: {e}")),
    };
    if seen.iter().any(|(_, k)| k == key) {
        return Ok(false);
    }
    seen.retain(|(t, _)| now - *t < Duration::days(KEPT_DAYS));
    seen.push((now, key.to_owned()));
    let over = seen.len().saturating_sub(KEPT);
    seen.drain(..over);
    let tmp = file.with_extension("json.new");
    let b = serde_json::to_vec(&seen).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, b)
        .and_then(|()| std::fs::rename(&tmp, &file))
        .map_err(|e| format!("{SEEN}: {e}"))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(headers: &[(&str, &str)], body: &str) -> Call {
        Call {
            headers: headers
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            body: body.into(),
        }
    }

    #[test]
    fn only_a_call_signed_with_the_secret_counts_and_only_once() {
        let now = Utc::now();
        // The example of GitHub's own documentation.
        let hub = "sha256=757107ea0eb2509fc211221cce984b8a37570b6d7586c22c46f4379c8b043e17";
        let secret = "It's a Secret to Everybody";
        let c = call(
            &[("x-hub-signature-256", hub), ("x-github-event", "push")],
            "Hello, World!",
        );
        let s = check(secret, &c, now).expect("signed");
        assert_eq!((s.event.as_deref(), s.ping), (Some("push"), false));
        assert!(check("another", &c, now).is_err());
        assert!(check("", &c, now).is_err());
        let changed = Call {
            body: "Hello, World?".into(),
            ..c.clone()
        };
        assert!(check(secret, &changed, now).is_err());
        assert!(check(secret, &call(&[], "Hello, World!"), now).is_err());
        let bare = call(&[("x-hub-signature-256", &hub[7..])], "Hello, World!");
        assert!(check(secret, &bare, now).is_err());

        let own = |t: DateTime<Utc>| {
            let at = t.timestamp().to_string();
            let s = hmac_sha256_hex(b"k", format!("{at}.{{}}").as_bytes());
            call(
                &[("x-director-signature", &s), ("x-director-timestamp", &at)],
                "{}",
            )
        };
        let first = check("k", &own(now), now).expect("own");
        let second = check("k", &own(now + Duration::seconds(5)), now).expect("own");
        assert_ne!(first.key, second.key, "the same body at another time");
        assert!(check("k", &own(now - Duration::hours(73)), now).is_err());
        assert!(check("k", &own(now + Duration::hours(2)), now).is_err());
        assert!(check("tok", &call(&[("x-gitlab-token", "tok")], "{}"), now).is_ok());
        assert!(check("tok", &call(&[("x-gitlab-token", "to")], "{}"), now).is_err());

        let t = tempfile::tempdir().expect("tmp");
        assert_eq!(first_time(t.path(), &first.key, now), Ok(true));
        assert_eq!(first_time(t.path(), &first.key, now), Ok(false));
        assert_eq!(first_time(t.path(), &second.key, now), Ok(true));
        let later = now + Duration::days(31);
        assert_eq!(first_time(t.path(), &first.key, later), Ok(false));
        assert_eq!(first_time(t.path(), "x", later), Ok(true));
        assert_eq!(
            first_time(t.path(), &first.key, later),
            Ok(true),
            "forgotten"
        );
        assert_eq!(variable("on push-2"), "DIRECTOR_HOOK_ON_PUSH_2");
    }
}
