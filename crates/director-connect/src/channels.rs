//! Where bots listen and answer (parity row O-H02, ADR-052): Telegram,
//! Slack, Discord, comments on GitHub, and comments in Linear.
//!
//! Everything is asked for from here: no address of the user's computer is
//! open to a service. A bot has its own key for each chat service. On
//! GitHub and Linear it uses the user's login, so it is called with a line
//! that starts with `/its-name`, and never answers with such a line; it
//! cannot hear itself.
//!
//! What comes in is text by other people. Whether they may ask is not
//! decided here but by `director_core::bots::ask`.

use director_contracts::managed::{self, Ability};
use std::collections::BTreeMap;
use std::path::Path;

use chrono::{DateTime, SecondsFormat, Utc};
use director_core::bots::{Channel, ReplyTo, Service};
use director_providers::keys::KeyStore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::accounts::{Linear, Trackers, answer, check_url, client};
use crate::forge::{Forge, Host};
use crate::trouble::{Kind, Trouble};
use crate::{Programs, cut, linear};

/// Longest answer sent. Discord takes the least, 2000.
const MAX_ANSWER: usize = 1_800;
/// Longest where whole documents are normal.
const MAX_COMMENT: usize = 20_000;
/// Pages of messages read in one go; the rest is read the next time.
const PAGES: usize = 5;

/// How far a bot has read on one service.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    /// The bot's own id there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub me: Option<String>,
    /// The last message read, by chat.
    #[serde(default)]
    pub read: BTreeMap<String, String>,
}

/// Something said to the bot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// `service:id`, as [`director_core::bots::check_person`] takes it.
    pub who: String,
    /// What people call them, which they choose themselves.
    pub name: String,
    pub text: String,
    pub reply_to: ReplyTo,
}

/// The keychain entry of a bot's key for a service.
pub fn entry(project: &str, bot: &str, service: Service) -> String {
    format!("bot:{project}:{bot}:{}", service.as_str())
}

/// Where the next page of one of Slack's lists begins; empty after the last.
fn more(v: &Value) -> String {
    let next = &v["response_metadata"]["next_cursor"];
    next.as_str().unwrap_or_default().to_owned()
}

/// The environment variable that holds it instead, for a computer without
/// a keychain.
pub fn variable(bot: &str, service: Service) -> String {
    format!("DIRECTOR_BOT_{bot}_{}", service.as_str())
        .to_ascii_uppercase()
        .replace('-', "_")
}

fn key(keys: &dyn KeyStore, project: &str, bot: &str, service: Service) -> Result<String, Trouble> {
    let var = variable(bot, service);
    if let Some(k) = std::env::var(&var).ok().filter(|k| !k.trim().is_empty()) {
        return Ok(k.trim().to_owned());
    }
    keys.get(&entry(project, bot, service))
        .map_err(|e| Trouble::other(service.as_str(), e))?
        .ok_or_else(|| {
            Trouble::new(
                Kind::NotSignedIn,
                service.as_str(),
                format!("@{bot} has no key for {}.", service.as_str()),
            )
            .fix(format!(
                "Run `director bots connect {bot} {}`, or set {var}.",
                service.as_str()
            ))
        })
}

/// A key is one line without spaces; anything else is a mistake, and would
/// not be a valid address or header.
fn check_key(service: Service, key: &str) -> Result<(), Trouble> {
    let ok = match service {
        Service::Telegram => key.split_once(':').is_some_and(|(id, rest)| {
            !id.is_empty()
                && id.bytes().all(|b| b.is_ascii_digit())
                && !rest.is_empty()
                && rest
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        }),
        _ => !key.is_empty() && key.bytes().all(|b| b.is_ascii_graphic()),
    };
    if ok {
        Ok(())
    } else {
        Err(Trouble::new(
            Kind::NotSignedIn,
            service.as_str(),
            format!("That is not a {} bot token.", service.as_str()),
        ))
    }
}

/// One bot on one service.
pub struct Line<'a> {
    pub bot: &'a str,
    pub channel: &'a Channel,
    pub programs: &'a Programs,
    pub repo: &'a Path,
    at: At,
}

