//! The user's Gmail and Google Calendar, for the bots they switch it on for
//! (parity row O-H02, ADR-085).
//!
//! The user signs in to an app of their own at Google, so nobody else stands
//! between this computer and their mail. The sign-in is in the keychain and
//! goes only to Google. Director reads, and with a second permission it
//! writes drafts. It never sends: Google has no permission for drafts that
//! does not also allow sending, so there is no function for it here.

use std::path::Path;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, URL_SAFE, URL_SAFE_NO_PAD};
use chrono::{DateTime, SecondsFormat, Utc};
use director_core::bots::Draft;
use director_providers::keys::KeyStore;
use futures_util::{StreamExt, TryStreamExt, stream};
use reqwest::RequestBuilder;
use serde_json::{Value, json};
use url::Url;

use crate::accounts::{self, GoogleAt, check_url};
use crate::cut;
use crate::mcp::sign_in::{self, Begun, Session, Way};
use crate::mcp::vault;
use crate::trouble::{Kind, Trouble};

const NAME: &str = "google";
/// An access token for one process, instead of the sign-in.
pub const TOKEN: &str = "DIRECTOR_GOOGLE_TOKEN";
const MAIL: &str = "https://www.googleapis.com/auth/gmail.readonly";
const WRITE: &str = "https://www.googleapis.com/auth/gmail.compose";
const CALENDAR: &str = "https://www.googleapis.com/auth/calendar.events.owned.readonly";
/// The most of one mail that a bot is shown, in characters.
const BODY: usize = 3000;

struct Places {
    authorize: String,
    token: String,
    revoke: String,
    issuer: String,
    mail: String,
    calendar: String,
}

impl Places {
    /// `url` is another address than Google's own, such as a proxy.
    fn of(url: Option<&str>) -> Result<Self, Trouble> {
        let Some(u) = url else {
            return Ok(Self {
                authorize: "https://accounts.google.com/o/oauth2/v2/auth".into(),
                token: "https://oauth2.googleapis.com/token".into(),
                revoke: "https://oauth2.googleapis.com/revoke".into(),
                issuer: "https://accounts.google.com".into(),
                mail: "https://gmail.googleapis.com/gmail/v1/users/me".into(),
                calendar: "https://www.googleapis.com/calendar/v3/calendars/primary".into(),
            });
        };
        let u = check_url(u).map_err(other)?;
        Ok(Self {
            authorize: format!("{u}/auth"),
            token: format!("{u}/token"),
            revoke: format!("{u}/revoke"),
            mail: format!("{u}/gmail/v1/users/me"),
            calendar: format!("{u}/calendar/v3/calendars/primary"),
            issuer: u,
        })
    }
}

fn other(e: impl std::fmt::Display) -> Trouble {
    Trouble::other(NAME, e.to_string())
}

fn signed_out(why: &str) -> Trouble {
    Trouble::new(Kind::NotSignedIn, NAME, why).fix(
        "Sign in again under Bots, or with `director connect google`. While your app at Google is \
         in testing, Google ends each sign-in after 7 days; publish the app to keep it.",
    )
}

/// Begins a sign-in to the user's own app at Google. `secret` is what Google
/// gives out with an app for computers.
pub async fn begin(at: &GoogleAt, secret: Option<String>) -> Result<Begun, String> {
    let e = |t: Trouble| t.to_string();
    let p = Places::of(at.url.as_deref()).map_err(e)?;
    let mut scope = vec![MAIL, CALENDAR];
    if at.drafts {
        scope.push(WRITE);
    }
    sign_in::begin_at(Way {
        authorize: Url::parse(&p.authorize).map_err(|e| e.to_string())?,
        token: Url::parse(&p.token).map_err(|e| e.to_string())?,
        issuer: p.issuer,
        scope: scope.join(" "),
        client_id: at.client.clone(),
        client_secret: secret.filter(|s| !s.trim().is_empty()),
        // Without it, a second sign-in would bring no way to renew it.
        more: &[("prompt", "consent")],
    })
    .await
}

/// Keeps a sign-in that worked, and which app it is of.
pub fn keep(home: &Path, keys: &dyn KeyStore, at: GoogleAt, s: &Session) -> Result<(), String> {
    vault::set_own(keys, NAME, s)?;
    let mut all = accounts::load(home)?;
    all.google = Some(at);
    accounts::save(home, &all)
}

