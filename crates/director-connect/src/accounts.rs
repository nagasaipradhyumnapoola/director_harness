//! The trackers the user connected: where they are in a file in Director's
//! home, their keys in the OS keychain or the environment.

use std::path::{Path, PathBuf};

use director_providers::keys::KeyStore;
use serde::{Deserialize, Serialize};

use crate::trouble::{Kind, Trouble};

const FILE: &str = "connections.json";
pub const LINEAR_API: &str = "https://api.linear.app/graphql";

/// What is kept in the file. No key is ever part of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Saved {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub linear: Option<LinearAt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub jira: Option<JiraAt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub google: Option<GoogleAt>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GoogleAt {
    /// The id of the user's own app at Google.
    pub client: String,
    /// The user allowed drafts too.
    #[serde(default)]
    pub drafts: bool,
    /// Another address than Google's own, such as a proxy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LinearAt {
    /// Another address than Linear's own, such as a proxy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JiraAt {
    /// `https://team.atlassian.net`, or a server's own address.
    pub url: String,
    /// The account's email on Jira Cloud. A Jira Server or Data Center
    /// takes a personal access token alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
}

fn file(home: &Path) -> PathBuf {
    home.join(FILE)
}

pub fn load(home: &Path) -> Result<Saved, String> {
    match std::fs::read(file(home)) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{FILE}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Saved::default()),
        Err(e) => Err(format!("{FILE}: {e}")),
    }
}

pub fn save(home: &Path, s: &Saved) -> Result<(), String> {
    std::fs::create_dir_all(home).map_err(|e| e.to_string())?;
    let tmp = file(home).with_extension("json.new");
    let bytes = serde_json::to_vec_pretty(s).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, bytes)
        .and_then(|()| std::fs::rename(&tmp, file(home)))
        .map_err(|e| format!("{FILE}: {e}"))
}

/// An address a key may be sent to: https, or this computer.
pub fn check_url(raw: &str) -> Result<String, String> {
    let u = url::Url::parse(raw.trim()).map_err(|e| format!("{raw:?}: {e}"))?;
    let local = match u.host() {
        Some(url::Host::Domain(d)) => d == "localhost",
        Some(url::Host::Ipv4(a)) => a.is_loopback(),
        Some(url::Host::Ipv6(a)) => a.is_loopback(),
        None => return Err(format!("{raw:?} names no server")),
    };
    if u.scheme() != "https" && !(u.scheme() == "http" && local) {
        return Err("the address must be https".into());
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err("the address must not hold a login".into());
    }
    Ok(raw.trim().trim_end_matches('/').to_owned())
}

/// The keychain entry of a tracker's key.
pub fn entry(tracker: &str) -> String {
    format!("connect:{tracker}")
}

pub struct Trackers<'a> {
    pub saved: Saved,
    pub keys: &'a dyn KeyStore,
}

pub(crate) struct Linear {
    pub url: String,
    pub key: String,
    pub client: reqwest::Client,
}

pub(crate) struct Jira {
    pub url: String,
    pub email: Option<String>,
    pub key: String,
    pub client: reqwest::Client,
}

pub(crate) fn client(program: &str) -> Result<reqwest::Client, Trouble> {
    reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .connect_timeout(std::time::Duration::from_secs(15))
        // A key is for the server it was given to, not for wherever that
        // server points.
        .redirect(reqwest::redirect::Policy::none())
        .user_agent("director")
        .build()
        .map_err(|e| Trouble::other(program, e.to_string()))
}

impl<'a> Trackers<'a> {
    pub fn load(home: &Path, keys: &'a dyn KeyStore) -> Result<Self, Trouble> {
        Ok(Self {
            saved: load(home).map_err(|e| Trouble::other("director", e))?,
            keys,
        })
    }

