//! Where bots listen and answer (parity row O-H02, ADR-052, ADR-098):
//! Telegram, Slack, Discord, Lark, Messages on a Mac, comments on GitHub,
//! and comments in Linear.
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
use std::path::{Path, PathBuf};

use chrono::{DateTime, SecondsFormat, Utc};
use director_core::bots::{Channel, ReplyTo, Service};
use director_providers::keys::KeyStore;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::accounts::{Linear, Trackers, answer, check_url, client};
use crate::forge::{Forge, Host};
use crate::trouble::{Kind, Trouble};
use crate::{Programs, cut, imessage, lark, linear};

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
    /// The message it is a reply to.
    pub answers: Option<String>,
    /// What they are there, as `discord:role/123`. Only looked up where a
    /// role is on the bot's list.
    pub roles: Vec<String>,
}

/// What became of an answer.
#[derive(Debug, Default)]
pub struct Sent {
    /// What its messages are called there.
    pub ids: Vec<String>,
    /// Why a file of it did not arrive, though the words did.
    pub missing: Option<Trouble>,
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
        // The id of the app and its secret.
        Service::Lark => key.split_once(':').is_some_and(|(id, secret)| {
            let word = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_graphic());
            word(id) && word(secret)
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
    /// The bot's list, for the roles in it.
    pub people: &'a [String],
    at: At,
}

enum At {
    Chat {
        url: String,
        key: String,
        client: reqwest::Client,
    },
    Linear(Linear),
    Lark(lark::App),
    Github,
    Messages,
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
        let own = |default: &str| -> Result<(String, String, reqwest::Client), Trouble> {
            managed::check(Ability::ChatServices)
                .map_err(|e| Trouble::other(service.as_str(), e))?;
            let url = channel.url.as_deref().unwrap_or(default);
            let key = match new_key {
                Some(k) => k.trim().to_owned(),
                None => key(keys, project, bot, service)?,
            };
            check_key(service, &key)?;
            let url = check_url(url).map_err(|e| Trouble::other(service.as_str(), e))?;
            Ok((url, key, client(service.as_str())?))
        };
        let chat =
            |default: &str| own(default).map(|(url, key, client)| At::Chat { url, key, client });
        let at = match service {
            Service::Telegram => chat("https://api.telegram.org")?,
            Service::Slack => chat("https://slack.com/api")?,
            Service::Discord => chat("https://discord.com/api/v10")?,
            Service::Lark => {
                let (url, key, client) = own("https://open.larksuite.com")?;
                At::Lark(lark::App::new(url, &key, client))
            }
            Service::Imessage => {
                managed::check(Ability::ChatServices)
                    .map_err(|e| Trouble::other(service.as_str(), e))?;
                imessage::there(programs)?;
                At::Messages
            }
            Service::Github => At::Github,
            Service::Linear => At::Linear(Trackers::load(home, keys)?.linear()?),
        };
        Ok(Self {
            bot,
            channel,
            programs,
            repo,
            people: &[],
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
        self.telegram_with(method, |r| r.json(body)).await
    }

    async fn telegram_with(
        &self,
        method: &str,
        body: impl FnOnce(reqwest::RequestBuilder) -> reqwest::RequestBuilder,
    ) -> Result<Value, Trouble> {
        let At::Chat { url, key, client } = &self.at else {
            return Err(self.odd());
        };
        // The key is part of the address here; `answer` leaves the address
        // out of what it says.
        let r = body(client.post(format!("{url}/bot{key}/{method}")))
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
                "Give the Slack app the scopes channels:history, groups:history, im:history, \
                 chat:write and, for files, files:write, and install it again.",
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
        self.discord_with(path, body.is_some(), |r| match body {
            Some(b) => r.json(b),
            None => r,
        })
        .await
    }

    async fn discord_with(
        &self,
        path: &str,
        post: bool,
        body: impl FnOnce(reqwest::RequestBuilder) -> reqwest::RequestBuilder,
    ) -> Result<Value, Trouble> {
        let At::Chat { url, key, client } = &self.at else {
            return Err(self.odd());
        };
        let r = body(if post {
            client.post(format!("{url}{path}"))
        } else {
            client.get(format!("{url}{path}"))
        });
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
            Service::Lark => {
                let At::Lark(app) = &self.at else {
                    return Err(self.odd());
                };
                app.hello().await.map_err(|t| self.key_help(t))
            }
            Service::Imessage => {
                imessage::last(self.programs, self.repo).await?;
                Ok((String::new(), "Messages".into()))
            }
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
            Service::Lark => self.read_lark(at).await,
            Service::Imessage => self.read_messages(at).await,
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
                topic: None,
            },
            answers: None,
            roles: Vec::new(),
        }
    }