enum At {
    Chat {
        url: String,
        key: String,
        client: reqwest::Client,
    },
    Linear(Linear),
    Github,
}

impl<'a> Line<'a> {
    /// `key` is one not saved yet, to try it.
    #[allow(clippy::too_many_arguments)]
    pub fn open(
        home: &Path,
        keys: &dyn KeyStore,
        programs: &'a Programs,
        project: &str,
        repo: &'a Path,
        bot: &'a str,
        channel: &'a Channel,
        new_key: Option<&str>,
    ) -> Result<Self, Trouble> {
        let service = channel.service;
        let own = |default: &str| -> Result<At, Trouble> {
            managed::check(Ability::ChatServices)
                .map_err(|e| Trouble::other(service.as_str(), e))?;
            let url = channel.url.as_deref().unwrap_or(default);
            let key = match new_key {
                Some(k) => k.trim().to_owned(),
                None => key(keys, project, bot, service)?,
            };
            check_key(service, &key)?;
            Ok(At::Chat {
                url: check_url(url).map_err(|e| Trouble::other(service.as_str(), e))?,
                key,
                client: client(service.as_str())?,
            })
        };
        let at = match service {
            Service::Telegram => own("https://api.telegram.org")?,
            Service::Slack => own("https://slack.com/api")?,
            Service::Discord => own("https://discord.com/api/v10")?,
            Service::Github => At::Github,
            Service::Linear => At::Linear(Trackers::load(home, keys)?.linear()?),
        };
        Ok(Self {
            bot,
            channel,
            programs,
            repo,
            at,
        })
    }

    fn service(&self) -> Service {
        self.channel.service
    }

    fn odd(&self) -> Trouble {
        Trouble::other(
            self.service().as_str(),
            "It answered something Director does not understand.",
        )
    }

    async fn telegram(&self, method: &str, body: &Value) -> Result<Value, Trouble> {
        let At::Chat { url, key, client } = &self.at else {
            return Err(self.odd());
        };
        // The key is part of the address here; `answer` leaves the address
        // out of what it says.
        let r = client
            .post(format!("{url}/bot{key}/{method}"))
            .json(body)
            .send()
            .await;
        let v = answer("telegram", r).await.map_err(|t| self.key_help(t))?;
        Ok(v["result"].clone())
    }

    async fn slack(&self, method: &str, body: &[(&str, &str)]) -> Result<Value, Trouble> {
        let At::Chat { url, key, client } = &self.at else {
            return Err(self.odd());
        };
        let r = client
            .post(format!("{url}/{method}"))
            .bearer_auth(key)
            .form(body)
            .send()
            .await;
        let v = answer("slack", r).await.map_err(|t| self.key_help(t))?;
        if v["ok"] == true {
            return Ok(v);
        }
        let said = cut(v["error"].as_str().unwrap_or("no reason given"), 100);
        let (kind, fix) = match said.as_str() {
            "invalid_auth" | "not_authed" | "token_revoked" | "account_inactive" => {
                return Err(self.key_help(Trouble::new(
                    Kind::NotSignedIn,
                    "slack",
                    "Slack refused the token.",
                )));
            }
            "missing_scope" => (
                Kind::MissingScope,
                "Give the Slack app the scopes channels:history, groups:history, im:history and \
                 chat:write, and install it again.",
            ),
            "not_in_channel" | "channel_not_found" => (
                Kind::NotFound,
                "Invite the app to the channel, and use the channel's id (C…), not its name.",
            ),
            "ratelimited" => (Kind::RateLimited, "Director waits and tries again."),
            _ => (Kind::Other, "See the Slack app's settings."),
        };
        Err(Trouble::new(kind, "slack", format!("Slack answered: {said}.")).fix(fix))
    }

    async fn discord(&self, path: &str, body: Option<&Value>) -> Result<Value, Trouble> {
        let At::Chat { url, key, client } = &self.at else {
            return Err(self.odd());
        };
        let r = match body {
            Some(b) => client.post(format!("{url}{path}")).json(b),
            None => client.get(format!("{url}{path}")),
        };
        let r = r
            .header("Authorization", format!("Bot {key}"))
            // Discord blocks programs that do not name themselves like this.
            .header(
                "User-Agent",
                concat!(
                    "DiscordBot (https://localhost, ",
                    env!("CARGO_PKG_VERSION"),
                    ")"
                ),
            )
            .send()
            .await;
        answer("discord", r).await.map_err(|t| self.key_help(t))
    }