/// Tells Google to end the sign-in and forgets it here, which is done in any
/// case. What Google did not take is said.
pub async fn forget(home: &Path, keys: &dyn KeyStore) -> Result<(), Trouble> {
    let mut all = accounts::load(home).map_err(other)?;
    let at = all.google.take();
    let session = vault::own(keys, NAME).map_err(other)?;
    vault::end_own(keys, NAME).map_err(other)?;
    accounts::save(home, &all).map_err(other)?;
    let (Some(at), Some(s)) = (at, session) else {
        return Ok(());
    };
    let p = Places::of(at.url.as_deref())?;
    let r = accounts::client(NAME)?
        .post(&p.revoke)
        .form(&[("token", s.refresh.as_deref().unwrap_or(&s.access))])
        .send()
        .await;
    match r {
        // 400: it had ended already.
        Ok(r) if r.status().is_success() || r.status().as_u16() == 400 => Ok(()),
        _ => Err(
            other("It is forgotten here, but Google could not be told to end it.").fix(
                "Remove your app's access at https://myaccount.google.com/permissions yourself.",
            ),
        ),
    }
}

/// Whether there is a sign-in, or a token for this process.
pub fn connected(home: &Path) -> bool {
    std::env::var_os(TOKEN).is_some() || accounts::load(home).is_ok_and(|a| a.google.is_some())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mail {
    pub id: String,
    pub at: DateTime<Utc>,
    pub from: String,
    pub to: String,
    pub subject: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub id: String,
    /// Not known for one that takes the whole day.
    pub start: Option<DateTime<Utc>>,
    /// As the calendar says it: a time with its zone, or a day.
    pub from: String,
    pub to: String,
    pub title: String,
    pub place: String,
    pub about: String,
    pub with: Vec<String>,
}

pub struct Google<'a> {
    home: &'a Path,
    keys: &'a dyn KeyStore,
    places: Places,
    drafts: bool,
    client: reqwest::Client,
}

impl<'a> Google<'a> {
    pub fn open(home: &'a Path, keys: &'a dyn KeyStore) -> Result<Self, Trouble> {
        let at = accounts::load(home).map_err(other)?.google;
        if at.is_none() && std::env::var_os(TOKEN).is_none() {
            return Err(signed_out("Google is not connected."));
        }
        let at = at.unwrap_or_default();
        Ok(Self {
            home,
            keys,
            places: Places::of(at.url.as_deref())?,
            drafts: at.drafts,
            client: accounts::client(NAME)?,
        })
    }

    /// The token to send. `refused` is one that Google did not take.
    async fn token(&self, refused: Option<&str>) -> Result<String, Trouble> {
        if let Ok(t) = std::env::var(TOKEN) {
            return if refused.is_some() {
                Err(signed_out("Google refused the token."))
            } else {
                Ok(t)
            };
        }
        let good = |s: &Session| s.is_fresh() && refused != Some(s.access.as_str());
        let read = || {
            vault::own(self.keys, NAME)
                .map_err(other)?
                // One of another address is not for this one.
                .filter(|s| s.token_url == self.places.token)
                .ok_or_else(|| signed_out("The sign-in to Google is gone."))
        };
        let s = read()?;
        if good(&s) {
            return Ok(s.access);
        }
        let _turn = vault::Turn::take(self.home, "own.google")
            .await
            .map_err(other)?;
        let s = read()?;
        if good(&s) {
            return Ok(s.access);
        }
        let new = sign_in::renew(&self.client, &s)
            .await
            .map_err(|e| signed_out(&format!("The sign-in to Google has ended ({e}).")))?;
        vault::set_own(self.keys, NAME, &new).map_err(other)?;
        Ok(new.access)
    }

    async fn ask(&self, r: RequestBuilder) -> Result<Value, Trouble> {
        let send = |token: String| {
            let r = r.try_clone().map(|r| r.bearer_auth(token));
            async move {
                let r = r.ok_or_else(|| other("the request cannot be sent twice"))?;
                r.send().await.map_err(|e| {
                    let kind = if e.is_timeout() {
                        Kind::TimedOut
                    } else {
                        Kind::Network
                    };
                    let e = e.without_url();
                    Trouble::new(kind, NAME, format!("Google could not be reached: {e}"))
                })
            }
        };
        let token = self.token(None).await?;
        let mut got = send(token.clone()).await?;
        if got.status().as_u16() == 401 {
            got = send(self.token(Some(&token)).await?).await?;
        }
        let status = got.status().as_u16();
        let v: Value = got.json().await.unwrap_or_default();
        if (200..300).contains(&status) {
            return Ok(v);
        }
        Err(refusal(status, &v["error"]))
    }

