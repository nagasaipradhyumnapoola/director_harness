//! Lark, and Feishu at its own address, for bots (ADR-098).
//!
//! The app of the bot is asked for what was said in its chats, as the other
//! services are: nothing of the user's computer is open to Lark.

use serde_json::{Value, json};
use tokio::sync::OnceCell;

use crate::accounts::answer;
use crate::cut;
use crate::trouble::{Kind, Trouble};

const LARK: &str = "lark";
/// Pages of messages read in one go; the rest is read the next time.
const PAGES: usize = 5;

pub(crate) struct App {
    url: String,
    id: String,
    secret: String,
    client: reqwest::Client,
    token: OnceCell<String>,
}

/// Something said in a chat.
pub(crate) struct Said {
    pub id: String,
    /// The first message of the replies it is one of.
    pub root: Option<String>,
    pub parent: Option<String>,
    pub who: String,
    /// In milliseconds.
    pub at: i64,
    text: String,
    /// Who is called in it: the word that stands for them, who, and how
    /// they are called.
    calls: Vec<(String, String, String)>,
}

impl Said {
    pub fn calls(&self, who: &str) -> bool {
        self.calls.iter().any(|(_, id, _)| id == who)
    }

    /// Its words, with names in them and without the call of `me`.
    pub fn words(&self, me: &str) -> String {
        // `@_user_10` begins like `@_user_1`.
        let mut all: Vec<_> = self.calls.iter().collect();
        all.sort_by_key(|(key, ..)| std::cmp::Reverse(key.len()));
        let mut out = self.text.clone();
        for (key, id, name) in all {
            let as_said = if id == me {
                String::new()
            } else {
                format!("@{name}")
            };
            out = out.replace(key, &as_said);
        }
        out.trim().to_owned()
    }
}

/// An id becomes part of an address, so it can be nothing else.
fn id(s: &str) -> Result<&str, Trouble> {
    let ok = !s.is_empty()
        && s.len() <= 100
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    if ok {
        Ok(s)
    } else {
        Err(
            Trouble::new(Kind::NotFound, LARK, format!("{s:?} is not a chat's id."))
                .fix("Use the chat's id, which starts with oc_."),
        )
    }
}

fn said(m: &Value) -> Option<Said> {
    let text = |v: &Value| v.as_str().filter(|s| !s.is_empty()).map(str::to_owned);
    let person = m["sender"]["sender_type"] == "user" && m["deleted"] != true;
    if !person || m["msg_type"] != "text" {
        return None;
    }
    let body: Value = serde_json::from_str(m["body"]["content"].as_str()?).ok()?;
    let calls = m["mentions"].as_array().into_iter().flatten();
    Some(Said {
        id: text(&m["message_id"])?,
        root: text(&m["root_id"]),
        parent: text(&m["parent_id"]),
        who: text(&m["sender"]["id"])?,
        at: at(m)?,
        text: body["text"].as_str()?.to_owned(),
        calls: calls
            .filter_map(|c| {
                let name = c["name"].as_str().unwrap_or_default();
                Some((text(&c["key"])?, text(&c["id"])?, cut(name, 80)))
            })
            .collect(),
    })
}

fn at(m: &Value) -> Option<i64> {
    m["create_time"].as_str()?.parse().ok()
}

impl App {
    /// `key` is the app's id and its secret, with `:` between them.
    pub fn new(url: String, key: &str, client: reqwest::Client) -> Self {
        let (id, secret) = key.split_once(':').unwrap_or((key, ""));
        Self {
            url,
            id: id.to_owned(),
            secret: secret.to_owned(),
            client,
            token: OnceCell::new(),
        }
    }

    /// What Lark answers, or its reason in words that help.
    async fn read(r: Result<reqwest::Response, reqwest::Error>) -> Result<Value, Trouble> {
        let v = match r {
            // It names its reason in the body, also when it answers 400.
            Ok(r) if r.status().as_u16() == 400 => r.json().await.unwrap_or_default(),
            r => answer(LARK, r).await?,
        };
        let code = v["code"].as_i64().unwrap_or(-1);
        if code == 0 {
            return Ok(v);
        }
        let reason = cut(v["msg"].as_str().unwrap_or("no reason given"), 200);
        let (kind, fix) = match code {
            10003 | 10014 | 99_991_661..=99_991_665 => {
                return Err(Trouble::new(
                    Kind::NotSignedIn,
                    LARK,
                    "Lark refused the app's id or its secret.",
                ));
            }
            230_002 => (Kind::NotFound, "Add the bot to the group first."),
            230_006 => (
                Kind::MissingScope,
                "Switch on the bot in the app's features, and publish a version of the app.",
            ),
            230_027 | 99_991_672 | 99_991_679 => (
                Kind::MissingScope,
                "Give the app im:message, im:message.group_msg and im:chat:readonly, and publish \
                 a version of it.",
            ),
            230_020 | 99_991_400 => (Kind::RateLimited, "Director waits and tries again."),
            _ => (Kind::Other, "See the app in Lark's developer console."),
        };
        Err(Trouble::new(kind, LARK, format!("Lark answered {code}: {reason}")).fix(fix))
    }