    fn key_help(&self, t: Trouble) -> Trouble {
        let s = self.service().as_str();
        match t.kind {
            Kind::NotSignedIn => t.fix(format!(
                "Run `director bots connect {} {s}` with a new token.",
                self.bot
            )),
            // Telegram answers a wrong token as an unknown address.
            Kind::NotFound if self.service() == Service::Telegram => {
                Trouble::new(Kind::NotSignedIn, s, "Telegram refused the token.").fix(format!(
                    "Run `director bots connect {} {s}` with a new token.",
                    self.bot
                ))
            }
            _ => t,
        }
    }

    /// The bot's id and name on the service. Tries the key.
    pub async fn hello(&self) -> Result<(String, String), Trouble> {
        let text = |v: &Value| {
            v.as_str()
                .map(str::to_owned)
                .or_else(|| v.as_i64().map(|n| n.to_string()))
                .ok_or_else(|| self.odd())
        };
        match self.service() {
            Service::Telegram => {
                let v = self.telegram("getMe", &json!({})).await?;
                Ok((text(&v["id"])?, text(&v["username"])?))
            }
            Service::Slack => {
                let v = self.slack("auth.test", &[]).await?;
                Ok((text(&v["user_id"])?, text(&v["user"])?))
            }
            Service::Discord => {
                let v = self.discord("/users/@me", None).await?;
                Ok((text(&v["id"])?, text(&v["username"])?))
            }
            Service::Github => {
                let host = Host::of_repo(&crate::git::Git {
                    programs: self.programs,
                    repo: self.repo,
                })
                .await?;
                if host != Host::GitHub {
                    return Err(Trouble::other("gh", "This project is not on GitHub."));
                }
                Ok((String::new(), format!("/{}", self.bot)))
            }
            Service::Linear => Ok((String::new(), format!("/{}", self.bot))),
        }
    }

    /// What was said to the bot since `at`, oldest first. The first time it
    /// only takes note of where the chats are: what was said before the bot
    /// came is not for it.
    pub async fn read(&self, at: &mut Cursor) -> Result<Vec<Message>, Trouble> {
        match self.service() {
            Service::Telegram => self.read_telegram(at).await,
            Service::Slack => self.read_slack(at).await,
            Service::Discord => self.read_discord(at).await,
            Service::Github => self.read_github(at).await,
            Service::Linear => self.read_linear(at).await,
        }
    }

    async fn me(&self, at: &mut Cursor) -> Result<String, Trouble> {
        if let Some(m) = &at.me {
            return Ok(m.clone());
        }
        let (id, _) = self.hello().await?;
        at.me = Some(id.clone());
        Ok(id)
    }

    fn message(&self, who: &str, name: &str, text: String, chat: &str, thread: &str) -> Message {
        Message {
            who: format!("{}:{who}", self.service().as_str()),
            name: cut(name, 80),
            text,
            reply_to: ReplyTo {
                service: self.service(),
                chat: chat.to_owned(),
                thread: Some(thread.to_owned()).filter(|t| !t.is_empty()),
            },
        }
    }

    async fn read_telegram(&self, at: &mut Cursor) -> Result<Vec<Message>, Trouble> {
        let from: i64 = at.read.get("").and_then(|n| n.parse().ok()).unwrap_or(-1);
        let first = !at.read.contains_key("");
        let v = self
            .telegram(
                "getUpdates",
                &json!({ "offset": from, "timeout": 0, "allowed_updates": ["message"] }),
            )
            .await?;
        let mut out = Vec::new();
        let mut next = from.max(0);
        for u in v.as_array().ok_or_else(|| self.odd())? {
            next = next.max(u["update_id"].as_i64().unwrap_or(0) + 1);
            let m = &u["message"];
            let chat = m["chat"]["id"].as_i64().unwrap_or(0).to_string();
            let listed = self.channel.chats.is_empty() || self.channel.chats.contains(&chat);
            let (Some(who), Some(text)) = (m["from"]["id"].as_i64(), m["text"].as_str()) else {
                continue;
            };
            if first || !listed || m["from"]["is_bot"] == true || text.trim() == "/start" {
                continue;
            }
            let name = m["from"]["username"]
                .as_str()
                .or_else(|| m["from"]["first_name"].as_str())
                .unwrap_or_default();
            let id = m["message_id"].as_i64().unwrap_or(0).to_string();
            out.push(self.message(&who.to_string(), name, text.to_owned(), &chat, &id));
        }
        at.read.insert(String::new(), next.to_string());
        Ok(out)
    }

