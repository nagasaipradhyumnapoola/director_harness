//! `octopus chat`: the app's chats from a terminal, a script or another
//! agent (ADR-105): begin one, say something, wait, read, answer. It talks
//! to the Octopus that runs on this computer.

use std::io::Read;
use std::process::ExitCode;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand};
use octopus_core::notes;
use octopus_core::skill_assist::printable;
use serde_json::{Map, Value, json};

use crate::team_cmd::{ask, tell};

/// It waits for an answer of the user's, or of who called this.
const NEEDS_YOU: u8 = 3;
/// It still works.
const STILL: u8 = 4;

#[derive(Debug, Args)]
pub struct ChatArgs {
    #[command(subcommand)]
    command: ChatCommand,
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Debug, Args)]
struct Patience {
    /// The most seconds to wait.
    #[arg(long, default_value_t = 600)]
    timeout: u64,
}

#[derive(Debug, Subcommand)]
enum ChatCommand {
    /// The chats of this folder's project.
    List {
        /// Those of every project.
        #[arg(long)]
        all: bool,
    },
    /// Begins a chat with an agent, in the workspace this is run in or else
    /// in the project's folder: `octopus chat new claude "fix the login"`.
    New {
        /// Such as claude or codex; `octopus agents` lists them.
        agent: String,
        /// What it is to do; `-` reads it from the standard input.
        text: Vec<String>,
        /// In this workspace of the project.
        #[arg(long, conflicts_with = "new_workspace")]
        workspace: Option<String>,
        /// In a workspace of its own, where it is in nobody's way.
        #[arg(long)]
        new_workspace: bool,
        /// In a workspace of its own on this branch, which is there already.
        #[arg(long, conflicts_with = "workspace")]
        branch: Option<String>,
        /// Until it is done or needs an answer.
        #[arg(long)]
        wait: bool,
        #[command(flatten)]
        patience: Patience,
    },
    /// Says something. While the agent works, it waits for its turn.
    Say {
        /// Its id or the start of it, or its title.
        chat: String,
        /// `-` reads it from the standard input.
        #[arg(required = true)]
        text: Vec<String>,
        /// Before what waits, and instead of what it does.
        #[arg(long)]
        now: bool,
        #[arg(long)]
        wait: bool,
        #[command(flatten)]
        patience: Patience,
    },
    /// Waits until they are done or need an answer, and prints what each
    /// said. It returns 0 when all are done, 3 when one needs an answer and
    /// 4 when the time is over.
    Wait {
        #[arg(required = true)]
        chats: Vec<String>,
        #[command(flatten)]
        patience: Patience,
    },
    /// The newest of what was said.
    Read {
        chat: String,
        #[arg(long, default_value_t = 20)]
        last: usize,
    },
    /// Answers what it asks: with the number or name of an answer, with
    /// text, or with name=value for each field of a form.
    Reply {
        chat: String,
        answer: Vec<String>,
        /// Answer nothing.
        #[arg(long, conflicts_with = "answer")]
        decline: bool,
    },
    /// Ends what it does now. What waits stays.
    Stop { chat: String },
    Rename {
        chat: String,
        #[arg(required = true)]
        title: Vec<String>,
    },
    /// Ends the chat. The app lists it under what was closed.
    Close { chat: String },
}

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}

/// What an agent said may not move the cursor or the colours of who reads it.
fn show(s: &str) {
    println!("{}", printable(s, true));
}

/// What is to be said: the words, or the standard input for `-`.
fn words(v: &[String]) -> Result<String> {
    if v != ["-"] {
        return Ok(v.join(" "));
    }
    let mut s = String::new();
    std::io::stdin().read_to_string(&mut s)?;
    Ok(s)
}

/// The one chat `what` means: by its id, the start of that, or its title.
/// Those of the project this is run in come first.
fn find<'a>(all: &'a Value, what: &str) -> Result<&'a Value> {
    let here = text(&all["here"], "project");
    let chats = all["chats"].as_array().map_or(&[][..], Vec::as_slice);
    let by_id = |c: &&Value| what.len() >= 4 && text(c, "id").starts_with(what);
    let by_title = |c: &&Value| !what.is_empty() && text(c, "title").eq_ignore_ascii_case(what);
    let of_here = |c: &&Value| text(c, "project") == here;
    let mut found: Vec<&Value> = chats.iter().filter(by_id).collect();
    if found.is_empty() {
        found = chats.iter().filter(of_here).filter(by_title).collect();
    }
    if found.is_empty() {
        found = chats.iter().filter(by_title).collect();
    }
    match found[..] {
        [c] => Ok(c),
        [] => bail!("there is no chat {what}; `octopus chat list --all` lists them"),
        _ => {
            let ids: Vec<&str> = found.iter().map(|c| text(c, "id")).collect();
            bail!("{what} could be any of {}: say its id", ids.join(", "))
        }
    }
}

