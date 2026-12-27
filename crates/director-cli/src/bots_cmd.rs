//! `director bots`: named helpers that work through what they are asked
//! (ADR-052). This only writes the requests down; Director's service or the
//! app does the work, so it goes on when the terminal is closed.

use std::io::IsTerminal as _;
use std::path::PathBuf;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Args, Subcommand};
use director_connect::Programs;
use director_connect::channels::{self, Line};
use director_core::bots::{
    self, Asker, Bot, Channel, GoogleUse, Item, Member, Paper, Request, Room, Service, State,
};
use director_core::{bot_kit, home};
use director_providers::keys::default_store;
use serde_json::{Value, json};

/// Text here may come from other people: control characters are
/// neutralised before they reach the terminal.
macro_rules! say {
    ($($t:tt)*) => {
        println!("{}", director_core::skill_assist::printable(&format!($($t)*), true))
    };
}

#[derive(Debug, Args)]
pub struct BotsArgs {
    #[command(subcommand)]
    command: BotsCommand,
    /// The project's folder.
    #[arg(long, global = true, default_value = ".")]
    repo: PathBuf,
    #[arg(long, global = true)]
    json: bool,
}

#[derive(Debug, Subcommand)]
enum BotsCommand {
    /// The ready-made bots.
    Templates,
    /// Makes a bot, or changes one: what you do not name stays as it is.
    Add(Box<AddArgs>),
    List,
    /// A bot, its instructions, memory and latest work.
    Show {
        name: String,
    },
    /// Removes a bot with its memory and schedules. Its workspace stays.
    Remove {
        name: String,
    },
    /// Asks a bot for something.
    Ask {
        name: String,
        text: String,
        /// In one of your other chats with it, by id; see `chats`.
        #[arg(long)]
        chat: Option<String>,
    },
    /// Your chats with a bot besides the first, or makes one, renames it,
    /// closes it or opens it again.
    Chats {
        name: String,
        #[command(subcommand)]
        what: Option<ChatsCommand>,
    },
    /// Changes who a bot works with: its model, or its agent and what that
    /// is told.
    Set {
        name: String,
        #[command(flatten)]
        who: Who,
        /// Passed to the agent's own model flag; `default` for its usual one.
        #[arg(long)]
        agent_model: Option<String>,
        /// How long the agent thinks, e.g. `low` or `high`; `default` for
        /// its usual effort.
        #[arg(long)]
        effort: Option<String>,
    },
    /// Puts a bot in a folder of the list, or takes it out of its own.
    Folder {
        name: String,
        folder: Option<String>,
    },
    /// Copies the files that go with an answer to a folder, to look at them.
    Files {
        name: String,
        item: String,
        to: PathBuf,
    },
    /// Answers a bot's question, without letting it change files.
    Reply {
        name: String,
        item: String,
        text: String,
    },
    /// Says yes to what a bot wants to do: it may change files for this item,
    /// in its own workspace.
    Approve {
        name: String,
        item: String,
        #[arg(default_value = "")]
        text: String,
    },
    /// Lets an answer go to who asked, after you read it. An agent program
    /// can read files outside the project, so its answers to others wait.
    Send {
        name: String,
        item: String,
    },
    Cancel {
        name: String,
        item: String,
    },
    /// Keeps what a bot proposed to remember, or with --no forgets it.
    Remember {
        name: String,
        item: String,
        #[arg(long)]
        no: bool,
    },
    /// Lets someone on a connected service ask it, as `telegram:123456`, or
    /// all with a role on Discord, as `discord:role/123456`.
    Allow {
        name: String,
        who: String,
    },
    /// Takes someone off the list and stops what they asked for.
    Deny {
        name: String,
        who: String,
    },
    /// Lets a bot be asked from telegram, slack, discord, lark, imessage,
    /// github or linear. On GitHub and Linear a comment that starts with
    /// /its-name asks it. Messages needs a Mac.
    Connect {
        name: String,
        service: String,
        /// The channels to listen in, by id (repeatable). For Linear a
        /// team's key, for Telegram a chat's id; both may be left out. For
        /// Messages the number or address of who writes.
        #[arg(long = "chat")]
        chats: Vec<String>,
        /// Another address than the service's own.
        #[arg(long)]
        url: Option<String>,
    },
    Disconnect {
        name: String,
        service: String,
    },
    Pause {
        name: String,
    },
    Resume {
        name: String,
    },
    /// Prints a bot's instructions, or replaces them from a file.
    Soul {
        name: String,
        #[arg(long)]
        set: Option<PathBuf>,
    },
    /// Prints what a bot remembers, or replaces it from a file.
    Memory {
        name: String,
        #[arg(long)]
        set: Option<PathBuf>,
    },
    /// Makes a bot of a Hermes or OpenClaw folder, or any with a SOUL.md.
    /// Logins are never read, and its schedules arrive paused.
    Import {
        name: String,
        #[arg(long)]
        from: PathBuf,
        /// Only say what there is.
        #[arg(long)]
        look: bool,
        #[command(flatten)]
        who: Who,
    },
    /// The rooms, or sets the bots of one: `director bots room ops scout
    /// fixer`. Bots in a room may hand each other work.
    Room {
        name: Option<String>,
        /// Bots of this project; none removes them from the room.
        members: Vec<String>,
    },
}