    async fn read_lark(&self, at: &mut Cursor) -> Result<Vec<Message>, Trouble> {
        let At::Lark(app) = &self.at else {
            return Err(self.odd());
        };
        let me = self.me(at).await?;
        let mut out = Vec::new();
        for chat in &self.channel.chats {
            let Some(from) = at.read.get(chat).and_then(|n| n.parse::<i64>().ok()) else {
                let now = Utc::now().timestamp_millis();
                at.read.insert(chat.clone(), now.to_string());
                continue;
            };
            let direct = format!("{chat}/direct");
            for m in app.since(chat, from).await.map_err(|t| self.key_help(t))? {
                at.read.insert(chat.clone(), m.at.to_string());
                let mut called = m.calls(&me);
                if !called {
                    // In a chat of two nobody has to be called.
                    if !at.read.contains_key(&direct) {
                        let two = app.is_direct(chat).await.unwrap_or(false);
                        at.read.insert(direct.clone(), two.to_string());
                    }
                    called = at.read.get(&direct).is_some_and(|d| d == "true");
                }
                if !called || m.who == me {
                    continue;
                }
                let root = m.root.as_deref().unwrap_or(&m.id);
                let mut said = self.message(&m.who, &m.who, m.words(&me), chat, root);
                said.answers.clone_from(&m.parent);
                out.push(said);
            }
        }
        Ok(out)
    }

    async fn read_messages(&self, at: &mut Cursor) -> Result<Vec<Message>, Trouble> {
        let Some(from) = at.read.get("").and_then(|n| n.parse::<i64>().ok()) else {
            let last = imessage::last(self.programs, self.repo).await?;
            at.read.insert(String::new(), last.to_string());
            return Ok(Vec::new());
        };
        let mine = format!("{}, a Director bot:", self.bot);
        let mut out = Vec::new();
        for m in imessage::since(self.programs, self.repo, from).await? {
            at.read.insert(String::new(), m.row.to_string());
            let chats = &self.channel.chats;
            // To oneself its answers come back as well.
            if chats.iter().any(|c| *c == m.chat || *c == m.with) && !m.text.starts_with(&mine) {
                let mut said = self.message(&m.who, &m.who, m.text, &m.chat, &m.id);
                said.answers = m.answers;
                out.push(said);
            }
        }
        Ok(out)
    }