fn at(c: &Value) -> String {
    format!("/projects/{}/chats/{}", text(c, "project"), text(c, "id"))
}

async fn every() -> Result<Value> {
    let folder = std::env::current_dir().context("no folder")?;
    let q = [("folder", folder.to_string_lossy())];
    let q = reqwest::Url::parse_with_params("http://127.0.0.1/", q)?;
    let path = format!("/chats?{}", q.query().unwrap_or_default());
    let all = ask(&path, Duration::from_secs(30));
    Ok(serde_json::from_str(&all.await?)?)
}

async fn act(c: &Value, what: &Value) -> Result<Value> {
    Ok(serde_json::from_str(&tell(&at(c), what).await?)?)
}

/// Waits for each at the same time. In one request a minute, so that none is
/// held longer than what lies between lets it be.
async fn wait(chats: &[Value], most: u64) -> Result<Vec<Value>> {
    let mine = std::env::var(notes::CHAT).unwrap_or_default();
    if chats.iter().any(|c| text(c, "id") == mine) {
        bail!("this is the chat you are in: it would wait for itself");
    }
    let until = tokio::time::Instant::now() + Duration::from_secs(most);
    let one = |c: Value| async move {
        loop {
            let left = until.saturating_duration_since(tokio::time::Instant::now());
            let now = left.as_secs().min(60);
            let path = format!("{}/wait?timeout={now}", at(&c));
            let r = ask(&path, Duration::from_secs(now + 30)).await?;
            let v: Value = serde_json::from_str(&r)?;
            if text(&v, "state") != "working" || left.is_zero() {
                return Ok::<Value, anyhow::Error>(v);
            }
        }
    };
    futures_util::future::try_join_all(chats.iter().cloned().map(one)).await
}

/// What it asks, with the answers there are.
fn asked(c: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for a in c["asks"].as_array().into_iter().flatten() {
        out.push(format!("It asks: {}", text(a, "title")));
        for k in ["text", "command", "url"] {
            if !text(a, k).is_empty() {
                out.push(format!("  {}", text(a, k)));
            }
        }
        for (n, x) in (1..).zip(a["answers"].as_array().into_iter().flatten()) {
            out.push(format!("  {n}. {}", text(x, "name")));
        }
        for f in a["fields"].as_array().into_iter().flatten() {
            let choices = f["choices"].as_array().into_iter().flatten();
            let choices: Vec<&str> = choices.map(|x| text(x, "value")).collect();
            let of = if choices.is_empty() {
                text(f, "kind").to_owned()
            } else {
                choices.join(", ")
            };
            out.push(format!(
                "  {}: {} ({of})",
                text(f, "name"),
                text(f, "title")
            ));
        }
    }
    if out.is_empty() && text(c, "state") == "needs_you" {
        let why = text(c, "problem");
        let stopped = "It stopped, and messages wait. Say something to go on.";
        out.push(if why.is_empty() { stopped } else { why }.to_owned());
    }
    out
}

/// Prints how each stands, and says it with the exit code.
fn ended(all: &[Value], as_json: bool) -> Result<ExitCode> {
    if as_json {
        println!("{}", serde_json::to_string_pretty(all)?);
    } else {
        for v in all {
            if all.len() > 1 {
                show(&format!("== {} {}", text(v, "id"), called(v)));
            }
            if !text(v, "answer").is_empty() {
                show(text(v, "answer"));
            }
            for l in asked(v) {
                show(&l);
            }
            if text(v, "state") == "working" {
                eprintln!("It still works.");
            }
        }
    }
    let is = |s: &str| all.iter().any(|v| text(v, "state") == s);
    Ok(if is("needs_you") {
        ExitCode::from(NEEDS_YOU)
    } else if is("working") {
        ExitCode::from(STILL)
    } else {
        ExitCode::SUCCESS
    })
}

fn called(c: &Value) -> String {
    match c["title"].as_str() {
        Some(t) => format!("{}: {t}", text(c, "name")),
        None => text(c, "name").to_owned(),
    }
}