    fn key(&self, tracker: &str, var: &str) -> Result<String, Trouble> {
        if let Some(k) = std::env::var(var).ok().filter(|k| !k.trim().is_empty()) {
            return Ok(k.trim().to_owned());
        }
        self.keys
            .get(&entry(tracker))
            .map_err(|e| Trouble::other(tracker, e))?
            .ok_or_else(|| {
                Trouble::new(
                    Kind::NotSignedIn,
                    tracker,
                    format!("There is no key for {tracker}."),
                )
                .fix(format!("Run `director connect {tracker}`, or set {var}."))
            })
    }

    pub(crate) fn linear(&self) -> Result<Linear, Trouble> {
        let url = self
            .saved
            .linear
            .as_ref()
            .and_then(|l| l.url.clone())
            .unwrap_or_else(|| LINEAR_API.to_owned());
        Ok(Linear {
            url: check_url(&url).map_err(|e| Trouble::other("linear", e))?,
            key: self.key("linear", "LINEAR_API_KEY")?,
            client: client("linear")?,
        })
    }

    pub(crate) fn jira(&self) -> Result<Jira, Trouble> {
        let at = self.saved.jira.as_ref().ok_or_else(|| {
            Trouble::new(Kind::NotSignedIn, "jira", "Jira is not connected.")
                .fix("Run `director connect jira --url https://team.atlassian.net`.")
        })?;
        Ok(Jira {
            url: check_url(&at.url).map_err(|e| Trouble::other("jira", e))?,
            email: at.email.clone(),
            key: self.key("jira", "JIRA_API_TOKEN")?,
            client: client("jira")?,
        })
    }
}

/// Reads a tracker's answer, explaining a refusal.
pub(crate) async fn answer(
    program: &str,
    r: Result<reqwest::Response, reqwest::Error>,
) -> Result<serde_json::Value, Trouble> {
    let r = r.map_err(|e| {
        let t = if e.is_timeout() {
            Kind::TimedOut
        } else {
            Kind::Network
        };
        Trouble::new(
            t,
            program,
            format!("The server could not be reached: {}", e.without_url()),
        )
    })?;
    let status = r.status();
    let reset = ["x-ratelimit-requests-reset", "x-ratelimit-reset"]
        .iter()
        .find_map(|h| r.headers().get(*h)?.to_str().ok()?.parse::<i64>().ok())
        .and_then(|t| {
            // Linear writes milliseconds.
            chrono::DateTime::from_timestamp(if t > 100_000_000_000 { t / 1000 } else { t }, 0)
        });
    let retry = r
        .headers()
        .get("retry-after")
        .and_then(|v| v.to_str().ok()?.parse::<i64>().ok())
        .map(|s| chrono::Utc::now() + chrono::Duration::seconds(s.clamp(0, 86_400)));
    let body = r.text().await.unwrap_or_default();
    let v: serde_json::Value = serde_json::from_str(&body).unwrap_or(serde_json::Value::Null);
    if status.is_success() {
        return Ok(v);
    }
    Err(match status.as_u16() {
        401 => Trouble::new(Kind::NotSignedIn, program, "The key was refused.")
            .fix(format!("Run `director connect {program}` with a new one.")),
        403 => Trouble::new(Kind::MissingScope, program, "The key may not do this."),
        404 => Trouble::new(
            Kind::NotFound,
            program,
            "It does not exist, or this key may not see it.",
        ),
        429 => {
            let mut t = Trouble::new(
                Kind::RateLimited,
                program,
                "Too many requests; the server asks for a pause.",
            );
            t.resets_at = retry.or(reset);
            t
        }
        n => {
            let said = v["errorMessages"][0]
                .as_str()
                .or_else(|| v["errors"][0]["message"].as_str())
                // Telegram, and Discord.
                .or_else(|| v["description"].as_str())
                .or_else(|| v["message"].as_str())
                .unwrap_or("no reason given");
            Trouble::other(
                program,
                format!("The server answered {n}: {}", crate::cut(said, 300)),
            )
        }
    })
}