    /// The newest mails that `search` finds, as one would type it in Gmail.
    /// With `since`, only those that came after it.
    pub async fn mail(
        &self,
        search: &str,
        since: Option<DateTime<Utc>>,
        most: usize,
    ) -> Result<Vec<Mail>, Trouble> {
        let mut q = match search.trim() {
            "" => "in:inbox".to_owned(),
            s => s.to_owned(),
        };
        if let Some(t) = since {
            q = format!("({q}) after:{}", t.timestamp());
        }
        let list = self
            .client
            .get(format!("{}/messages", self.places.mail))
            .query(&[("q", q.as_str()), ("maxResults", &most.to_string())]);
        let v = self.ask(list).await?;
        let ids: Vec<String> = v["messages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|m| m["id"].as_str())
            .filter(|i| plain(i))
            .map(str::to_owned)
            .collect();
        let mut all: Vec<Mail> = stream::iter(ids)
            .map(|id| async move { self.message(&id, "full").await.map(|v| mail_of(&v)) })
            .buffered(5)
            .try_collect()
            .await?;
        all.retain(|m| since.is_none_or(|t| m.at > t));
        Ok(all)
    }

    async fn message(&self, id: &str, format: &str) -> Result<Value, Trouble> {
        let r = self
            .client
            .get(format!("{}/messages/{id}", self.places.mail))
            .query(&[("format", format)]);
        self.ask(r).await
    }

    /// What is in the calendar from `from` on, in order. What was cancelled
    /// or declined is left out.
    pub async fn events(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
    ) -> Result<Vec<Event>, Trouble> {
        let t = |t: DateTime<Utc>| t.to_rfc3339_opts(SecondsFormat::Secs, true);
        let r = self
            .client
            .get(format!("{}/events", self.places.calendar))
            .query(&[
                ("timeMin", t(from).as_str()),
                ("timeMax", t(to).as_str()),
                ("singleEvents", "true"),
                ("orderBy", "startTime"),
                ("maxResults", "50"),
            ]);
        let v = self.ask(r).await?;
        let all = v["items"].as_array().into_iter().flatten();
        Ok(all.filter_map(event_of).collect())
    }

    /// Puts a draft into the user's Gmail, and says to whom. It is not sent.
    pub async fn draft(&self, d: &Draft) -> Result<String, Trouble> {
        if !self.drafts && std::env::var_os(TOKEN).is_none() {
            return Err(Trouble::new(
                Kind::MissingScope,
                NAME,
                "You did not allow drafts when you signed in.",
            )
            .fix("Sign in to Google again with drafts allowed."));
        }
        let mut thread = None;
        let (mut to, mut subject) = (d.to.trim().to_owned(), d.subject.trim().to_owned());
        let mut heads = String::new();
        if let Some(id) = &d.reply {
            if !plain(id) {
                return Err(other(format!("{id:?} is no mail's id")));
            }
            let v = self.message(id, "metadata").await?;
            let head = |n: &str| header(&v, n);
            if to.is_empty() {
                let back = Some(head("Reply-To")).filter(|r| !r.is_empty());
                to = address(&back.unwrap_or_else(|| head("From"))).to_owned();
            }
            // Gmail puts it into the conversation only under the same subject.
            let was = head("Subject");
            subject = if was.to_ascii_lowercase().starts_with("re:") {
                was
            } else {
                format!("Re: {was}")
            };
            let its = one_line(&head("Message-ID"));
            if !its.is_empty() {
                let before = one_line(&head("References"));
                heads = format!(
                    "In-Reply-To: {its}\r\nReferences: {}\r\n",
                    format!("{before} {its}").trim()
                );
            }
            thread = v["threadId"].as_str().map(str::to_owned);
        }
        let to = addresses(&to).map_err(other)?;
        let mut message = json!({
            "raw": URL_SAFE.encode(written(&to, &subject, &heads, &d.text)),
        });
        if let Some(t) = thread {
            message["threadId"] = json!(t);
        }
        let r = self
            .client
            .post(format!("{}/drafts", self.places.mail))
            .json(&json!({ "message": message }));
        self.ask(r).await?;
        Ok(to)
    }
}

/// An id goes into an address.
fn plain(id: &str) -> bool {
    (1..=100).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn refusal(status: u16, e: &Value) -> Trouble {
    let said = cut(e["message"].as_str().unwrap_or("no reason given"), 300);
    let reasons: Vec<&str> = e["errors"]
        .as_array()
        .into_iter()
        .flatten()
        .chain(e["details"].as_array().into_iter().flatten())
        .filter_map(|x| x["reason"].as_str())
        .collect();
    let is = |all: &[&str]| reasons.iter().any(|r| all.contains(r));
    if status == 401 {
        return signed_out("Google refused the sign-in.");
    }
    if is(&["accessNotConfigured", "SERVICE_DISABLED"]) {
        return other(format!("Your app at Google cannot use this yet: {said}")).fix(
            "Switch on the Gmail API and the Google Calendar API in your Google Cloud project.",
        );
    }
    let slower = [
        "rateLimitExceeded",
        "userRateLimitExceeded",
        "RATE_LIMIT_EXCEEDED",
    ];
    if status == 429 || is(&slower) {
        return Trouble::new(
            Kind::RateLimited,
            NAME,
            "Too many requests; Google asks for a pause.",
        );
    }
    match status {
        403 => Trouble::new(
            Kind::MissingScope,
            NAME,
            format!("Google does not allow this: {said}"),
        )
        .fix("Sign in to Google again and leave every box ticked."),
        404 => Trouble::new(Kind::NotFound, NAME, "Google does not find it."),
        n => other(format!("Google answered {n}: {said}")),
    }
}

fn header(v: &Value, name: &str) -> String {
    v["payload"]["headers"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|h| {
            h["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
        .and_then(|h| h["value"].as_str())
        .unwrap_or_default()
        .to_owned()
}

fn mail_of(v: &Value) -> Mail {
    let (mut plain, mut html) = (String::new(), String::new());
    parts(&v["payload"], &mut plain, &mut html);
    let mut text = if plain.trim().is_empty() {
        words_of(&html)
    } else {
        plain
    };
    if text.trim().is_empty() {
        text = words_of(v["snippet"].as_str().unwrap_or_default());
    }
    let ms = v["internalDate"].as_str().and_then(|t| t.parse().ok());
    Mail {
        id: v["id"].as_str().unwrap_or_default().to_owned(),
        at: ms
            .and_then(DateTime::from_timestamp_millis)
            .unwrap_or_default(),
        from: header(v, "From"),
        to: header(v, "To"),
        subject: header(v, "Subject"),
        text: text.trim().replace("\r\n", "\n"),
    }
}

/// The text of a mail and of the mails in it. Files are passed over.
fn parts(p: &Value, plain: &mut String, html: &mut String) {
    let to = match p["mimeType"].as_str() {
        _ if p["filename"].as_str().is_some_and(|f| !f.is_empty()) => None,
        Some("text/plain") => Some(&mut *plain),
        Some("text/html") => Some(&mut *html),
        _ => None,
    };
    if let (Some(to), Some(data)) = (to, p["body"]["data"].as_str())
        && let Ok(b) = URL_SAFE_NO_PAD.decode(data.trim_end_matches('='))
    {
        to.push_str(&String::from_utf8_lossy(&b));
        to.push('\n');
    }
    for x in p["parts"].as_array().into_iter().flatten() {
        parts(x, plain, html);
    }
}

/// The words of a page, without what is not shown.
fn words_of(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let low = |n: usize| rest.get(..n).map(str::to_ascii_lowercase);
        let hidden = [
            ("<style", "</style"),
            ("<script", "</script"),
            ("<!--", "--"),
        ]
        .into_iter()
        .find(|(open, _)| low(open.len()).as_deref() == Some(open));
        if let Some((open, close)) = hidden {
            // Lower case may be longer or shorter in other alphabets.
            let end = rest.as_bytes()[open.len()..]
                .windows(close.len())
                .position(|w| w.eq_ignore_ascii_case(close.as_bytes()));
            rest = end.map_or("", |e| &rest[open.len() + e..]);
        }
        let ends_line = ["<br", "<p", "</p", "<div", "</div", "<tr", "<li", "<h"]
            .iter()
            .any(|t| {
                rest.get(..t.len())
                    .is_some_and(|s| s.eq_ignore_ascii_case(t))
            });
        out.push(if ends_line { '\n' } else { ' ' });
        rest = rest.find('>').map_or("", |e| &rest[e + 1..]);
    }
    out.push_str(rest);
    for (name, c) in [
        ("&nbsp;", " "),
        ("&lt;", "<"),
        ("&gt;", ">"),
        ("&quot;", "\""),
        ("&#39;", "'"),
        ("&amp;", "&"),
    ] {
        out = out.replace(name, c);
    }
    let lines: Vec<String> = out
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect();
    lines.join("\n")
}

fn event_of(v: &Value) -> Option<Event> {
    let people = || v["attendees"].as_array().into_iter().flatten();
    let declined = people().any(|a| a["self"] == true && a["responseStatus"] == "declined");
    if v["status"] == "cancelled" || declined {
        return None;
    }
    let text = |x: &Value| x.as_str().unwrap_or_default().to_owned();
    let time = |k: &str| v[k]["dateTime"].as_str().or_else(|| v[k]["date"].as_str());
    Some(Event {
        id: text(&v["id"]),
        start: v["start"]["dateTime"]
            .as_str()
            .and_then(|t| DateTime::parse_from_rfc3339(t).ok())
            .map(|t| t.with_timezone(&Utc)),
        from: time("start")?.to_owned(),
        to: time("end").unwrap_or_default().to_owned(),
        title: text(&v["summary"]),
        place: text(&v["location"]),
        about: words_of(&text(&v["description"])),
        with: people()
            .filter(|a| a["self"] != true)
            .filter_map(|a| a["displayName"].as_str().or_else(|| a["email"].as_str()))
            .take(20)
            .map(str::to_owned)
            .collect(),
    })
}

/// Mails as a bot reads them.
pub fn mail_text(all: &[Mail]) -> String {
    if all.is_empty() {
        return "No mail.".into();
    }
    let one = |m: &Mail| {
        format!(
            "Mail {}\nDate: {}\nFrom: {}\nTo: {}\nSubject: {}\n\n{}",
            m.id,
            m.at.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M %:z"),
            one_line(&m.from),
            cut(&one_line(&m.to), 300),
            one_line(&m.subject),
            cut(&m.text, BODY)
        )
    };
    all.iter().map(one).collect::<Vec<_>>().join("\n\n---\n\n")
}

/// Events as a bot reads them.
pub fn events_text(all: &[Event]) -> String {
    if all.is_empty() {
        return "Nothing in the calendar.".into();
    }
    let one = |e: &Event| {
        let mut t = format!("{} to {}: {}", e.from, e.to, one_line(&e.title));
        for (name, x) in [
            ("Where", one_line(&e.place)),
            ("With", e.with.join(", ")),
            ("About", cut(&e.about, 1000)),
        ] {
            if !x.is_empty() {
                t.push_str(&format!("\n  {name}: {x}"));
            }
        }
        t
    };
    all.iter().map(one).collect::<Vec<_>>().join("\n")
}

fn one_line(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `ann@example.com` of `Ann <ann@example.com>`.
fn address(s: &str) -> &str {
    match (s.rfind('<'), s.rfind('>')) {
        (Some(a), Some(b)) if a < b => &s[a + 1..b],
        _ => s.trim(),
    }
}

/// Checks whom a draft is to: nothing else may get into its head.
fn addresses(to: &str) -> Result<String, String> {
    let all: Vec<&str> = to.split(',').map(address).map(str::trim).collect();
    let fine = |a: &&str| {
        a.len() <= 254
            && a.split_once('@')
                .is_some_and(|(n, d)| !n.is_empty() && !d.is_empty() && !d.contains('@'))
            && a.bytes()
                .all(|b| b.is_ascii_graphic() && !b"<>()[]\\,;:\"".contains(&b))
    };
    if all.len() > 20 || !all.iter().all(fine) {
        return Err(format!("{:?} is not an address to write to", cut(to, 200)));
    }
    Ok(all.join(", "))
}

/// The draft as mail is written (RFC 5322).
fn written(to: &str, subject: &str, heads: &str, text: &str) -> String {
    let subject = one_line(&subject.replace(char::is_control, " "));
    let subject = if subject.is_ascii() {
        subject
    } else {
        // A word of the head holds at most 75 characters (RFC 2047).
        let mut words = vec![String::new()];
        for c in subject.chars() {
            if words.last().is_some_and(|w| w.len() + c.len_utf8() > 39) {
                words.push(String::new());
            }
            if let Some(w) = words.last_mut() {
                w.push(c);
            }
        }
        let word = |w: &String| format!("=?UTF-8?B?{}?=", STANDARD.encode(w));
        words.iter().map(word).collect::<Vec<_>>().join("\r\n ")
    };
    let text = text.replace("\r\n", "\n").replace('\n', "\r\n");
    let body = STANDARD.encode(text);
    let lines: Vec<&str> = body
        .as_bytes()
        .chunks(76)
        .filter_map(|c| std::str::from_utf8(c).ok())
        .collect();
    format!(
        "To: {to}\r\nSubject: {subject}\r\n{heads}MIME-Version: 1.0\r\n\
         Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: base64\r\n\r\n{}\r\n",
        lines.join("\r\n")
    )
}

/// How long a bot waits for its owner's mail or calendar.
pub const PATIENCE: Duration = Duration::from_secs(60);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_becomes_its_words() {
        let html = "<html><STYLE>p{color:red}</STYLE><!-- no --><p>Hi&nbsp;Ann,</p>\
                    <script>alert('<p>')</script><div>See <b>you</b> &lt;soon&gt;</div>İ<p";
        assert_eq!(words_of(html), "Hi Ann,\nSee you <soon>\nİ");
    }

    #[test]
    fn nothing_gets_into_the_head_of_a_draft() {
        assert_eq!(
            addresses("Ann <ann@example.com>, bob@example.com").as_deref(),
            Ok("ann@example.com, bob@example.com")
        );
        for bad in ["", "ann", "a@b\r\nBcc: c@d", "a b@c", "a@b@c", "@b", "a@"] {
            assert!(addresses(bad).is_err(), "{bad:?}");
        }
        let m = written("a@b", "Hi\r\nBcc: c@d", "", "one\ntwo");
        assert!(
            m.starts_with("To: a@b\r\nSubject: Hi Bcc: c@d\r\nMIME"),
            "{m}"
        );
        assert!(m.ends_with(&format!("\r\n\r\n{}\r\n", STANDARD.encode("one\r\ntwo"))));
        let long = "Grüße ".repeat(20);
        let m = written("a@b", &long, "", "");
        let head = m.split("MIME").next().expect("head");
        assert!(head.is_ascii() && head.lines().all(|l| l.len() < 80), "{m}");
    }

    #[test]
    fn events_that_do_not_count_are_left_out() {
        let e = |more: Value| {
            let mut v = json!({"id": "1", "summary": "Plan", "start": {"date": "2026-12-24"},
                               "end": {"date": "2026-12-25"}});
            for (k, x) in more.as_object().into_iter().flatten() {
                v[k] = x.clone();
            }
            event_of(&v)
        };
        assert_eq!(e(json!({})).expect("day").start, None);
        assert!(e(json!({"status": "cancelled"})).is_none());
        let me = json!({"attendees": [{"self": true, "responseStatus": "declined"}]});
        assert!(e(me).is_none());
        let t = json!({"start": {"dateTime": "2026-12-24T10:00:00+01:00"}});
        let at = e(t).expect("event").start.expect("time");
        assert_eq!(at.to_rfc3339(), "2026-12-24T09:00:00+00:00");
    }

    #[test]
    fn a_refusal_says_what_to_do() {
        let off = json!({"message": "Gmail API has not been used", "errors": [{"reason": "accessNotConfigured"}]});
        assert!(refusal(403, &off).fix.expect("fix").contains("Gmail API"));
        assert_eq!(refusal(403, &json!({})).kind, Kind::MissingScope);
        let fast = json!({"errors": [{"reason": "userRateLimitExceeded"}]});
        assert_eq!(refusal(403, &fast).kind, Kind::RateLimited);
        assert_eq!(refusal(401, &json!({})).kind, Kind::NotSignedIn);
    }
}