#[derive(Debug, Args)]
struct Who {
    /// `preset/model`, with your own key or a local model.
    #[arg(long, conflicts_with = "agent")]
    model: Option<String>,
    /// An installed agent with a read-only mode: claude or codex.
    #[arg(long)]
    agent: Option<String>,
}

#[derive(Debug, Args)]
struct AddArgs {
    name: String,
    /// Start from a ready-made bot; see `director bots templates`.
    #[arg(long)]
    template: Option<String>,
    /// Without its template's schedule.
    #[arg(long, requires = "template")]
    no_schedule: bool,
    #[command(flatten)]
    who: Who,
    /// What it is for, in a line.
    #[arg(long)]
    purpose: Option<String>,
    /// Its instructions, from a file.
    #[arg(long)]
    soul: Option<PathBuf>,
    /// It may change files, in its own workspace. What others ask for still
    /// needs your yes.
    #[arg(long)]
    edits: Option<bool>,
    /// A command that decides its changes are right (repeatable).
    #[arg(long = "check")]
    checks: Vec<String>,
    /// A command run before it, whose output it is shown (repeatable). `{n}`
    /// is the first number in the request.
    #[arg(long)]
    gather: Vec<String>,
    /// Before each request it is shown the newest mails this finds, as you
    /// would type it in Gmail (needs `director connect google`). "" is the
    /// inbox. Only you get such answers, and the bot then only looks.
    #[arg(long, value_name = "SEARCH")]
    google_mail: Option<String>,
    /// It is shown so many days of your calendar, 1 to 31.
    #[arg(long, value_name = "DAYS")]
    google_days: Option<u8>,
    /// Mails it writes become drafts in your Gmail. None is sent.
    #[arg(long)]
    google_drafts: bool,
    /// It has nothing of your Google account any more.
    #[arg(long, conflicts_with_all = ["google_mail", "google_days", "google_drafts"])]
    no_google: bool,
    #[arg(long)]
    max_minutes: Option<u32>,
    #[arg(long)]
    max_cost_usd: Option<f64>,
}

#[derive(Debug, Subcommand)]
enum ChatsCommand {
    New {
        /// Without one it is called after the first thing asked in it.
        title: Option<String>,
    },
    Rename {
        id: String,
        title: String,
    },
    Close {
        id: String,
    },
    Open {
        id: String,
    },
}

const fn word(s: State) -> &'static str {
    match s {
        State::Pending => "waiting",
        State::Active => "working",
        State::NeedsYou => "needs you",
        State::Completed => "done",
        State::Failed => "failed",
        State::Cancelled => "stopped",
    }
}

fn works_with(b: &Bot) -> String {
    let who = b.model.as_ref().or(b.agent.as_ref());
    let told = [
        b.agent_model.clone(),
        b.effort.as_ref().map(|e| format!("effort {e}")),
    ];
    let mut out = who.cloned().unwrap_or_default();
    for t in told.into_iter().flatten() {
        out.push_str(&format!(", {t}"));
    }
    out
}

