//! `director git`, `pr`, `issues`, `connect` and `comments` (ADR-051): the
//! project's Git, its pull requests, its issues, and comments on lines of a
//! change that become one task.

use std::io::{BufRead as _, IsTerminal as _};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand, ValueEnum};
use director_connect::Programs;
use director_connect::accounts::{self, GoogleAt, JiraAt, Trackers};
use director_connect::draft::{self, Writer};
use director_connect::forge::{Forge, Host, Method, Pull, stack};
use director_connect::git::{Git, Side};
use director_connect::google;
use director_connect::issues::{Issue, Issues, Tracker};
use director_connect::links::{self, Link};
use director_connect::look::Verdict;
use director_core::{annotations, worktrees};
use director_providers::{HttpProvider, keys};
use serde_json::json;

/// Text here was written by other people: control characters and bidi
/// overrides are neutralised before it reaches the terminal.
macro_rules! say {
    ($($t:tt)*) => {
        println!("{}", director_core::skill_assist::printable(&format!($($t)*), true))
    };
}

#[derive(Debug, Args)]
struct Common {
    /// The project's folder.
    #[arg(long, global = true, default_value = ".")]
    repo: PathBuf,
    #[arg(long, global = true)]
    json: bool,
}

/// Who writes a draft or does the work.
#[derive(Debug, Args, Clone)]
struct Who {
    /// `preset/model`, with your own key or a local model.
    #[arg(long, conflicts_with = "agent")]
    model: Option<String>,
    /// An installed agent CLI, with its own login.
    #[arg(long)]
    agent: Option<String>,
}

impl Common {
    fn repo(&self) -> Result<PathBuf> {
        let c = self
            .repo
            .canonicalize()
            .with_context(|| format!("{} is not a folder", self.repo.display()))?;
        // git on Windows does not take a `\\?\` path.
        Ok(director_core::home::plain(&c))
    }

    fn print(&self, v: &impl serde::Serialize) -> Result<()> {
        println!("{}", serde_json::to_string_pretty(v)?);
        Ok(())
    }
}

fn home() -> Result<PathBuf> {
    director_core::home::director_home()
        .context("no home directory for Director's state; set DIRECTOR_HOME")
}

fn words(s: String) -> anyhow::Error {
    anyhow::anyhow!(s)
}

/// A provider or an agent, kept while it writes.
enum Chosen {
    Model(HttpProvider),
    Agent(&'static director_agents::AgentSpec, PathBuf),
}

impl Chosen {
    fn of(who: &Who) -> Result<Self> {
        match (&who.model, &who.agent) {
            (Some(m), None) => Ok(Self::Model(HttpProvider::from_ref(m, None)?)),
            (None, Some(a)) => {
                let spec = director_agents::find(a)
                    .with_context(|| format!("there is no agent called {a}"))?;
                let exe = director_agents::locate(spec)
                    .with_context(|| format!("{} is not installed", spec.name))?;
                Ok(Self::Agent(spec, exe))
            }
            _ => bail!("say who writes it: --model preset/model or --agent id"),
        }
    }
    fn writer(&self) -> Writer<'_> {
        match self {
            Self::Model(p) => Writer::Model(p),
            Self::Agent(spec, exe) => Writer::Agent {
                spec,
                exe,
                model: None,
            },
        }
    }
}

// ---- director git