    async fn read_slack(&self, at: &mut Cursor) -> Result<Vec<Message>, Trouble> {
        let me = self.me(at).await?;
        let mut out = Vec::new();
        for chat in &self.channel.chats {
            let Some(from) = at.read.get(chat).cloned() else {
                let now = Utc::now();
                at.read.insert(
                    chat.clone(),
                    format!("{}.{:06}", now.timestamp(), now.timestamp_subsec_micros()),
                );
                continue;
            };
            // The latest without a start: that tells of old threads too in
            // which somebody wrote since.
            let mut all: Vec<Value> = Vec::new();
            let mut page = String::new();
            for _ in 0..PAGES {
                let ask = [
                    ("channel", chat.as_str()),
                    ("limit", "100"),
                    ("cursor", &page),
                ];
                let v = self.slack("conversations.history", &ask).await?;
                all.extend(v["messages"].as_array().into_iter().flatten().cloned());
                page = more(&v);
                let read = |m: &Value| m["ts"].as_str().is_some_and(|t| t <= from.as_str());
                if page.is_empty() || all.iter().any(read) {
                    break;
                }
            }
            all.sort_by(|a, b| a["ts"].as_str().cmp(&b["ts"].as_str()));
            for m in &all {
                let Some(ts) = m["ts"].as_str().filter(|t| *t > from.as_str()) else {
                    continue;
                };
                at.read.insert(chat.clone(), ts.to_owned());
                out.extend(self.said_on_slack(m, &me, chat));
            }

            let mark = format!("{chat}/threads");
            let from = at.read.get(&mark).cloned().unwrap_or(from);
            let threads: Vec<(&str, &str)> = all
                .iter()
                .filter_map(|m| Some((m["ts"].as_str()?, m["latest_reply"].as_str()?)))
                .filter(|(_, last)| *last > from.as_str())
                .collect();
            // Only up to here: what comes while they are read is for the
            // next time, or a thread read before would lose it.
            let Some(until) = threads.iter().map(|(_, last)| *last).max() else {
                continue;
            };
            let mut new: Vec<Value> = Vec::new();
            for (thread, _) in &threads {
                let mut page = String::new();
                for _ in 0..PAGES {
                    let ask = [
                        ("channel", chat.as_str()),
                        ("ts", thread),
                        ("oldest", &from),
                        ("limit", "100"),
                        ("cursor", &page),
                    ];
                    let v = self.slack("conversations.replies", &ask).await?;
                    new.extend(v["messages"].as_array().into_iter().flatten().cloned());
                    page = more(&v);
                    if page.is_empty() {
                        break;
                    }
                }
            }
            new.retain(|m| {
                let ts = m["ts"].as_str().unwrap_or_default();
                // The first message of a thread comes with its replies.
                ts > from.as_str() && ts <= until && m["thread_ts"] != m["ts"]
            });
            new.sort_by(|a, b| a["ts"].as_str().cmp(&b["ts"].as_str()));
            out.extend(new.iter().filter_map(|m| self.said_on_slack(m, &me, chat)));
            at.read.insert(mark, until.to_owned());
        }
        Ok(out)
    }

    /// A message if it is for the bot: it calls it, or is a direct one (D…).
    fn said_on_slack(&self, m: &Value, me: &str, chat: &str) -> Option<Message> {
        let (who, text) = (m["user"].as_str()?, m["text"].as_str()?);
        let call = format!("<@{me}>");
        let called = text.contains(&call) || chat.starts_with('D');
        if !called || who == me || !m["bot_id"].is_null() || !m["subtype"].is_null() {
            return None;
        }
        let text = text.replace(&call, "").trim().to_owned();
        let thread = m["thread_ts"].as_str().or(m["ts"].as_str())?;
        Some(self.message(who, who, unescape(&text), chat, thread))
    }