fn line(i: &Item) {
    say!(
        "{}  {:<9} {} asked: {}",
        i.id,
        word(i.state),
        i.from,
        director_core::prompt::first_line(&i.text, 100)
    );
}

pub async fn run(args: BotsArgs) -> Result<()> {
    let home = home::director_home()
        .context("no home directory for Director's state; set DIRECTOR_HOME")?;
    let repo = args
        .repo
        .canonicalize()
        .with_context(|| format!("{} is not a folder", args.repo.display()))?;
    let state = home::project_state_dir(&home, &repo);
    let project = home::Project {
        name: String::new(),
        repo: repo.clone(),
        state_dir: state.clone(),
    }
    .id();
    let e = |s: String| anyhow!(s);
    let print = |v: &Value| -> Result<()> {
        println!("{}", serde_json::to_string_pretty(v)?);
        Ok(())
    };
    let later = "Director's service or app does the work while it runs.";
    match args.command {
        BotsCommand::Templates => {
            if args.json {
                return print(&json!(bot_kit::TEMPLATES));
            }
            for t in bot_kit::TEMPLATES {
                println!("{:<18} {}", t.id, t.purpose);
            }
        }
        BotsCommand::Add(a) => {
            let mut v = json!({ "name": a.name });
            let mut put = |k: &str, x: Value| {
                if !x.is_null() && x != json!([]) {
                    v[k] = x;
                }
            };
            put("template", json!(a.template));
            put("purpose", json!(a.purpose));
            put("edits", json!(a.edits));
            put("checks", json!(a.checks));
            put("gather", json!(a.gather));
            put("max_minutes", json!(a.max_minutes));
            put("max_cost_usd", json!(a.max_cost_usd));
            // The three belong together: what is not named is off.
            if a.no_google || a.google_mail.is_some() || a.google_days.is_some() || a.google_drafts
            {
                v["google"] = json!(GoogleUse {
                    mail: a.google_mail,
                    days: a.google_days,
                    drafts: a.google_drafts,
                });
            }
            // One replaces the other.
            if a.who.model.is_some() || a.who.agent.is_some() {
                v["model"] = json!(a.who.model);
                v["agent"] = json!(a.who.agent);
            }
            let soul = a.soul.map(std::fs::read_to_string).transpose()?;
            let b = bot_kit::save(&state, &v, soul.as_deref(), false, !a.no_schedule).map_err(e)?;
            // The server finds projects by the folder they map to.
            home::record_repo(&state, &repo)?;
            if args.json {
                return print(&json!(b));
            }
            println!("@{} is ready: director bots ask {} \"...\"", b.name, b.name);
        }
        BotsCommand::List => {
            let all = bots::list(&state);
            if args.json {
                return print(&json!(all));
            }
            if all.is_empty() {
                println!("(none; see `director bots templates`)");
            }
            for b in all {
                let items = bots::items(&state, &b.name);
                let open = items.iter().rev().find(|i| !i.state.over());
                let now = match open {
                    _ if !b.enabled => "paused",
                    Some(i) => word(i.state),
                    None => "idle",
                };
                say!("@{:<20} {now:<10} {}", b.name, b.purpose);
            }
        }
        BotsCommand::Show { name } => {
            let b = bots::load(&state, &name).map_err(e)?;
            let items = bots::items(&state, &name);
            if args.json {
                return print(&json!({ "bot": b, "items": items }));
            }
            say!("@{}: {}", b.name, b.purpose);
            println!(
                "works with {}, {}",
                works_with(&b),
                if b.edits {
                    "may change files in its workspace"
                } else {
                    "only looks"
                }
            );
            if !b.who_can_ask.is_empty() {
                say!("may be asked by {}", b.who_can_ask.join(", "));
            }
            for (who, called) in wants(&state, &b) {
                say!(
                    "{who} ({called}) asked it without being allowed to: director bots allow {name} {who}"
                );
            }
            for i in items.iter().rev().take(10) {
                println!();
                line(i);
                if let Some(a) = &i.answer {
                    say!("{a}");
                }
                if i.state == State::NeedsYou
                    && let Some(q) = i.notes.iter().rev().find(|n| !n.owner)
                {
                    say!("It asks: {}", q.text);
                }
                for f in &i.files {
                    say!("With it goes {} ({} bytes)", f.name, f.bytes);
                }
                for d in &i.drafts {
                    match &d.why {
                        None => say!("Draft in Gmail, not sent, to {}: {}", d.to, d.subject),
                        Some(why) => say!("Not in Gmail ({why}):\n{}", d.text),
                    }
                }
                for r in &i.to_remember {
                    say!("It wants to remember: {r}");
                }
            }
        }
        BotsCommand::Remove { name } => {
            let b = bots::load(&state, &name).map_err(e)?;
            for c in b.channels.iter().filter(|c| c.service.own_key()) {
                default_store()
                    .delete(&channels::entry(&project, &name, c.service))
                    .map_err(e)?;
            }
            // Its schedules go with it, so their webhooks do too.
            for mut a in director_core::automations::load(&state).map_err(e)? {
                if a.bot.as_deref() == Some(&name) {
                    crate::automations_cmd::unhook(&state, &repo, &mut a).await?;
                }
            }
            bot_kit::retire(&home, &state, &project, &name).map_err(e)?;
            println!("@{name} was removed.");
        }
        BotsCommand::Chats { name, what } => {
            bots::load(&state, &name).map_err(e)?;
            let title = |c: &bots::Chat| match c.title.as_str() {
                "" => "(nothing asked yet)".to_owned(),
                t => t.to_owned(),
            };
            let c = match what {
                None => {
                    let all = bots::chats(&state, &name).map_err(e)?;
                    if args.json {
                        return print(&json!(all));
                    }
                    if all.is_empty() {
                        println!("(only the first; `director bots chats {name} new` makes one)");
                    }
                    for c in all {
                        let shut = if c.closed { "  (closed)" } else { "" };
                        say!("{}  {}{shut}", c.id, title(&c));
                    }
                    return Ok(());
                }
                Some(ChatsCommand::New { title }) => {
                    bots::new_chat(&state, &name, &title.unwrap_or_default())
                }
                Some(ChatsCommand::Rename { id, title }) => {
                    bots::change_chat(&state, &name, &id, Some(&title), None)
                }
                Some(ChatsCommand::Close { id }) => {
                    bots::change_chat(&state, &name, &id, None, Some(true))
                }
                Some(ChatsCommand::Open { id }) => {
                    bots::change_chat(&state, &name, &id, None, Some(false))
                }
            }
            .map_err(e)?;
            if args.json {
                return print(&json!(c));
            }
            let now = if c.closed { "closed" } else { "open" };
            say!("{}  {}  ({now})", c.id, title(&c));
        }
        BotsCommand::Set {
            name,
            who,
            agent_model,
            effort,
        } => {
            bots::load(&state, &name).map_err(e)?;
            let mut v = json!({ "name": name });
            if who.model.is_some() || who.agent.is_some() {
                // What the one before was told means nothing to another.
                v["model"] = json!(who.model);
                v["agent"] = json!(who.agent);
                v["agent_model"] = Value::Null;
                v["effort"] = Value::Null;
            }
            for (k, x) in [("agent_model", agent_model), ("effort", effort)] {
                if let Some(x) = x {
                    v[k] = json!(Some(x).filter(|x| x != "default"));
                }
            }
            let b = bot_kit::save(&state, &v, None, false, false).map_err(e)?;
            if args.json {
                return print(&json!(b));
            }
            println!("@{} works with {}.", b.name, works_with(&b));
        }
        BotsCommand::Folder { name, folder } => {
            bots::load(&state, &name).map_err(e)?;
            let v = json!({ "name": name, "folder": folder });
            let b = bot_kit::save(&state, &v, None, false, false).map_err(e)?;
            match &b.folder {
                Some(f) => say!("@{} is in {f}.", b.name),
                None => println!("@{} is in no folder.", b.name),
            }
        }
        BotsCommand::Files { name, item, to } => {
            let i = bots::item(&state, &name, &item).map_err(e)?;
            if i.files.is_empty() {
                bail!("no file goes with that answer");
            }
            std::fs::create_dir_all(&to)?;
            for (n, f) in i.files.iter().enumerate() {
                let out = to.join(&f.name);
                if out.exists() {
                    bail!("{} is there already", out.display());
                }
                std::fs::copy(bots::attached(&state, &i, n).map_err(e)?, &out)?;
                say!("{}", out.display());
            }
        }
        BotsCommand::Ask { name, text, chat } => {
            let b = bots::load(&state, &name).map_err(e)?;
            let mut r = Request::new(Asker::Owner, text);
            r.chat = chat;
            let i = bots::ask(&state, &b, r).map_err(|x| anyhow!("{x}"))?;
            if args.json {
                return print(&json!(i));
            }
            println!("Asked @{name} ({}). {later}", i.id);
        }
        BotsCommand::Reply { name, item, text } => {
            bots::reply(&state, &name, &item, &text, false).map_err(e)?;
            println!("Answered @{name}. {later}");
        }
        BotsCommand::Approve { name, item, text } => {
            let b = bots::load(&state, &name).map_err(e)?;
            bots::reply(&state, &name, &item, &text, true).map_err(e)?;
            if b.edits {
                println!("@{name} may change files in its workspace for this. {later}");
            } else {
                println!("Answered @{name}, which only looks. {later}");
            }
        }
        BotsCommand::Send { name, item } => {
            bots::release(&state, &name, &item).map_err(e)?;
            println!("The answer goes out as soon as Director runs.");
        }
        BotsCommand::Cancel { name, item } => {
            bots::cancel(&state, &name, &item).map_err(e)?;
            println!("Stopped.");
        }
        BotsCommand::Remember { name, item, no } => {
            bots::decide(&state, &name, &item, !no).map_err(e)?;
            println!("{}", if no { "Forgotten." } else { "Remembered." });
        }
        BotsCommand::Allow { name, who } => {
            let mut b = bots::load(&state, &name).map_err(e)?;
            if !b.who_can_ask.contains(&who) {
                b.who_can_ask.push(who.clone());
            }
            bots::save(&state, &b).map_err(e)?;
            println!("{who} may ask @{name}. It only looks for them; a change needs your yes.");
        }
        BotsCommand::Deny { name, who } => {
            bots::deny(&state, &name, &who).map_err(e)?;
            println!("{who} may not ask @{name} any more.");
        }
        BotsCommand::Connect {
            name,
            service,
            chats,
            url,
        } => {
            let mut b = bots::load(&state, &name).map_err(e)?;
            let service = the_service(&service)?;
            let c = Channel {
                service,
                chats,
                url,
            };
            b.channels.retain(|x| x.service != service);
            b.channels.push(c.clone());
            b.check().map_err(e)?;
            let var = channels::variable(&name, service);
            let from_env = std::env::var(&var).is_ok_and(|v| !v.trim().is_empty());
            let new = if !service.own_key() || from_env {
                None
            } else if std::io::stdin().is_terminal() {
                Some(rpassword::prompt_password(format!(
                    "{} bot token (hidden): ",
                    service.as_str()
                ))?)
            } else {
                let mut l = String::new();
                std::io::stdin().read_line(&mut l)?;
                Some(l)
            };
            let new = new.map(|k| k.trim().to_owned());
            let keys = default_store();
            let programs = Programs::on_path();
            let line = Line::open(
                &home,
                keys.as_ref(),
                &programs,
                &project,
                &repo,
                &name,
                &c,
                new.as_deref(),
            )?;
            let (_, called) = line.hello().await?;
            if let Some(k) = &new {
                keys.set(&channels::entry(&project, &name, service), k)
                    .map_err(e)?;
            }
            bots::save(&state, &b).map_err(e)?;
            say!("@{name} listens on {} as {called}.", service.as_str());
            if b.who_can_ask.is_empty() {
                println!(
                    "Nobody may ask it there yet. Write to it once, then `director bots show {name}` \
                     says who to allow."
                );
            }
        }
        BotsCommand::Disconnect { name, service } => {
            let mut b = bots::load(&state, &name).map_err(e)?;
            let service = the_service(&service)?;
            b.channels.retain(|x| x.service != service);
            bots::save(&state, &b).map_err(e)?;
            if service.own_key() {
                default_store()
                    .delete(&channels::entry(&project, &name, service))
                    .map_err(e)?;
            }
            println!("@{name} does not listen on {} any more.", service.as_str());
        }
        BotsCommand::Pause { name } => {
            let mut b = bots::load(&state, &name).map_err(e)?;
            b.enabled = false;
            bots::save(&state, &b).map_err(e)?;
            println!("@{name} is paused.");
        }
        BotsCommand::Resume { name } => {
            let mut b = bots::load(&state, &name).map_err(e)?;
            b.enabled = true;
            bots::save(&state, &b).map_err(e)?;
            println!("@{name} works again.");
        }
        BotsCommand::Soul { name, set } => paper(&state, &name, Paper::Soul, set)?,
        BotsCommand::Memory { name, set } => paper(&state, &name, Paper::Memory, set)?,
        BotsCommand::Import {
            name,
            from,
            look,
            who,
        } => {
            let found = if look {
                bot_kit::import(&from).map_err(e)?
            } else {
                let v = json!({ "name": name, "model": who.model, "agent": who.agent });
                let (_, i) = bot_kit::bring(&state, &from, &v).map_err(e)?;
                home::record_repo(&state, &repo)?;
                i
            };
            if args.json {
                return print(&json!(found));
            }
            println!(
                "instructions: {} bytes, memory: {} bytes, schedules: {}",
                found.soul.len(),
                found.memory.len(),
                found.schedules.len()
            );
            for s in &found.schedules {
                say!("  {} ({}): {}", s.name, s.schedule, s.task);
            }
            for l in &found.left_out {
                say!("left out: {l}");
            }
            if !look && !found.schedules.is_empty() {
                println!("The schedules are paused; start one with `director automations resume`.");
            }
        }
        BotsCommand::Room { name, members } => {
            if let Some(name) = name {
                for m in &members {
                    bots::load(&state, m).map_err(e)?;
                }
                let mut all: Vec<Member> = bots::rooms(&home)
                    .map_err(e)?
                    .into_iter()
                    .find(|r| r.name == name)
                    .map(|r| r.members)
                    .unwrap_or_default();
                all.retain(|m| m.project != project);
                all.extend(members.into_iter().map(|bot| Member {
                    project: project.clone(),
                    bot,
                }));
                bots::save_room(&home, Room { name, members: all }).map_err(e)?;
            }
            let rooms = bots::rooms(&home).map_err(e)?;
            if args.json {
                return print(&json!(rooms));
            }
            if rooms.is_empty() {
                println!("(no rooms)");
            }
            for r in rooms {
                let who: Vec<_> = r.members.iter().map(|m| format!("@{}", m.bot)).collect();
                println!("{}: {}", r.name, who.join(" "));
            }
        }
    }
    Ok(())
}