/// What the agent is told for an answer in words.
fn answer(ask: &Value, said: &[String], decline: bool, by_agent: bool) -> Result<Value> {
    if decline {
        return Ok(json!("decline"));
    }
    let whole = said.join(" ");
    if let Some(all) = ask["answers"].as_array().filter(|a| !a.is_empty()) {
        let nth = whole.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
        let named = |x: &&Value| {
            text(x, "id") == whole || text(x, "name").eq_ignore_ascii_case(whole.trim())
        };
        let x = nth
            .and_then(|n| all.get(n))
            .or_else(|| all.iter().find(named));
        let x = x.with_context(|| {
            let names: Vec<&str> = all.iter().map(|x| text(x, "name")).collect();
            format!("it takes one of: {}", names.join(", "))
        })?;
        if by_agent && text(x, "kind").starts_with("allow") {
            bail!("only the user may allow that: it waits for them in the app");
        }
        return Ok(json!({"pick": x["id"]}));
    }
    let fields = ask["fields"].as_array().map_or(&[][..], Vec::as_slice);
    let mut out = Map::new();
    let known = |k: &str| fields.iter().find(|f| text(f, "name") == k);
    let pairs: Vec<_> = said.iter().filter_map(|s| s.split_once('=')).collect();
    if !pairs.is_empty()
        && pairs.len() == said.len()
        && pairs.iter().all(|(k, _)| known(k).is_some())
    {
        for (k, v) in pairs {
            let f = known(k).context("no such field")?;
            out.insert(k.to_owned(), value(f, v)?);
        }
    } else if let [f] = fields {
        out.insert(text(f, "name").to_owned(), value(f, &whole)?);
    } else if !fields.is_empty() {
        let names: Vec<&str> = fields.iter().map(|f| text(f, "name")).collect();
        bail!(
            "it has several fields; say name=value for: {}",
            names.join(", ")
        );
    }
    Ok(json!({ "fill": out }))
}

fn value(field: &Value, said: &str) -> Result<Value> {
    let choices = field["choices"].as_array().map_or(&[][..], Vec::as_slice);
    let one = |s: &str| {
        let s = s.trim();
        if choices.is_empty() {
            return Ok(json!(s));
        }
        let is = |x: &&Value| text(x, "value") == s || text(x, "name").eq_ignore_ascii_case(s);
        let x = choices.iter().find(is);
        let x = x.with_context(|| format!("{} is not one of its choices", s))?;
        Ok::<Value, anyhow::Error>(x["value"].clone())
    };
    Ok(match text(field, "kind") {
        "many" => said.split(',').map(one).collect::<Result<Vec<_>>>()?.into(),
        "one" => one(said)?,
        "boolean" => match said.trim().to_ascii_lowercase().as_str() {
            "yes" | "true" | "on" | "y" => json!(true),
            "no" | "false" | "off" | "n" => json!(false),
            _ => bail!("{} is yes or no", text(field, "name")),
        },
        "integer" => json!(
            said.trim()
                .parse::<i64>()
                .context("it takes a whole number")?
        ),
        "number" => json!(said.trim().parse::<f64>().context("it takes a number")?),
        _ => json!(said),
    })
}

/// One entry of what was said, for a person.
fn entry(e: &Value) -> Option<String> {
    Some(match text(e, "kind") {
        "user" => format!("> {}", text(e, "text").replace('\n', "\n> ")),
        "agent" => text(e, "text").to_owned(),
        "tool" => format!("[{}] {}", text(e, "status"), text(e, "title")),
        "notice" => format!("({})", text(e, "text")),
        "asked" => format!("[asked] {}: {}", text(e, "title"), text(e, "answer")),
        _ => return None,
    })
}