    /// The roles of `who` on the server of the channel `chat`, when the
    /// list names roles and not them.
    async fn roles(&self, at: &mut Cursor, chat: &str, who: &str) -> Vec<String> {
        const ROLE: &str = "discord:role/";
        let listed = self.people.iter().any(|p| p == &format!("discord:{who}"));
        let wanted = self.people.iter().any(|p| p.starts_with(ROLE));
        if listed || !wanted || snowflake(who).is_none() {
            return Vec::new();
        }
        let place = format!("{chat}/server");
        if !at.read.contains_key(&place) {
            let v = self.discord(&format!("/channels/{chat}"), None).await;
            let id = v
                .ok()
                .and_then(|v| Some(v["guild_id"].as_str()?.to_owned()));
            if let Some(id) = id.filter(|i| snowflake(i).is_some()) {
                at.read.insert(place.clone(), id);
            }
        }
        let Some(server) = at.read.get(&place) else {
            return Vec::new();
        };
        // One whose roles cannot be seen has none.
        let v = self
            .discord(&format!("/guilds/{server}/members/{who}"), None)
            .await
            .unwrap_or_default();
        let all = v["roles"].as_array().into_iter().flatten();
        all.filter_map(|r| Some(format!("{ROLE}{}", r.as_str()?)))
            .collect()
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
            let text = m["text"].as_str().or(m["caption"].as_str());
            let (Some(who), Some(text)) = (m["from"]["id"].as_i64(), text) else {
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
            let mut said = self.message(&who.to_string(), name, text.to_owned(), &chat, &id);
            if m["is_topic_message"] == true {
                said.reply_to.topic = m["message_thread_id"].as_i64().map(|t| t.to_string());
            }
            // In a topic every message is a reply to the one that made it.
            let to = m["reply_to_message"]["message_id"].as_i64();
            said.answers = to
                .map(|t| t.to_string())
                .filter(|t| said.reply_to.topic.as_ref() != Some(t));
            out.push(said);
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
                let mut said =
                    self.message(who, name, text.trim().to_owned(), chat, &id.to_string());
                let to = m["message_reference"]["message_id"].as_str();
                said.answers = to.map(str::to_owned);
                said.roles = self.roles(at, chat, who).await;
                out.push(said);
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

    /// Answers where the request was made, with the files after the words.
    /// Nobody is notified by what the text says, only by the answer itself.
    pub async fn send(&self, to: &ReplyTo, text: &str, files: &[PathBuf]) -> Result<Sent, Trouble> {
        let mut to = to.clone();
        let service = self.service().as_str();
        let first = self.words(&mut to, text).await?;
        let mut out = Sent {
            ids: first.into_iter().collect(),
            missing: None,
        };
        for f in files {
            let sent = async {
                let bytes = tokio::fs::read(f)
                    .await
                    .map_err(|e| Trouble::other(service, e.to_string()))?;
                let name = f.file_name().unwrap_or_default().to_string_lossy();
                self.file(&to, f, &name, bytes).await
            };
            match sent.await {
                Ok(id) => out.ids.extend(id),
                Err(t) => out.missing = Some(t),
            }
        }
        Ok(out)
    }

    /// The words of an answer; what its message is called, where that is
    /// known.
    async fn words(&self, to: &mut ReplyTo, text: &str) -> Result<Option<String>, Trouble> {
        let thread = to.thread.clone();
        let thread = thread.as_deref();
        match self.service() {
            Service::Telegram => {
                let mut b = json!({ "chat_id": to.chat, "text": shorten(text, MAX_ANSWER),
                    "link_preview_options": { "is_disabled": true } });
                if let Some(id) = thread.and_then(|t| t.parse::<i64>().ok()) {
                    b["reply_parameters"] =
                        json!({ "message_id": id, "allow_sending_without_reply": true });
                }
                let topic = to.topic.as_deref().and_then(|t| t.parse::<i64>().ok());
                if let Some(t) = topic {
                    b["message_thread_id"] = json!(t);
                }
                let v = match self.telegram("sendMessage", &b).await {
                    // The topic was closed, or is one of a private chat that
                    // Telegram does not take here: the answer is a reply, so
                    // it is still found.
                    Err(t) if topic.is_some() && t.message.contains("thread not found") => {
                        to.topic = None;
                        b["message_thread_id"] = Value::Null;
                        self.telegram("sendMessage", &b).await?
                    }
                    v => v?,
                };
                Ok(v["message_id"].as_i64().map(|n| n.to_string()))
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
                let v = self.slack("chat.postMessage", &b).await?;
                Ok(v["ts"].as_str().map(str::to_owned))
            }
            Service::Discord => {
                snowflake(&to.chat).ok_or_else(|| self.odd())?;
                let mut b = json!({ "content": shorten(text, MAX_ANSWER),
                    "allowed_mentions": { "parse": [] } });
                if let Some(id) = thread {
                    b["message_reference"] =
                        json!({ "message_id": id, "fail_if_not_exists": false });
                }
                let v = self
                    .discord(&format!("/channels/{}/messages", to.chat), Some(&b))
                    .await?;
                Ok(v["id"].as_str().map(str::to_owned))
            }
            Service::Lark => {
                let At::Lark(app) = &self.at else {
                    return Err(self.odd());
                };
                // `<at user_id="all">` would call everybody.
                let text = shorten(text, MAX_ANSWER).replace("<at", "<\u{200b}at");
                app.reply(&to.chat, thread, "text", &json!({ "text": text }))
                    .await
                    .map_err(|t| self.key_help(t))
            }
            // It is written as the user, so it says who wrote it.
            Service::Imessage => {
                let text = format!(
                    "{}, a Director bot:\n\n{}",
                    self.bot,
                    shorten(text, MAX_ANSWER)
                );
                imessage::say(self.programs, self.repo, &to.chat, &text).await?;
                Ok(None)
            }
            Service::Github => {
                Forge::of(self.programs, self.repo, Some(Host::GitHub))
                    .await?
                    .comment(&to.chat, &self.signed(text))
                    .await?;
                Ok(None)
            }
            Service::Linear => {
                let At::Linear(l) = &self.at else {
                    return Err(self.odd());
                };
                linear::comment(l, &to.chat, &self.signed(text)).await?;
                Ok(None)
            }
        }
    }

    /// One file of an answer.
    async fn file(
        &self,
        to: &ReplyTo,
        path: &Path,
        name: &str,
        bytes: Vec<u8>,
    ) -> Result<Option<String>, Trouble> {
        let thread = to.thread.as_deref().unwrap_or_default();
        match self.service() {
            Service::Telegram => {
                let mut b = vec![("chat_id", to.chat.as_str())];
                b.extend(to.topic.as_deref().map(|t| ("message_thread_id", t)));
                let (kind, form) = form(&b, "document", name, &bytes)?;
                let v = self
                    .telegram_with("sendDocument", |r| {
                        r.header("Content-Type", kind).body(form)
                    })
                    .await?;
                Ok(v["message_id"].as_i64().map(|n| n.to_string()))
            }
            Service::Discord => {
                snowflake(&to.chat).ok_or_else(|| self.odd())?;
                let mut b = json!({ "allowed_mentions": { "parse": [] } });
                if !thread.is_empty() {
                    b["message_reference"] =
                        json!({ "message_id": thread, "fail_if_not_exists": false });
                }
                let b = b.to_string();
                let (kind, form) = form(&[("payload_json", &b)], "files[0]", name, &bytes)?;
                let v = self
                    .discord_with(&format!("/channels/{}/messages", to.chat), true, |r| {
                        r.header("Content-Type", kind).body(form)
                    })
                    .await?;
                Ok(v["id"].as_str().map(str::to_owned))
            }
            Service::Slack => {
                let size = bytes.len().to_string();
                let ask = [("filename", name), ("length", size.as_str())];
                let v = self.slack("files.getUploadURLExternal", &ask).await?;
                let (Some(url), Some(id)) = (v["upload_url"].as_str(), v["file_id"].as_str())
                else {
                    return Err(self.odd());
                };
                self.put_on_slack(url, bytes).await?;
                let files = json!([{ "id": id, "title": name }]).to_string();
                let mut done = vec![("files", files.as_str()), ("channel_id", &to.chat)];
                if !thread.is_empty() {
                    done.push(("thread_ts", thread));
                }
                self.slack("files.completeUploadExternal", &done).await?;
                Ok(None)
            }
            Service::Lark => {
                let At::Lark(app) = &self.at else {
                    return Err(self.odd());
                };
                let (kind, form) = form(
                    &[("file_type", "stream"), ("file_name", name)],
                    "file",
                    name,
                    &bytes,
                )?;
                let key = app.upload(kind, form).await?;
                let root = to.thread.as_deref();
                app.reply(&to.chat, root, "file", &json!({ "file_key": key }))
                    .await
            }
            Service::Imessage => {
                imessage::hand(self.programs, self.repo, &to.chat, path).await?;
                Ok(None)
            }
            Service::Github | Service::Linear => Err(Trouble::other(
                self.service().as_str(),
                format!("No file can be sent there; {name} is in Director."),
            )),
        }
    }

    /// Slack names another address for the file itself. The key does not go
    /// there, and the file goes nowhere but to Slack.
    async fn put_on_slack(&self, url: &str, bytes: Vec<u8>) -> Result<(), Trouble> {
        let At::Chat {
            url: api, client, ..
        } = &self.at
        else {
            return Err(self.odd());
        };
        let host = |u: &str| url::Url::parse(u).ok().map(|u| u.origin());
        let slacks = url::Url::parse(url).is_ok_and(|u| {
            let there = u.host_str().unwrap_or_default();
            u.scheme() == "https" && (there == "slack.com" || there.ends_with(".slack.com"))
        });
        if !slacks && host(url) != host(api) {
            return Err(self.odd());
        }
        let r = client.post(url).body(bytes).send().await;
        answer("slack", r).await.map(drop)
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

/// A form with a file in it, and the header that goes with it.
fn form(
    fields: &[(&str, &str)],
    field: &str,
    name: &str,
    bytes: &[u8],
) -> Result<(String, Vec<u8>), Trouble> {
    let mut mark = [0u8; 16];
    getrandom::fill(&mut mark).map_err(|e| Trouble::other("director", e.to_string()))?;
    let mark: String = mark.iter().map(|b| format!("{b:02x}")).collect();
    let mut out = Vec::with_capacity(bytes.len() + 1024);
    for (k, v) in fields {
        out.extend(
            format!("--{mark}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n")
                .as_bytes(),
        );
    }
    let name = name.replace(['\r', '\n'], "").replace('"', "%22");
    out.extend(
        format!(
            "--{mark}\r\nContent-Disposition: form-data; name=\"{field}\"; filename=\"{name}\"\r\n\
             Content-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    out.extend(bytes);
    out.extend(format!("\r\n--{mark}--\r\n").as_bytes());
    Ok((format!("multipart/form-data; boundary={mark}"), out))
}

/// How long to wait between two looks. GitHub and Linear count every
/// request against the user's own allowance.
pub const fn pause(service: Service) -> std::time::Duration {
    std::time::Duration::from_secs(match service {
        Service::Telegram | Service::Imessage => 3,
        Service::Discord | Service::Lark => 5,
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