    async fn read_discord(&self, at: &mut Cursor) -> Result<Vec<Message>, Trouble> {
        let me = self.me(at).await?;
        let mut out = Vec::new();
        for chat in &self.channel.chats {
            snowflake(chat).ok_or_else(|| {
                Trouble::new(
                    Kind::NotFound,
                    "discord",
                    format!("{chat:?} is not a channel's id."),
                )
                .fix("Copy it in Discord with Developer Mode on.")
            })?;
            let Some(from) = at.read.get(chat).cloned() else {
                let v = self
                    .discord(&format!("/channels/{chat}/messages?limit=1"), None)
                    .await?;
                let last = v[0]["id"].as_str().unwrap_or("0").to_owned();
                at.read.insert(chat.clone(), last);
                continue;
            };
            let v = self
                .discord(
                    &format!("/channels/{chat}/messages?limit=100&after={from}"),
                    None,
                )
                .await?;
            let last = snowflake(&from).unwrap_or(0);
            let mut all: Vec<(u64, &Value)> = v
                .as_array()
                .ok_or_else(|| self.odd())?
                .iter()
                .filter_map(|m| Some((snowflake(m["id"].as_str()?)?, m)))
                .collect();
            all.retain(|(id, _)| *id > last);
            all.sort_by_key(|(id, _)| *id);
            for (id, m) in all {
                at.read.insert(chat.clone(), id.to_string());
                let called = m["mentions"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|u| u["id"] == me.as_str()));
                let (Some(who), Some(text)) = (m["author"]["id"].as_str(), m["content"].as_str())
                else {
                    continue;
                };
                if !called || who == me || m["author"]["bot"] == true {
                    continue;
                }
                let text = text
                    .replace(&format!("<@{me}>"), "")
                    .replace(&format!("<@!{me}>"), "");
                let name = m["author"]["username"].as_str().unwrap_or_default();
                out.push(self.message(who, name, text.trim().to_owned(), chat, &id.to_string()));
            }
        }
        Ok(out)
    }

    async fn read_github(&self, at: &mut Cursor) -> Result<Vec<Message>, Trouble> {
        let Some(from) = at.read.get("since").cloned() else {
            at.read.insert("since".into(), now());
            return Ok(Vec::new());
        };
        let last: u64 = at.read.get("id").and_then(|n| n.parse().ok()).unwrap_or(0);
        let forge = Forge::of(self.programs, self.repo, Some(Host::GitHub)).await?;
        let mut out = Vec::new();
        for c in forge.comments_since(&from).await? {
            // An older comment that was changed comes up again.
            let new = c.id > last && c.at.as_str() >= from.as_str();
            if !new {
                continue;
            }
            at.read.insert("since".into(), c.at.clone());
            at.read.insert("id".into(), c.id.to_string());
            if let Some(text) = self.called(&c.body) {
                out.push(self.message(&c.login, &c.login, text, &c.issue, ""));
            }
        }
        Ok(out)
    }

    async fn read_linear(&self, at: &mut Cursor) -> Result<Vec<Message>, Trouble> {
        let At::Linear(l) = &self.at else {
            return Err(self.odd());
        };
        let Some(from) = at.read.get("since").cloned() else {
            at.read.insert("since".into(), now());
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        for c in linear::comments_since(l, &from).await? {
            at.read.insert("since".into(), c.at.clone());
            // `ENG` listens to the issues of that team.
            let team = c.issue.split('-').next().unwrap_or_default();
            if !self.channel.chats.is_empty() && !self.channel.chats.iter().any(|t| t == team) {
                continue;
            }
            if let Some(text) = self.called(&c.body) {
                out.push(self.message(&c.user, &c.name, text, &c.issue, ""));
            }
        }
        Ok(out)
    }

    /// The request in a comment that begins with `/name`.
    fn called(&self, body: &str) -> Option<String> {
        let rest = body
            .trim_start()
            .strip_prefix('/')?
            .strip_prefix(self.bot)?;
        (rest.is_empty() || rest.starts_with(char::is_whitespace)).then(|| rest.trim().to_owned())
    }

    /// Answers where the request was made. Nobody is notified by what the
    /// text says, only by the answer itself.
    pub async fn send(&self, to: &ReplyTo, text: &str) -> Result<(), Trouble> {
        let thread = to.thread.as_deref();
        match self.service() {
            Service::Telegram => {
                let mut b = json!({ "chat_id": to.chat, "text": shorten(text, MAX_ANSWER),
                    "link_preview_options": { "is_disabled": true } });
                if let Some(id) = thread.and_then(|t| t.parse::<i64>().ok()) {
                    b["reply_parameters"] =
                        json!({ "message_id": id, "allow_sending_without_reply": true });
                }
                self.telegram("sendMessage", &b).await.map(drop)
            }
            Service::Slack => {
                // `<!channel>` and `<@U1>` would call people.
                let text = shorten(text, MAX_ANSWER)
                    .replace('&', "&amp;")
                    .replace('<', "&lt;")
                    .replace('>', "&gt;");
                let mut b = vec![
                    ("channel", to.chat.as_str()),
                    ("text", &text),
                    ("unfurl_links", "false"),
                    ("unfurl_media", "false"),
                ];
                b.extend(thread.map(|t| ("thread_ts", t)));
                self.slack("chat.postMessage", &b).await.map(drop)
            }
            Service::Discord => {
                snowflake(&to.chat).ok_or_else(|| self.odd())?;
                let mut b = json!({ "content": shorten(text, MAX_ANSWER),
                    "allowed_mentions": { "parse": [] } });
                if let Some(id) = thread {
                    b["message_reference"] =
                        json!({ "message_id": id, "fail_if_not_exists": false });
                }
                self.discord(&format!("/channels/{}/messages", to.chat), Some(&b))
                    .await
                    .map(drop)
            }
            Service::Github => {
                Forge::of(self.programs, self.repo, Some(Host::GitHub))
                    .await?
                    .comment(&to.chat, &self.signed(text))
                    .await
            }
            Service::Linear => {
                let At::Linear(l) = &self.at else {
                    return Err(self.odd());
                };
                linear::comment(l, &to.chat, &self.signed(text)).await
            }
        }
    }

    /// Posted with the user's login, so it says who wrote it. That it
    /// starts this way also keeps it from being a request; see [`called`].
    ///
    /// [`called`]: Self::called
    fn signed(&self, text: &str) -> String {
        // An `@name` in it would notify someone.
        let text = shorten(text, MAX_COMMENT).replace('@', "@\u{200b}");
        format!("**{}**, a Director bot:\n\n{text}", self.bot)
    }
}