pub async fn run(args: ChatArgs) -> Result<ExitCode> {
    let as_json = args.json;
    let all = every().await?;
    let done = |v: &Value, said: &str| -> Result<ExitCode> {
        if as_json {
            println!("{}", serde_json::to_string_pretty(v)?);
        } else {
            show(said);
        }
        Ok(ExitCode::SUCCESS)
    };
    match args.command {
        ChatCommand::List { all: every } => {
            let here = all["here"]["project"].as_str();
            if here.is_none() && !every {
                bail!("this folder is in no project of Octopus; --all lists the chats of all");
            }
            let mut chats = all["chats"].as_array().cloned().unwrap_or_default();
            chats.retain(|c| every || c["project"].as_str() == here);
            if as_json {
                println!("{}", serde_json::to_string_pretty(&chats)?);
                return Ok(ExitCode::SUCCESS);
            }
            if chats.is_empty() {
                println!("There is no chat.");
            }
            for c in &chats {
                let of = [every.then(|| text(c, "project_name")), c["place"].as_str()];
                let of: Vec<&str> = of.into_iter().flatten().collect();
                let state = text(c, "state").replace('_', " ");
                show(&format!(
                    "{}  {state:<9}  {}{}",
                    text(c, "id"),
                    called(c),
                    if of.is_empty() {
                        String::new()
                    } else {
                        format!("  ({})", of.join(", "))
                    }
                ));
            }
            Ok(ExitCode::SUCCESS)
        }
        ChatCommand::New {
            agent,
            text: said,
            workspace,
            new_workspace,
            branch,
            wait: waits,
            patience,
        } => {
            let new_workspace = new_workspace || branch.is_some();
            let here = all["here"]["project"]
                .as_str()
                .context("this folder is in no project of Octopus: open it in the app first")?;
            let place = (!new_workspace).then(|| all["here"]["place"].as_str());
            let place = workspace.as_deref().or(place.flatten());
            let said = words(&said)?;
            if waits && said.trim().is_empty() {
                bail!("there is nothing to wait for: say what it is to do");
            }
            let b = json!({"agent": agent, "workspace": place, "new_workspace": new_workspace,
                "branch": branch, "prompt": (!said.trim().is_empty()).then_some(said)});
            let v = tell(&format!("/projects/{here}/chats"), &b).await?;
            let mut v: Value = serde_json::from_str(&v)?;
            v["project"] = json!(here);
            if waits {
                eprintln!("{}", text(&v, "id"));
                return ended(&wait(&[v], patience.timeout).await?, as_json);
            }
            let id = text(&v, "id").to_owned();
            done(&v, &id)
        }
        ChatCommand::Say {
            chat,
            text: said,
            now,
            wait: waits,
            patience,
        } => {
            let c = find(&all, &chat)?.clone();
            let b = json!({"act": "say", "text": words(&said)?, "now": now});
            let v = act(&c, &b).await?;
            if waits {
                return ended(&wait(&[c], patience.timeout).await?, as_json);
            }
            done(&v, "Said.")
        }
        ChatCommand::Wait { chats, patience } => {
            let chats: Vec<Value> = chats
                .iter()
                .map(|c| find(&all, c).cloned())
                .collect::<Result<_>>()?;
            ended(&wait(&chats, patience.timeout).await?, as_json)
        }
        ChatCommand::Read { chat, last } => {
            let c = find(&all, &chat)?;
            let path = format!("{}?last={last}", at(c));
            let v = ask(&path, Duration::from_secs(30)).await?;
            let v: Value = serde_json::from_str(&v)?;
            if as_json {
                println!("{}", serde_json::to_string_pretty(&v)?);
                return Ok(ExitCode::SUCCESS);
            }
            for e in v["entries"].as_array().into_iter().flatten() {
                if let Some(s) = entry(e) {
                    show(&format!("{s}\n"));
                }
            }
            for l in asked(&v) {
                show(&l);
            }
            Ok(ExitCode::SUCCESS)
        }
        ChatCommand::Reply {
            chat,
            answer: said,
            decline,
        } => {
            let c = find(&all, &chat)?;
            let q = c["asks"].get(0).context("it asks nothing")?;
            let set = |k: &str| std::env::var_os(k).is_some();
            let by_agent = set(notes::CHAT) || set(notes::AGENT);
            let b = json!({"act": "reply", "ask": q["id"],
                "reply": answer(q, &said, decline, by_agent)?});
            done(&act(c, &b).await?, "Answered.")
        }
        ChatCommand::Stop { chat } => {
            let c = find(&all, &chat)?;
            done(&act(c, &json!({"act": "stop"})).await?, "Stopped.")
        }
        ChatCommand::Rename { chat, title } => {
            let c = find(&all, &chat)?;
            let b = json!({"act": "rename", "title": title.join(" ")});
            done(&act(c, &b).await?, "Renamed.")
        }
        ChatCommand::Close { chat } => {
            let c = find(&all, &chat)?;
            done(&act(c, &json!({"act": "close"})).await?, "Closed.")
        }
    }
}

/// `octopus notify`: a word to the user, as a notification and in the inbox.
pub async fn notify(title: &str, body: Option<&str>, needs_you: bool) -> Result<()> {
    let var = |k: &str| std::env::var(k).ok();
    let folder = std::env::current_dir().context("no folder")?;
    let b = json!({"folder": folder, "title": title, "body": body.unwrap_or_default(),
        "needs_you": needs_you, "chat": var(notes::CHAT), "terminal": var(notes::TERMINAL)});
    tell("/notify", &b).await?;
    Ok(())
}

