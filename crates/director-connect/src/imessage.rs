//! Messages on a Mac, for bots (ADR-098).
//!
//! What came in is read from the database of Messages, with the `sqlite3` of
//! the Mac and without the right to change anything. An answer is given to
//! Messages itself, by `osascript`. Both ask the user for their rights the
//! first time, and Director cannot give them to itself.

use std::path::Path;
use std::time::Duration;

use serde::Deserialize;

use crate::program::{Ran, Which, run};
use crate::trouble::{Kind, Trouble};
use crate::{Programs, cut};

const MESSAGES: &str = "imessage";
const LIMIT: Duration = Duration::from_secs(30);

pub(crate) struct Said {
    pub row: i64,
    pub id: String,
    pub who: String,
    pub text: String,
    /// The chat as Messages names it, and whom it is with.
    pub chat: String,
    pub with: String,
    pub answers: Option<String>,
}

/// Whether this computer can do it at all.
pub(crate) fn there(p: &Programs) -> Result<(), Trouble> {
    if p.osascript.is_some() && p.sqlite3.is_some() {
        return Ok(());
    }
    Err(Trouble::other(
        MESSAGES,
        "Messages can only be used on a Mac.",
    ))
}

async fn ask(p: &Programs, repo: &Path, sql: &str) -> Result<Vec<u8>, Trouble> {
    let home = std::env::home_dir().unwrap_or_default();
    let db = home.join("Library/Messages/chat.db");
    let db = db.to_string_lossy();
    let args = ["-readonly", "-json", &db, sql];
    let r = run(p, Which::Sqlite3, repo, &args, None, LIMIT).await?;
    if r.ok {
        return Ok(r.stdout);
    }
    let why = r.stderr.to_lowercase();
    let locked = ["authorization denied", "unable to open", "not permitted"];
    if locked.iter().any(|w| why.contains(w)) {
        return Err(Trouble::new(
            Kind::MissingScope,
            MESSAGES,
            "macOS does not let Director read Messages.",
        )
        .fix(
            "Give Director Full Disk Access in System Settings, Privacy & Security, and start it \
             again.",
        ));
    }
    Err(said_no(&r))
}

fn said_no(r: &Ran) -> Trouble {
    Trouble::other(MESSAGES, cut(r.stderr.trim(), 300))
}

fn odd() -> Trouble {
    Trouble::other(
        MESSAGES,
        "Messages keeps its database in a way Director does not know.",
    )
}

/// The last message there is.
pub(crate) async fn last(p: &Programs, repo: &Path) -> Result<i64, Trouble> {
    #[derive(Deserialize)]
    struct Row {
        n: Option<i64>,
    }
    let out = ask(p, repo, "select max(ROWID) as n from message").await?;
    let rows: Vec<Row> = serde_json::from_slice(&out).map_err(|_| odd())?;
    Ok(rows.first().and_then(|r| r.n).unwrap_or(0))
}

#[derive(Deserialize)]
struct Row {
    n: i64,
    guid: String,
    text: Option<String>,
    body: Option<String>,
    who: String,
    chat: String,
    #[serde(rename = "with")]
    with_whom: Option<String>,
    root: Option<String>,
}