fn now() -> String {
    Utc::now().to_rfc3339_opts(SecondsFormat::Secs, true)
}

/// A Discord id. It becomes part of an address, so nothing else will do.
fn snowflake(s: &str) -> Option<u64> {
    s.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| s.parse().ok())?
}

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn shorten(s: &str, max: usize) -> String {
    let s = s.trim();
    if s.chars().count() <= max {
        return s.to_owned();
    }
    format!("{}\n\n(cut; the whole answer is in Director)", cut(s, max))
}

/// How long to wait between two looks. GitHub and Linear count every
/// request against the user's own allowance.
pub const fn pause(service: Service) -> std::time::Duration {
    std::time::Duration::from_secs(match service {
        Service::Telegram => 3,
        Service::Discord => 5,
        Service::Slack => 10,
        Service::Github | Service::Linear => 60,
    })
}

/// A comment on GitHub.
pub(crate) struct Comment {
    pub id: u64,
    pub at: String,
    pub login: String,
    pub body: String,
    /// The issue's or pull request's number.
    pub issue: String,
}

/// When a limit ends, or a minute from now.
pub fn try_again(t: &Trouble) -> DateTime<Utc> {
    let soon = Utc::now() + chrono::Duration::seconds(60);
    t.resets_at.map_or(soon, |r| r.max(soon))
}