/// `octopus events`: a line each time an agent of any project begins, is
/// done or needs the user, until it is ended.
pub async fn events(as_json: bool) -> Result<()> {
    let key = |c: &Value| format!("{}:{}", c["kind"], c["id"]);
    let mut before: Option<Map<String, Value>> = None;
    loop {
        let all = ask("/agents/now", Duration::from_secs(30)).await?;
        let all: Vec<Value> = serde_json::from_str(&all)?;
        let now: Map<String, Value> = all.into_iter().map(|c| (key(&c), c)).collect();
        for (k, c) in now.iter().filter(|_| before.is_some()) {
            let was = before.as_ref().and_then(|b| b.get(k));
            if was.is_some_and(|w| w["state"] == c["state"]) {
                continue;
            }
            tell_one(c, was.map_or(&Value::Null, |w| &w["state"]), as_json);
        }
        for (k, c) in before.iter().flatten() {
            if !now.contains_key(k) {
                let mut gone = c.clone();
                gone["state"] = json!("gone");
                tell_one(&gone, &c["state"], as_json);
            }
        }
        before = Some(now);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

fn tell_one(c: &Value, was: &Value, as_json: bool) {
    if as_json {
        let mut c = c.clone();
        c["was"] = was.clone();
        println!("{c}");
        return;
    }
    let state = text(c, "state").replace('_', " ");
    let l = format!(
        "{state:<9}  {}  {}: {}",
        text(c, "id"),
        text(c, "project_name"),
        text(c, "name")
    );
    let detail = text(c, "detail");
    let l = if detail.is_empty() {
        l
    } else {
        format!("{l} ({detail})")
    };
    println!("{}", printable(&l, false));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(s: &str) -> Vec<String> {
        s.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn a_chat_is_found_by_its_id_or_title() {
        let all = json!({"here": {"project": "p"}, "chats": [
            {"id": "abcd1", "project": "p", "title": "Tax"},
            {"id": "abcd2", "project": "q", "title": "Tax"},
            {"id": "ffff3", "project": "q", "title": "Login"},
            {"id": "ffff4", "project": "p"}]});
        let id = |what: &str| find(&all, what).map(|c| text(c, "id").to_owned());
        assert_eq!(id("abcd2").expect("whole"), "abcd2");
        assert_eq!(id("tax").expect("of here"), "abcd1");
        assert_eq!(id("login").expect("of another"), "ffff3");
        assert!(id("abcd").expect_err("two").to_string().contains("abcd2"));
        for no in ["ff", "", "nothing"] {
            assert!(id(no).is_err(), "{no}");
        }
    }

    #[test]
    fn an_answer_is_what_was_offered() {
        let q = json!({"answers": [
            {"id": "y", "name": "Allow", "kind": "allow_once"},
            {"id": "n", "name": "Reject", "kind": "reject_once"}]});
        for a in ["1", "allow", "y"] {
            let v = answer(&q, &said(a), false, false).expect("answer");
            assert_eq!(v, json!({"pick": "y"}));
        }
        assert!(answer(&q, &said("maybe"), false, false).is_err());
        assert!(answer(&q, &said("0"), false, false).is_err());
        // An agent may refuse for another, and not allow.
        assert!(answer(&q, &said("1"), false, true).is_err());
        assert!(answer(&q, &said("2"), false, true).is_ok());

        let q = json!({"fields": [
            {"name": "db", "kind": "one", "choices": [{"value": "pg", "name": "Postgres"}]},
            {"name": "tests", "kind": "boolean", "choices": []}]});
        let v = answer(&q, &said("db=postgres tests=yes"), false, true).expect("form");
        assert_eq!(v, json!({"fill": {"db": "pg", "tests": true}}));
        assert!(answer(&q, &said("postgres"), false, true).is_err());
        assert!(answer(&q, &said("db=oracle"), false, true).is_err());

        let q = json!({"fields": [{"name": "why", "kind": "text", "choices": []}]});
        let v = answer(&q, &said("since a=b"), false, true).expect("text");
        assert_eq!(v, json!({"fill": {"why": "since a=b"}}));
        let no = answer(&q, &[], true, true).expect("decline");
        assert_eq!(no, json!("decline"));
    }
}