/// What others wrote after `from`, oldest first.
pub(crate) async fn since(p: &Programs, repo: &Path, from: i64) -> Result<Vec<Said>, Trouble> {
    // Reactions are messages about a message.
    let sql = format!(
        "select m.ROWID as n, m.guid as guid, m.text as text, hex(m.attributedBody) as body, \
         h.id as who, c.guid as chat, c.chat_identifier as \"with\", \
         m.thread_originator_guid as root \
         from message m join handle h on h.ROWID = m.handle_id \
         join chat_message_join j on j.message_id = m.ROWID join chat c on c.ROWID = j.chat_id \
         where m.ROWID > {from} and m.is_from_me = 0 \
         and coalesce(m.associated_message_type, 0) = 0 order by m.ROWID limit 200"
    );
    let out = ask(p, repo, &sql).await?;
    // Without a row it prints nothing at all.
    if out.iter().all(u8::is_ascii_whitespace) {
        return Ok(Vec::new());
    }
    let rows: Vec<Row> = serde_json::from_slice(&out).map_err(|_| odd())?;
    let one = |r: Row| {
        let text = r
            .text
            .filter(|t| !t.is_empty())
            .or_else(|| words(&unhex(&r.body?)?))?;
        // Stands for a picture or a file.
        let text = text.replace('\u{fffc}', "").trim().to_owned();
        Some(Said {
            row: r.n,
            id: r.guid,
            who: r.who,
            with: r.with_whom.unwrap_or_default(),
            chat: r.chat,
            answers: r.root.filter(|x| !x.is_empty()),
            text,
        })
        .filter(|s| !s.text.is_empty())
    };
    Ok(rows.into_iter().filter_map(one).collect())
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

/// The words in the form newer systems keep them in: after the name of the
/// class come the sign `+`, their length, and they.
fn words(body: &[u8]) -> Option<String> {
    const CLASS: &[u8] = b"NSString";
    let at = body.windows(CLASS.len()).position(|w| w == CLASS)? + CLASS.len();
    let rest = &body[at..];
    // A few bytes about the class are in between.
    let plus = rest.iter().take(12).position(|b| *b == b'+')?;
    let rest = &rest[plus + 1..];
    let (len, rest) = match *rest.first()? {
        0x81 => (
            usize::from(u16::from_le_bytes([*rest.get(1)?, *rest.get(2)?])),
            rest.get(3..)?,
        ),
        0x82 => {
            let n = [*rest.get(1)?, *rest.get(2)?, *rest.get(3)?, *rest.get(4)?];
            (u32::from_le_bytes(n) as usize, rest.get(5..)?)
        }
        n => (usize::from(n), rest.get(1..)?),
    };
    String::from_utf8(rest.get(..len)?.to_vec()).ok()
}

async fn tell(p: &Programs, repo: &Path, what: &str, args: [&str; 2]) -> Result<(), Trouble> {
    // What is said and to whom are given beside the script, never in it.
    let script = [
        "-e",
        "on run argv",
        "-e",
        what,
        "-e",
        "end run",
        args[0],
        args[1],
    ];
    let r = run(p, Which::Osascript, repo, &script, None, LIMIT).await?;
    if r.ok {
        return Ok(());
    }
    if r.stderr.contains("-1743") {
        return Err(Trouble::new(
            Kind::MissingScope,
            MESSAGES,
            "macOS does not let Director use Messages.",
        )
        .fix("Allow it in System Settings, Privacy & Security, Automation."));
    }
    Err(said_no(&r))
}

pub(crate) async fn say(p: &Programs, repo: &Path, chat: &str, text: &str) -> Result<(), Trouble> {
    let what = "tell application \"Messages\" to send (item 2 of argv) to chat id (item 1 of argv)";
    tell(p, repo, what, [chat, text]).await
}

pub(crate) async fn hand(
    p: &Programs,
    repo: &Path,
    chat: &str,
    file: &Path,
) -> Result<(), Trouble> {
    let what = "tell application \"Messages\" to send (POSIX file (item 2 of argv)) to chat id \
                (item 1 of argv)";
    tell(p, repo, what, [chat, &file.to_string_lossy()]).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_found_in_the_form_of_newer_systems() {
        let body = |len: &[u8], text: &str| {
            let mut b = b"\x04\x0bstreamtyped\x81\xe8\x03\x84\x01@NSObject\0\x85\x92\x84\x84\x84\x08NSString\x01\x94\x84\x01+".to_vec();
            b.extend(len);
            b.extend(text.as_bytes());
            b.extend(b"\x86\x84\x02iI");
            b
        };
        assert_eq!(words(&body(&[5], "hello")).as_deref(), Some("hello"));
        let long = "é".repeat(150);
        let got = words(&body(&[0x81, 0x2c, 0x01], &long));
        assert_eq!(got.as_deref(), Some(long.as_str()));
        assert_eq!(words(&body(&[200], "short")), None);
        assert_eq!(words(b"nothing"), None);
        assert_eq!(unhex("4869").as_deref(), Some(&b"Hi"[..]));
        assert_eq!(unhex("4"), None);
    }
}