#[derive(Debug, Args)]
pub struct GitArgs {
    #[command(subcommand)]
    command: GitCommand,
    #[command(flatten)]
    common: Common,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum SideArg {
    /// This branch's file.
    Ours,
    /// The other branch's file.
    Theirs,
    /// The file as you edited it.
    Edited,
}

#[derive(Debug, Subcommand)]
enum GitCommand {
    /// The branch, what is staged, what is not, and conflicts.
    Status,
    /// The commits of every branch, newest first.
    Graph {
        #[arg(long, default_value_t = 30)]
        limit: u32,
    },
    Stage {
        #[arg(required = true)]
        paths: Vec<String>,
    },
    Unstage {
        #[arg(required = true)]
        paths: Vec<String>,
    },
    /// Commits what is staged, with the repository's hooks.
    Commit {
        #[arg(long, short)]
        message: String,
    },
    /// Writes a commit message for what is staged, and commits nothing.
    Draft {
        #[command(flatten)]
        who: Who,
    },
    Fetch,
    /// Brings the branch up to its upstream when it has nothing of its own.
    Pull,
    /// Pushes the branch and follows it.
    Push {
        /// Replace what is there, only if nobody changed it since this
        /// repository last saw it. Never on the default branch.
        #[arg(long)]
        force: bool,
    },
    /// Settles one file's conflict.
    Resolve {
        path: String,
        #[arg(long, value_enum)]
        keep: SideArg,
    },
    /// Goes on with the merge or rebase under way.
    Continue,
    /// Gives up the merge or rebase under way.
    Abort,
}

pub async fn git(args: GitArgs) -> Result<()> {
    let c = &args.common;
    let repo = c.repo()?;
    let programs = Programs::on_path();
    let git = Git {
        programs: &programs,
        repo: &repo,
    };
    match args.command {
        GitCommand::Status => {
            let s = git.status().await?;
            if c.json {
                return c.print(&s);
            }
            say!(
                "{}{}",
                s.branch.as_deref().unwrap_or("(no branch)"),
                s.upstream.as_ref().map_or(String::new(), |u| format!(
                    "  {u}  {} ahead, {} behind",
                    s.ahead, s.behind
                ))
            );
            if let Some(o) = s.operation {
                println!("A {o} is under way.");
            }
            for f in &s.changes {
                let what = if f.conflict {
                    "CONFLICT".to_owned()
                } else {
                    match (f.staged, f.unstaged) {
                        (Some(a), Some(b)) => format!("staged {a}, then {b}"),
                        (Some(a), None) => format!("staged {a}"),
                        (None, b) => b.unwrap_or_default().to_owned(),
                    }
                };
                say!("  {what:<24} {}", f.path);
            }
            if s.changes.is_empty() {
                println!("  Nothing changed.");
            }
        }
        GitCommand::Graph { limit } => {
            let g = git.graph(limit).await?;
            if c.json {
                return c.print(&g);
            }
            for x in g {
                let refs = if x.refs.is_empty() {
                    String::new()
                } else {
                    format!("  ({})", x.refs.join(", "))
                };
                say!(
                    "{} {}{}  {}{refs}",
                    &x.id[..x.id.len().min(9)],
                    if x.parents.len() > 1 { "merge: " } else { "" },
                    x.subject,
                    x.author
                );
            }
        }
        GitCommand::Stage { paths } => git.stage(&paths).await?,
        GitCommand::Unstage { paths } => git.unstage(&paths).await?,
        GitCommand::Commit { message } => {
            let id = git.commit(&message).await?;
            if c.json {
                return c.print(&json!({ "commit": id }));
            }
            println!("Committed {id}.");
        }
        GitCommand::Draft { who } => {
            let w = Chosen::of(&who)?;
            let m = draft::commit_message(&w.writer(), &git).await?;
            if c.json {
                return c.print(&json!({ "message": m }));
            }
            say!("{m}");
        }
        GitCommand::Fetch => git.fetch().await?,
        GitCommand::Pull => git.pull().await?,
        GitCommand::Push { force } => println!("Pushed to {}.", git.push(force).await?),
        GitCommand::Resolve { path, keep } => {
            let side = match keep {
                SideArg::Ours => Side::Ours,
                SideArg::Theirs => Side::Theirs,
                SideArg::Edited => Side::Edited,
            };
            git.resolve(&path, side).await?;
        }
        GitCommand::Continue => git.operation(true).await?,
        GitCommand::Abort => git.operation(false).await?,
    }
    Ok(())
}

// ---- director pr

#[derive(Debug, Args)]
pub struct PrArgs {
    #[command(subcommand)]
    command: PrCommand,
    #[command(flatten)]
    common: Common,
    /// `github` or `gitlab`, when the remote's address does not say.
    #[arg(long, global = true, value_parser = ["github", "gitlab"])]
    on: Option<String>,
}

#[derive(Debug, Clone, Copy, ValueEnum)]
enum MethodArg {
    Merge,
    Squash,
    Rebase,
}

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
enum VerdictArg {
    Comment,
    Approve,
    RequestChanges,
}

#[derive(Debug, Subcommand)]
enum PrCommand {
    /// This branch's pull request and its checks, or another's by number.
    Status { number: Option<u64> },
    /// Open pull requests, or those that are found.
    List {
        /// Words or a number, looked for by the service itself.
        #[arg(long)]
        search: Option<String>,
    },
    /// The files of a pull request and what changed in them.
    Look { number: u64 },
    /// Says what you think of a pull request, as yourself.
    Review {
        number: u64,
        #[arg(value_enum)]
        verdict: VerdictArg,
        #[arg(long, default_value = "")]
        body: String,
        /// The commit you looked at, from `look`; the newest without it.
        #[arg(long)]
        commit: Option<String>,
    },
    /// The pull requests this branch is stacked with, in order.
    Stack,
    /// Pushes the branch and opens a pull request for it.
    Open {
        #[arg(long)]
        title: Option<String>,
        #[arg(long, default_value = "")]
        body: String,
        /// The branch to merge into; another pull request's, to stack.
        #[arg(long)]
        base: Option<String>,
        #[arg(long)]
        draft: bool,
        /// Let --model or --agent write the title and description from the
        /// diff against --base.
        #[arg(long, requires = "base", conflicts_with_all = ["title", "body"])]
        write: bool,
        #[command(flatten)]
        who: Who,
    },
    /// Points a pull request at another base.
    Retarget { number: u64, base: String },
    /// Merges a pull request.
    Merge {
        number: u64,
        #[arg(long, value_enum, default_value = "merge")]
        method: MethodArg,
        /// Merge by itself once its checks have passed.
        #[arg(long)]
        when_ready: bool,
    },
    /// Takes back `merge --when-ready`.
    Hold { number: u64 },
    /// What is left of GitHub's API allowance.
    Allowance,
    /// GitHub Projects, or the cards of one.
    Board {
        number: Option<u64>,
        #[arg(long, default_value = "@me")]
        owner: String,
        /// Moves the card with this id, from `--json`, to the column `--to`.
        #[arg(long = "move", requires_all = ["number", "to"], value_name = "CARD")]
        card: Option<String>,
        #[arg(long, requires = "card", value_name = "COLUMN")]
        to: Option<String>,
    },
}

fn show_pull(p: &Pull) {
    say!(
        "#{} {}  [{}{}]",
        p.number,
        p.title,
        p.state,
        if p.draft { ", draft" } else { "" }
    );
    say!("  {} into {}  by {}", p.head, p.base, p.author);
    if let Some(r) = &p.review {
        say!("  {r}");
    }
    match p.mergeable {
        Some(true) => println!("  merges cleanly"),
        Some(false) => println!("  has conflicts with its base"),
        None => {}
    }
    if p.auto_merge {
        println!("  merges by itself when its checks pass");
    }
    for c in &p.checks {
        let s = serde_json::to_value(c.state).unwrap_or_default();
        say!("  {:<8} {}", s.as_str().unwrap_or_default(), c.name);
    }
    say!("  {}", p.url);
}

pub async fn pr(args: PrArgs) -> Result<()> {
    let c = &args.common;
    let repo = c.repo()?;
    let programs = Programs::on_path();
    let forge = Forge::of(&programs, &repo, args.on.as_deref().and_then(Host::parse)).await?;
    let git = Git {
        programs: &programs,
        repo: &repo,
    };
    match args.command {
        PrCommand::Status { number } => {
            let n = number.map(|n| n.to_string());
            let p = forge.pull(n.as_deref()).await?;
            if c.json {
                return c.print(&p);
            }
            show_pull(&p);
        }
        PrCommand::Look { number } => {
            let l = forge.look(number).await?;
            if c.json {
                return c.print(&l);
            }
            show_pull(&l.pull);
            say!("  commit {}", l.commit);
            for f in &l.files {
                let seen = if f.viewed == Some(true) {
                    "  viewed"
                } else {
                    ""
                };
                say!("  +{:<5} -{:<5} {}{seen}", f.added, f.removed, f.path);
            }
            if let Some(p) = &l.problem {
                say!("  {p}");
            }
            say!("\n{}", l.patch);
        }
        PrCommand::Review {
            number,
            verdict,
            body,
            commit,
        } => {
            let commit = match commit {
                Some(c) => c,
                None => forge.look(number).await?.commit,
            };
            let v = match verdict {
                VerdictArg::Comment => Verdict::Comment,
                VerdictArg::Approve => Verdict::Approve,
                VerdictArg::RequestChanges => Verdict::RequestChanges,
            };
            forge.review(number, &commit, v, &body, &[]).await?;
        }
        PrCommand::List { search } => {
            let all = match &search {
                Some(q) => forge.search(q).await?,
                None => forge.pulls().await?,
            };
            if c.json {
                return c.print(&all);
            }
            for p in &all {
                say!(
                    "#{:<6} {:<50} {} into {}",
                    p.number,
                    p.title,
                    p.head,
                    p.base
                );
            }
            if all.is_empty() {
                println!("No open pull requests.");
            }
        }
        PrCommand::Stack => {
            let branch = git.status().await?.branch.unwrap_or_default();
            let s = stack(&forge.pulls().await?, &branch);
            if c.json {
                return c.print(&s);
            }
            for p in &s {
                let here = if p.head == branch { "*" } else { " " };
                say!("{here} #{:<6} {:<50} into {}", p.number, p.title, p.base);
            }
            if s.is_empty() {
                println!("This branch has no open pull request.");
            }
        }
        PrCommand::Open {
            title,
            body,
            base,
            draft,
            write,
            who,
        } => {
            let (title, body) = if write {
                let w = Chosen::of(&who)?;
                let base = base.as_deref().unwrap_or_default();
                draft::pull_text(&w.writer(), &git, base).await?
            } else {
                (title.context("give --title, or --write with --base")?, body)
            };
            let p = forge.open(&title, &body, base.as_deref(), draft).await?;
            if c.json {
                return c.print(&p);
            }
            show_pull(&p);
        }
        PrCommand::Retarget { number, base } => forge.retarget(number, &base).await?,
        PrCommand::Merge {
            number,
            method,
            when_ready,
        } => {
            let m = match method {
                MethodArg::Merge => Method::Merge,
                MethodArg::Squash => Method::Squash,
                MethodArg::Rebase => Method::Rebase,
            };
            forge.merge(number, m, when_ready).await?;
        }
        PrCommand::Hold { number } => forge.hold(number).await?,
        PrCommand::Allowance => {
            let all = forge.allowances().await?;
            if c.json {
                return c.print(&all);
            }
            for a in all {
                let at = a.resets_at.map_or(String::new(), |t| {
                    format!(
                        "  resets {}",
                        t.with_timezone(&chrono::Local).format("%H:%M")
                    )
                });
                println!("{:<8} {} of {} left{at}", a.name, a.remaining, a.limit);
            }
        }
        PrCommand::Board {
            number,
            owner,
            card,
            to,
        } => match number {
            Some(n) => {
                if let (Some(card), Some(to)) = (card, to) {
                    forge.move_card(&owner, n, &card, &to).await?;
                    say!("Moved to {to}.");
                    return Ok(());
                }
                let cards = forge.cards(&owner, n).await?;
                if c.json {
                    return c.print(&cards);
                }
                for x in cards {
                    say!("{:<16} {}", x.status, x.title);
                }
            }
            None => {
                let all = forge.boards(&owner).await?;
                if c.json {
                    return c.print(&all);
                }
                for b in all {
                    say!("{:<5} {}  {}", b.number, b.title, b.url);
                }
            }
        },
    }
    Ok(())
}

// ---- director issues

#[derive(Debug, Args)]
pub struct IssuesArgs {
    #[command(subcommand)]
    command: IssuesCommand,
    #[command(flatten)]
    common: Common,
    /// Where the issues are.
    #[arg(long, global = true, default_value = "github", value_parser = ["github", "gitlab", "linear", "jira"])]
    on: String,
}

#[derive(Debug, Subcommand)]
enum IssuesCommand {
    /// Open issues; in Linear and Jira yours, or those matching --search.
    List {
        #[arg(long)]
        search: Option<String>,
    },
    Show {
        key: String,
    },
    /// A workspace for the issue, on its own branch, linked to it.
    Start {
        key: String,
        /// Branch, tag or commit to start from (default: the current one).
        #[arg(long)]
        from: Option<String>,
    },
    /// Links this branch, or another, to an issue.
    Link {
        key: String,
        #[arg(long)]
        branch: Option<String>,
    },
    /// Takes the link of this branch, or another, away.
    Unlink {
        #[arg(long)]
        branch: Option<String>,
    },
    /// Which branch is about which issue.
    Links,
    /// Posts a comment under your name.
    Comment {
        key: String,
        #[arg(long, short)]
        message: String,
    },
    /// Moves the issue to another state; without one, lists them.
    Move {
        key: String,
        state: Option<String>,
    },
}

fn show_issue(i: &Issue) {
    say!("{} {}  [{}]", i.key, i.title, i.state);
    if let Some(a) = &i.assignee {
        say!("  assigned to {a}");
    }
    if !i.labels.is_empty() {
        say!("  {}", i.labels.join(", "));
    }
    say!("  {}", i.url);
}

pub async fn issues(args: IssuesArgs) -> Result<()> {
    let c = &args.common;
    let repo = c.repo()?;
    let home = home()?;
    let state = director_core::home::project_state_dir(&home, &repo);
    let store = keys::default_store();
    let trackers = Trackers::load(&home, store.as_ref())?;
    let programs = Programs::on_path();
    let all = Issues {
        programs: &programs,
        repo: &repo,
        trackers: &trackers,
    };
    let on = Tracker::parse(&args.on).context("an unknown tracker")?;
    let here = |b: Option<String>| async {
        match b {
            Some(b) => Ok(b),
            None => Git {
                programs: &programs,
                repo: &repo,
            }
            .status()
            .await?
            .branch
            .context("HEAD is not on a branch; name one with --branch"),
        }
    };
    match args.command {
        IssuesCommand::List { search } => {
            let found = all.list(on, search.as_deref()).await?;
            if c.json {
                return c.print(&found);
            }
            for i in &found {
                say!("{:<10} {:<14} {}", i.key, i.state, i.title);
            }
            if found.is_empty() {
                println!("None.");
            }
        }
        IssuesCommand::Show { key } => {
            let i = all.get(on, &key).await?;
            if c.json {
                return c.print(&i);
            }
            show_issue(&i);
            say!("\n{}", i.body);
        }
        IssuesCommand::Start { key, from } => {
            let i = all.get(on, &key).await?;
            let w = worktrees::create(&home, &repo, &i.slug(), from.as_deref())
                .await
                .map_err(words)?;
            let branch = w.workspace.branch.clone().unwrap_or_default();
            links::set(&state, &branch, Some(Link::from(&i))).map_err(words)?;
            if c.json {
                let said = worktrees::issue_task(&home, &repo, &i.key, &i.url).map_err(words)?;
                return c
                    .print(&json!({ "issue": i, "workspace": w, "task": said + &i.as_task() }));
            }
            show_issue(&i);
            println!(
                "{} is ready at {} on branch {branch}.",
                w.workspace.name,
                w.workspace.path.display()
            );
        }
        IssuesCommand::Link { key, branch } => {
            let i = all.get(on, &key).await?;
            let b = here(branch).await?;
            links::set(&state, &b, Some(Link::from(&i))).map_err(words)?;
            say!("{b} is about {} {}.", i.key, i.title);
        }
        IssuesCommand::Unlink { branch } => {
            let b = here(branch).await?;
            links::set(&state, &b, None).map_err(words)?;
        }
        IssuesCommand::Links => {
            let l = links::load(&state).map_err(words)?;
            if c.json {
                return c.print(&l);
            }
            for (b, i) in l {
                say!("{b:<30} {:<10} {}", i.key, i.title);
            }
        }
        IssuesCommand::Comment { key, message } => all.comment(on, &key, &message).await?,
        IssuesCommand::Move { key, state } => match state {
            Some(s) => all.move_to(on, &key, &s).await?,
            None => {
                let s = all.states(on, &key).await?;
                if c.json {
                    return c.print(&s);
                }
                say!("{}", s.join("\n"));
            }
        },
    }
    Ok(())
}

// ---- director connect

#[derive(Debug, Args)]
pub struct ConnectArgs {
    #[command(subcommand)]
    command: ConnectCommand,
}

#[derive(Debug, Subcommand)]
enum ConnectCommand {
    /// Connects Linear with a personal API key (hidden prompt or stdin).
    Linear,
    /// Connects Jira with an API token (Cloud, with --email) or a personal
    /// access token (Server and Data Center).
    Jira {
        /// `https://team.atlassian.net`, or your server's address.
        #[arg(long)]
        url: String,
        #[arg(long)]
        email: Option<String>,
    },
    /// Signs in to Gmail and Google Calendar, for the bots you switch it on
    /// for. It needs an app of your own at Google, of the kind "Desktop app";
    /// its secret is asked for, or read from DIRECTOR_GOOGLE_SECRET.
    Google {
        /// The client id of your app.
        #[arg(long)]
        client: String,
        /// Bots may write drafts. Google has no permission for drafts alone,
        /// so its page speaks of sending; Director sends nothing.
        #[arg(long)]
        drafts: bool,
        /// Only print the address.
        #[arg(long)]
        no_browser: bool,
    },
    /// What is connected, and where its key is. Never the key.
    List,
    /// Forgets a connection and its key.
    Remove {
        #[arg(value_parser = ["linear", "jira", "google"])]
        name: String,
    },
}

fn read_key(what: &str) -> Result<String> {
    let k = if std::io::stdin().is_terminal() {
        rpassword::prompt_password(format!("{what} key (hidden): "))?
    } else {
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        line
    };
    let k = k.trim().to_owned();
    if k.is_empty() {
        bail!("no key was given");
    }
    Ok(k)
}

async fn sign_in_to_google(
    home: &Path,
    store: &dyn keys::KeyStore,
    client: String,
    drafts: bool,
    no_browser: bool,
) -> Result<()> {
    let secret = match std::env::var("DIRECTOR_GOOGLE_SECRET") {
        Ok(s) => s,
        Err(_) if std::io::stdin().is_terminal() => {
            rpassword::prompt_password("The app's client secret (hidden): ")?
        }
        Err(_) => String::new(),
    };
    let saved = accounts::load(home).map_err(words)?;
    let at = GoogleAt {
        client: client.trim().to_owned(),
        drafts,
        url: saved.google.and_then(|g| g.url),
    };
    let begun = google::begin(&at, Some(secret)).await.map_err(words)?;
    let session = crate::mcp_cmd::in_the_browser("Google", begun, no_browser)
        .await
        .map_err(words)?;
    google::keep(home, store, at, &session).map_err(words)?;
    println!(
        "Google is connected; the sign-in is in {}. No bot sees anything of it until you say so: \
         director bots add NAME --google-mail is:unread --google-days 2",
        store.describe()
    );
    Ok(())
}

pub async fn connect(args: ConnectArgs) -> Result<()> {
    let home = home()?;
    let store = keys::default_store();
    let mut saved = accounts::load(&home).map_err(words)?;
    match args.command {
        ConnectCommand::Linear => {
            let k = read_key("Linear")?;
            store.set(&accounts::entry("linear"), &k).map_err(words)?;
            saved.linear.get_or_insert_default();
            accounts::save(&home, &saved).map_err(words)?;
            println!("Linear is connected; its key is in {}.", store.describe());
        }
        ConnectCommand::Jira { url, email } => {
            let url = accounts::check_url(&url).map_err(words)?;
            let k = read_key("Jira")?;
            store.set(&accounts::entry("jira"), &k).map_err(words)?;
            saved.jira = Some(JiraAt { url, email });
            accounts::save(&home, &saved).map_err(words)?;
            println!("Jira is connected; its key is in {}.", store.describe());
        }
        ConnectCommand::Google {
            client,
            drafts,
            no_browser,
        } => sign_in_to_google(&home, store.as_ref(), client, drafts, no_browser).await?,
        ConnectCommand::List => {
            for (name, var, on) in [
                ("linear", "LINEAR_API_KEY", saved.linear.is_some()),
                ("jira", "JIRA_API_TOKEN", saved.jira.is_some()),
                ("google", google::TOKEN, saved.google.is_some()),
            ] {
                let how = if std::env::var_os(var).is_some() {
                    format!("key from {var}")
                } else if on {
                    format!("key in {}", store.describe())
                } else {
                    "not connected".into()
                };
                let at = match (name, &saved.jira) {
                    ("jira", Some(j)) => format!("  {}", j.url),
                    _ => String::new(),
                };
                println!("{name:<8} {how}{at}");
            }
            println!("GitHub and GitLab use `gh` and `glab` with their own logins.");
        }
        ConnectCommand::Remove { name } if name == "google" => {
            google::forget(&home, store.as_ref()).await?;
            println!("{name} was removed, and Google was told to end the sign-in.");
        }
        ConnectCommand::Remove { name } => {
            store.delete(&accounts::entry(&name)).map_err(words)?;
            if name == "linear" {
                saved.linear = None;
            } else {
                saved.jira = None;
            }
            accounts::save(&home, &saved).map_err(words)?;
            println!("{name} was removed.");
        }
    }
    Ok(())
}

// ---- director comments

#[derive(Debug, Args)]
pub struct CommentsArgs {
    #[command(subcommand)]
    command: CommentsCommand,
    #[command(flatten)]
    common: Common,
}

#[derive(Debug, Subcommand)]
enum CommentsCommand {
    /// Notes something about a line, or lines, of a file as it is now.
    Add {
        path: String,
        /// `12`, or `12-15`.
        lines: String,
        #[arg(long, short)]
        message: String,
    },
    List,
    /// Removes comments by number, or all with --all.
    Remove {
        ids: Vec<u64>,
        #[arg(long, conflicts_with = "ids")]
        all: bool,
    },
    /// Sends every comment as one task, and clears them once it started.
    Send {
        #[command(flatten)]
        who: Who,
        /// A command that decides the work is done (repeatable).
        #[arg(long = "check")]
        checks: Vec<String>,
        /// Print the task instead of running it.
        #[arg(long)]
        print: bool,
    },
}

fn line_range(s: &str) -> Result<(usize, Option<usize>)> {
    let n = |x: &str| {
        x.trim()
            .parse::<usize>()
            .with_context(|| format!("{s:?} is not a line, or lines like 12-15"))
    };
    match s.split_once('-') {
        Some((a, b)) => Ok((n(a)?, Some(n(b)?))),
        None => Ok((n(s)?, None)),
    }
}

/// `director run` in `repo`, waited for. True when it verified its work.
pub async fn run_task(
    repo: &Path,
    task: &str,
    model: Option<&str>,
    agent: Option<&str>,
    checks: &[String],
) -> Result<bool> {
    let mut cmd = tokio::process::Command::new(std::env::current_exe()?);
    cmd.arg("run").arg("--repo").arg(repo);
    // A file, not an argument: a long task does not fit a command line.
    let f = tempfile::NamedTempFile::new()?;
    std::fs::write(f.path(), task)?;
    cmd.arg("--task-file").arg(f.path());
    match (model, agent) {
        (Some(m), None) => cmd.arg(format!("--model={m}")),
        (None, Some(a)) => cmd.arg(format!("--agent={a}")),
        _ => bail!("say who does it: --model preset/model or --agent id"),
    };
    for c in checks {
        cmd.arg(format!("--check={c}"));
    }
    Ok(cmd.status().await?.success())
}

pub async fn comments(args: CommentsArgs) -> Result<()> {
    let c = &args.common;
    let repo = c.repo()?;
    let state = director_core::home::project_state_dir(&home()?, &repo);
    match args.command {
        CommentsCommand::Add {
            path,
            lines,
            message,
        } => {
            let (from, to) = line_range(&lines)?;
            let x = annotations::add(&state, &repo, &path, from, to, &message).map_err(words)?;
            if c.json {
                return c.print(&x);
            }
            println!("Comment {} on {} line {}.", x.id, x.path, x.line);
        }
        CommentsCommand::List => {
            let all = annotations::load(&state).map_err(words)?;
            if c.json {
                return c.print(&all);
            }
            for x in &all {
                say!("{:<4} {}:{}  {}", x.id, x.path, x.line, x.body);
            }
            if all.is_empty() {
                println!("No comments.");
            }
        }
        CommentsCommand::Remove { ids, all } => {
            if ids.is_empty() && !all {
                bail!("name the comments to remove, or --all");
            }
            let n = annotations::remove(&state, &ids).map_err(words)?;
            println!("{n} removed.");
        }
        CommentsCommand::Send { who, checks, print } => {
            let all = annotations::load(&state).map_err(words)?;
            let task = annotations::task(&repo, &all).map_err(words)?;
            if print {
                say!("{task}");
                return Ok(());
            }
            let ok = run_task(
                &repo,
                &task,
                who.model.as_deref(),
                who.agent.as_deref(),
                &checks,
            )
            .await?;
            if !ok {
                bail!("the run did not finish its task; the comments were kept");
            }
            let ids: Vec<u64> = all.iter().map(|x| x.id).collect();
            annotations::remove(&state, &ids).map_err(words)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_one_or_a_range() {
        assert_eq!(line_range("12").expect("one"), (12, None));
        assert_eq!(line_range("12-15").expect("range"), (12, Some(15)));
        assert!(line_range("a").is_err() && line_range("1-").is_err());
    }
}