fn paper(state: &std::path::Path, name: &str, what: Paper, set: Option<PathBuf>) -> Result<()> {
    bots::load(state, name).map_err(|e| anyhow!(e))?;
    match set {
        Some(f) => {
            let t = std::fs::read_to_string(&f).with_context(|| f.display().to_string())?;
            if let Err(e) = bots::write_paper(state, name, what, &t) {
                bail!(e);
            }
            println!("Saved.");
        }
        None => say!("{}", bots::read(state, name, what).map_err(|e| anyhow!(e))?),
    }
    Ok(())
}

fn the_service(s: &str) -> Result<Service> {
    Service::parse(s)
        .ok_or_else(|| anyhow!("{s:?} is not telegram, slack, discord, github or linear"))
}

/// Who asked without being on the list, as Director's service noted it.
fn wants(state: &std::path::Path, b: &Bot) -> Vec<(String, String)> {
    let kept: Value = bots::dir(state, &b.name)
        .ok()
        .and_then(|d| std::fs::read(d.join("lines.json")).ok())
        .and_then(|t| serde_json::from_slice(&t).ok())
        .unwrap_or_default();
    kept.as_object()
        .into_iter()
        .flat_map(|o| o.values())
        .flat_map(|k| k["wants"].as_array().into_iter().flatten())
        .filter_map(|w| {
            Some((
                w["who"].as_str()?.to_owned(),
                w["name"].as_str()?.to_owned(),
            ))
        })
        .filter(|(who, _)| !b.who_can_ask.contains(who))
        .collect()
}