    async fn token(&self) -> Result<&str, Trouble> {
        let get = || async {
            let r = self
                .client
                .post(format!(
                    "{}/open-apis/auth/v3/tenant_access_token/internal",
                    self.url
                ))
                .json(&json!({ "app_id": self.id, "app_secret": self.secret }))
                .send()
                .await;
            let v = Self::read(r).await?;
            let t = v["tenant_access_token"].as_str();
            t.map(str::to_owned)
                .ok_or_else(|| Trouble::other(LARK, "It gave no token."))
        };
        self.token.get_or_try_init(get).await.map(String::as_str)
    }

    async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Value, Trouble> {
        let r = self
            .client
            .get(format!("{}/open-apis{path}", self.url))
            .bearer_auth(self.token().await?)
            .query(query)
            .send()
            .await;
        Self::read(r).await
    }

    pub async fn hello(&self) -> Result<(String, String), Trouble> {
        let v = self.get("/bot/v3/info", &[]).await?;
        let of = |k: &str| v["bot"][k].as_str().unwrap_or_default().to_owned();
        if of("open_id").is_empty() {
            return Err(Trouble::other(LARK, "The app has no bot.")
                .fix("Switch on the bot in the app's features."));
        }
        Ok((of("open_id"), of("app_name")))
    }

    /// What people wrote in `chat` after `from`, oldest first.
    pub async fn since(&self, chat: &str, from: i64) -> Result<Vec<Said>, Trouble> {
        // It counts in seconds here, and tells milliseconds.
        let start = (from / 1000).to_string();
        let mut out = Vec::new();
        let mut page = String::new();
        for _ in 0..PAGES {
            let mut ask = vec![
                ("container_id_type", "chat"),
                ("container_id", id(chat)?),
                ("start_time", &start),
                ("sort_type", "ByCreateTimeAsc"),
                ("page_size", "50"),
            ];
            if !page.is_empty() {
                ask.push(("page_token", &page));
            }
            let v = self.get("/im/v1/messages", &ask).await?;
            let new = v["data"]["items"].as_array().into_iter().flatten();
            out.extend(new.filter_map(said).filter(|m| m.at > from));
            page = v["data"]["page_token"].as_str().unwrap_or_default().into();
            if v["data"]["has_more"] != true || page.is_empty() {
                break;
            }
        }
        out.sort_by_key(|m| m.at);
        Ok(out)
    }

    /// Whether only the bot and one person are in it.
    pub async fn is_direct(&self, chat: &str) -> Result<bool, Trouble> {
        let v = self
            .get(&format!("/im/v1/chats/{}", id(chat)?), &[])
            .await?;
        Ok(v["data"]["chat_mode"] == "p2p")
    }

    /// Answers a message, or writes to the chat without one.
    pub async fn reply(
        &self,
        chat: &str,
        to: Option<&str>,
        kind: &str,
        content: &Value,
    ) -> Result<Option<String>, Trouble> {
        let mut body = json!({ "msg_type": kind, "content": content.to_string() });
        let path = match to {
            Some(m) => format!("/im/v1/messages/{}/reply", id(m)?),
            None => {
                body["receive_id"] = json!(id(chat)?);
                "/im/v1/messages?receive_id_type=chat_id".to_owned()
            }
        };
        let r = self
            .client
            .post(format!("{}/open-apis{path}", self.url))
            .bearer_auth(self.token().await?)
            .json(&body)
            .send()
            .await;
        let v = Self::read(r).await?;
        Ok(v["data"]["message_id"].as_str().map(str::to_owned))
    }

    /// Gives it a file, which a message names afterwards.
    pub async fn upload(&self, kind: String, form: Vec<u8>) -> Result<String, Trouble> {
        let r = self
            .client
            .post(format!("{}/open-apis/im/v1/files", self.url))
            .bearer_auth(self.token().await?)
            .header("Content-Type", kind)
            .body(form)
            .send()
            .await;
        let v = Self::read(r).await?;
        let key = v["data"]["file_key"].as_str();
        key.map(str::to_owned)
            .ok_or_else(|| Trouble::other(LARK, "It took no file."))
    }
}
