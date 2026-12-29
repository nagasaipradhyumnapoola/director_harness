//! Pull requests on GitHub through `gh`, and merge requests on GitLab
//! through `glab` (parity row O-F05).

use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;
use serde_json::Value;

use crate::Programs;
use crate::git::Git;
use crate::issues::{Issue, Tracker};
use crate::program::{Which, run};
use crate::trouble::{Kind, Trouble};

const LIMIT: Duration = Duration::from_secs(120);
const PR_FIELDS: &str = "number,title,body,url,state,isDraft,headRefName,baseRefName,author,reviewDecision,mergeable,autoMergeRequest,statusCheckRollup";
/// The list leaves out what makes GitHub's answer slow.
const LIST_FIELDS: &str = "number,title,url,state,isDraft,headRefName,baseRefName,author,reviewDecision,autoMergeRequest,mergedAt";
const ISSUE_FIELDS: &str = "number,title,body,url,state,labels,assignees";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Host {
    GitHub,
    GitLab,
}

impl Host {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "github" => Some(Self::GitHub),
            "gitlab" => Some(Self::GitLab),
            _ => None,
        }
    }

    /// The service a repository is on: what its own setting
    /// `octopus.forge` says, or else the address of its remote.
    pub async fn of_repo(git: &Git<'_>) -> Result<Self, Trouble> {
        if let Some(h) = git.forge_setting().await.as_deref().and_then(Self::parse) {
            return Ok(h);
        }
        Self::of_remote(&git.remote_url().await?).ok_or_else(|| {
            Trouble::other(
                "git",
                "The remote's address does not say whether it is GitHub or GitLab.",
            )
            .fix(
                "Say it once in the project's folder: `git config octopus.forge gitlab`, \
                 or github.",
            )
        })
    }

    /// Whose the repository at a remote's address is. The address itself can
    /// hold a token.
    pub fn owner_of(url: &str) -> Option<String> {
        // What comes before the server's name can be a password.
        let path = match url.split_once("://") {
            Some((_, rest)) => rest.split_once('/')?.1,
            None => url.split_once(':')?.1,
        };
        let (owner, _) = path.trim_start_matches('/').split_once('/')?;
        let ok = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.');
        (!owner.is_empty() && !owner.starts_with('-') && owner.bytes().all(ok))
            .then(|| owner.to_owned())
    }

    /// The service a remote's address is on, by the name of its server.
    pub fn of_remote(url: &str) -> Option<Self> {
        let rest = url.split_once("://").map_or(url, |(_, r)| r);
        let server = rest.split(['/', ':']).next()?;
        // `git@github.com:a/b` and `https://user@host/a/b`.
        let server = server.rsplit('@').next()?.to_ascii_lowercase();
        if server.contains("github") {
            Some(Self::GitHub)
        } else if server.contains("gitlab") {
            Some(Self::GitLab)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CheckState {
    Passed,
    Failed,
    Running,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    pub name: String,
    pub state: CheckState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Pull {
    pub number: u64,
    pub title: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub body: String,
    pub url: String,
    /// `open`, `merged` or `closed`.
    pub state: String,
    pub draft: bool,
    pub head: String,
    pub base: String,
    pub author: String,
    /// `approved`, `changes requested` or `review required`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<String>,
    /// Whether it merges without conflicts; `None` while the service works
    /// it out.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mergeable: Option<bool>,
    /// It merges by itself once everything required has passed.
    pub auto_merge: bool,
    /// Only a list says it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merged_at: Option<DateTime<Utc>>,
    pub checks: Vec<Check>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Merge,
    Squash,
    Rebase,
}

impl Method {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "merge" => Some(Self::Merge),
            "squash" => Some(Self::Squash),
            "rebase" => Some(Self::Rebase),
            _ => None,
        }
    }
    fn flag(self) -> &'static str {
        match self {
            Self::Merge => "--merge",
            Self::Squash => "--squash",
            Self::Rebase => "--rebase",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Allowance {
    /// `core`, `search`, `graphql`.
    pub name: String,
    pub limit: u64,
    pub remaining: u64,
    pub resets_at: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Board {
    pub number: u64,
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Card {
    pub id: String,
    pub title: String,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// One value of a board's status field: a column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Column {
    pub id: String,
    pub name: String,
}

pub struct Forge<'a> {
    pub programs: &'a Programs,
    pub repo: &'a Path,
    pub host: Host,
}

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_owned()
}

fn check_state(status: &str, conclusion: &str) -> CheckState {
    match (
        status.to_ascii_lowercase().as_str(),
        conclusion.to_ascii_lowercase().as_str(),
    ) {
        (_, "success") | ("success", _) => CheckState::Passed,
        (_, "skipped" | "neutral") | ("skipped" | "manual", _) => CheckState::Skipped,
        (
            _,
            "failure" | "timed_out" | "cancelled" | "action_required" | "startup_failure" | "stale",
        )
        | ("failure" | "failed" | "error" | "canceled", _) => CheckState::Failed,
        _ => CheckState::Running,
    }
}

fn time(v: &Value) -> Option<DateTime<Utc>> {
    v.as_str()?.parse().ok()
}

fn github_pull(v: &Value) -> Pull {
    let checks = v["statusCheckRollup"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            // A check run has a name, a status and a conclusion; a commit
            // status has a context and a state.
            let run = c["name"].is_string();
            Check {
                name: text(c, if run { "name" } else { "context" }),
                state: if run {
                    check_state(&text(c, "status"), &text(c, "conclusion"))
                } else {
                    check_state(&text(c, "state"), "")
                },
                url: c[if run { "detailsUrl" } else { "targetUrl" }]
                    .as_str()
                    .filter(|u| !u.is_empty())
                    .map(str::to_owned),
            }
        })
        .collect();
    Pull {
        number: v["number"].as_u64().unwrap_or(0),
        title: text(v, "title"),
        body: text(v, "body"),
        url: text(v, "url"),
        state: text(v, "state").to_ascii_lowercase(),
        draft: v["isDraft"].as_bool().unwrap_or(false),
        head: text(v, "headRefName"),
        base: text(v, "baseRefName"),
        author: text(&v["author"], "login"),
        review: v["reviewDecision"]
            .as_str()
            .filter(|r| !r.is_empty())
            .map(|r| r.to_ascii_lowercase().replace('_', " ")),
        mergeable: match v["mergeable"].as_str() {
            Some("MERGEABLE") => Some(true),
            Some("CONFLICTING") => Some(false),
            _ => None,
        },
        auto_merge: v["autoMergeRequest"].is_object(),
        merged_at: time(&v["mergedAt"]),
        checks,
    }
}

pub(crate) fn gitlab_pull(v: &Value) -> Pull {
    let state = match v["state"].as_str() {
        Some("opened") => "open",
        Some(s) => s,
        None => "",
    };
    Pull {
        number: v["iid"].as_u64().unwrap_or(0),
        title: text(v, "title"),
        body: text(v, "description"),
        url: text(v, "web_url"),
        state: state.to_owned(),
        draft: v["draft"].as_bool().unwrap_or(false),
        head: text(v, "source_branch"),
        base: text(v, "target_branch"),
        author: text(&v["author"], "username"),
        review: None,
        mergeable: match v["has_conflicts"].as_bool() {
            Some(true) => Some(false),
            Some(false) => Some(true),
            None => None,
        },
        auto_merge: v["merge_when_pipeline_succeeds"].as_bool().unwrap_or(false),
        merged_at: time(&v["merged_at"]),
        checks: Vec::new(),
    }
}

fn github_issue(v: &Value) -> Issue {
    let names = |key: &str, field: &str| -> Vec<String> {
        v[key]
            .as_array()
            .into_iter()
            .flatten()
            .map(|x| text(x, field))
            .collect()
    };
    Issue {
        tracker: Tracker::GitHub,
        key: v["number"].as_u64().unwrap_or(0).to_string(),
        title: text(v, "title"),
        body: text(v, "body"),
        url: text(v, "url"),
        state: text(v, "state").to_ascii_lowercase(),
        assignee: names("assignees", "login").into_iter().next(),
        labels: names("labels", "name"),
    }
}

fn gitlab_issue(v: &Value) -> Issue {
    Issue {
        tracker: Tracker::GitLab,
        key: v["iid"].as_u64().unwrap_or(0).to_string(),
        title: text(v, "title"),
        body: text(v, "description"),
        url: text(v, "web_url"),
        state: match v["state"].as_str() {
            Some("opened") => "open".into(),
            s => s.unwrap_or_default().to_owned(),
        },
        assignee: v["assignee"]["username"].as_str().map(str::to_owned),
        labels: v["labels"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|l| l.as_str().map(str::to_owned))
            .collect(),
    }
}

/// A branch or a number given to a program must not read as an option.
fn plain<'b>(what: &str, s: &'b str) -> Result<&'b str, Trouble> {
    if s.is_empty() || s.starts_with('-') || s.chars().any(|c| c.is_control() || c == ' ') {
        return Err(Trouble::other("git", format!("{s:?} is not {what}")));
    }
    Ok(s)
}

/// The pull requests stacked with `branch`, the one nearest the main
/// branch first: those it is built on, itself, and those built on it.
pub fn stack(open: &[Pull], branch: &str) -> Vec<Pull> {
    let mut out: Vec<Pull> = Vec::new();
    let mut seen = BTreeSet::new();
    let mut at = branch.to_owned();
    while let Some(p) = open.iter().find(|p| p.head == at) {
        if !seen.insert(p.number) {
            break;
        }
        out.insert(0, p.clone());
        at.clone_from(&p.base);
    }
    let mut on = vec![branch.to_owned()];
    while let Some(b) = on.pop() {
        for p in open.iter().filter(|p| p.base == b) {
            if seen.insert(p.number) {
                out.push(p.clone());
                on.push(p.head.clone());
            }
        }
    }
    out
}

impl<'a> Forge<'a> {
    /// The service the project's remote is on.
    pub async fn of(
        programs: &'a Programs,
        repo: &'a Path,
        named: Option<Host>,
    ) -> Result<Self, Trouble> {
        let host = match named {
            Some(h) => h,
            None => Host::of_repo(&Git { programs, repo }).await?,
        };
        Ok(Self {
            programs,
            repo,
            host,
        })
    }

    pub(crate) fn which(&self) -> Which {
        match self.host {
            Host::GitHub => Which::Gh,
            Host::GitLab => Which::Glab,
        }
    }

    pub(crate) async fn ask(&self, args: &[&str], input: Option<&str>) -> Result<String, Trouble> {
        let r = run(self.programs, self.which(), self.repo, args, input, LIMIT).await?;
        if r.ok {
            return Ok(r.text());
        }
        let said = if r.stderr.trim().is_empty() {
            r.text()
        } else {
            r.stderr
        };
        let mut t = Trouble::read(self.which().name(), &said);
        if t.kind == Kind::RateLimited {
            t.resets_at = self.allowances().await.ok().and_then(|all| {
                all.into_iter()
                    .filter(|a| a.remaining == 0)
                    .filter_map(|a| a.resets_at)
                    .max()
            });
        }
        Err(t)
    }

    async fn json(&self, args: &[&str]) -> Result<Value, Trouble> {
        self.answer(args, None).await
    }

    pub(crate) async fn answer(
        &self,
        args: &[&str],
        input: Option<&str>,
    ) -> Result<Value, Trouble> {
        let out = self.ask(args, input).await?;
        serde_json::from_str(out.trim()).map_err(|e| {
            Trouble::other(
                self.which().name(),
                format!("its answer could not be read: {e}"),
            )
        })
    }

    /// What is left of GitHub's API allowance. Asking does not use any.
    pub async fn allowances(&self) -> Result<Vec<Allowance>, Trouble> {
        if self.host != Host::GitHub {
            return Ok(Vec::new());
        }
        // Not through `ask`, which comes here when a limit is hit.
        let r = run(
            self.programs,
            Which::Gh,
            self.repo,
            &["api", "rate_limit"],
            None,
            LIMIT,
        )
        .await?;
        if !r.ok {
            return Err(Trouble::read("gh", &r.stderr));
        }
        let v: Value =
            serde_json::from_slice(&r.stdout).map_err(|e| Trouble::other("gh", e.to_string()))?;
        Ok(["core", "graphql", "search"]
            .into_iter()
            .filter_map(|name| {
                let a = &v["resources"][name];
                Some(Allowance {
                    name: name.to_owned(),
                    limit: a["limit"].as_u64()?,
                    remaining: a["remaining"].as_u64()?,
                    resets_at: a["reset"]
                        .as_i64()
                        .and_then(|t| DateTime::from_timestamp(t, 0)),
                })
            })
            .collect())
    }

    /// One pull request with its checks; the current branch's without
    /// `which`.
    pub async fn pull(&self, which: Option<&str>) -> Result<Pull, Trouble> {
        let which = which.map(|w| plain("a pull request", w)).transpose()?;
        match self.host {
            Host::GitHub => {
                let mut args = vec!["pr", "view"];
                args.extend(which);
                args.extend(["--json", PR_FIELDS]);
                Ok(github_pull(&self.json(&args).await?))
            }
            Host::GitLab => {
                let mut args = vec!["mr", "view"];
                args.extend(which);
                args.extend(["--output", "json"]);
                let v = self.json(&args).await?;
                let mut p = gitlab_pull(&v);
                let pipeline = if v["head_pipeline"].is_object() {
                    &v["head_pipeline"]
                } else {
                    &v["pipeline"]
                };
                if let Some(id) = pipeline["id"].as_u64() {
                    let jobs = self
                        .json(&[
                            "api",
                            &format!("projects/:id/pipelines/{id}/jobs?per_page=100"),
                        ])
                        .await?;
                    p.checks = jobs
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|j| Check {
                            name: text(j, "name"),
                            state: check_state(&text(j, "status"), ""),
                            url: j["web_url"].as_str().map(str::to_owned),
                        })
                        .collect();
                }
                Ok(p)
            }
        }
    }

    /// The open ones.
    pub async fn pulls(&self) -> Result<Vec<Pull>, Trouble> {
        self.list(&[]).await
    }

    /// Those the service finds for `query`, open or not.
    pub async fn search(&self, query: &str) -> Result<Vec<Pull>, Trouble> {
        let q = query.trim();
        if let Ok(n) = number(q) {
            return Ok(vec![self.pull(Some(&n)).await?]);
        }
        self.list(&[self.all(), &format!("--search={q}")]).await
    }

    /// Also what is merged or closed.
    fn all(&self) -> &'static str {
        match self.host {
            Host::GitHub => "--state=all",
            Host::GitLab => "--all",
        }
    }

    /// The newest ones, also those that are merged or closed.
    pub async fn latest(&self) -> Result<Vec<Pull>, Trouble> {
        self.list(&[self.all()]).await
    }

    async fn list(&self, more: &[&str]) -> Result<Vec<Pull>, Trouble> {
        let mut args = match self.host {
            Host::GitHub => vec!["pr", "list", "--limit", "100", "--json", LIST_FIELDS],
            Host::GitLab => vec!["mr", "list", "--per-page", "100", "--output", "json"],
        };
        args.extend(more);
        let v = self.json(&args).await?;
        let read = match self.host {
            Host::GitHub => github_pull,
            Host::GitLab => gitlab_pull,
        };
        Ok(v.as_array().into_iter().flatten().map(read).collect())
    }

    /// Opens a pull request for the current branch, pushing it first.
    pub async fn open(
        &self,
        title: &str,
        body: &str,
        base: Option<&str>,
        draft: bool,
    ) -> Result<Pull, Trouble> {
        if title.trim().is_empty() {
            return Err(Trouble::other(self.which().name(), "the title is empty"));
        }
        let base = base.map(|b| plain("a branch", b)).transpose()?;
        let git = Git {
            programs: self.programs,
            repo: self.repo,
        };
        let s = git.status().await?;
        let head = s
            .branch
            .ok_or_else(|| Trouble::other("git", "HEAD is not on a branch"))?;
        if s.upstream.is_none() || s.ahead > 0 {
            git.push(false).await?;
        }
        let title = format!("--title={}", title.trim());
        let mut args;
        let input;
        let description;
        match self.host {
            Host::GitHub => {
                args = vec!["pr", "create", &title, "--body-file", "-", "--head", &head];
                if let Some(b) = base {
                    args.extend(["--base", b]);
                }
                input = Some(body);
            }
            Host::GitLab => {
                description = format!("--description={body}");
                args = vec![
                    "mr",
                    "create",
                    &title,
                    &description,
                    "--source-branch",
                    &head,
                    "--yes",
                ];
                if let Some(b) = base {
                    args.extend(["--target-branch", b]);
                }
                input = None;
            }
        }
        if draft {
            args.push("--draft");
        }
        self.ask(&args, input).await?;
        self.pull(None).await
    }

    /// Points a pull request at another base, as when the one under it in
    /// a stack was merged.
    pub async fn retarget(&self, number: u64, base: &str) -> Result<(), Trouble> {
        let base = plain("a branch", base)?;
        let n = number.to_string();
        match self.host {
            Host::GitHub => self.ask(&["pr", "edit", &n, "--base", base], None).await,
            Host::GitLab => {
                self.ask(&["mr", "update", &n, "--target-branch", base], None)
                    .await
            }
        }
        .map(drop)
    }

    /// Merges it now, or with `when_ready` once its checks have passed.
    pub async fn merge(
        &self,
        number: u64,
        method: Method,
        when_ready: bool,
    ) -> Result<(), Trouble> {
        let n = number.to_string();
        let mut args;
        match self.host {
            Host::GitHub => {
                args = vec!["pr", "merge", &n, method.flag()];
                if when_ready {
                    args.push("--auto");
                }
            }
            Host::GitLab => {
                args = vec!["mr", "merge", &n, "--yes"];
                if method != Method::Merge {
                    args.push(method.flag());
                }
                args.push(if when_ready {
                    "--auto-merge=true"
                } else {
                    "--auto-merge=false"
                });
            }
        }
        self.ask(&args, None).await.map(drop)
    }

    /// Takes back "merge when ready".
    pub async fn hold(&self, number: u64) -> Result<(), Trouble> {
        let n = number.to_string();
        match self.host {
            Host::GitHub => self.ask(&["pr", "merge", &n, "--disable-auto"], None).await,
            Host::GitLab => {
                let path =
                    format!("projects/:id/merge_requests/{n}/cancel_merge_when_pipeline_succeeds");
                self.ask(&["api", "-X", "POST", &path], None).await
            }
        }
        .map(drop)
    }

    /// The open ones; with `query`, those the service finds, closed ones
    /// too.
    pub async fn issues(&self, query: Option<&str>) -> Result<Vec<Issue>, Trouble> {
        if let Some(n) = query.and_then(|q| number(q).ok()) {
            return Ok(vec![self.issue(&n).await?]);
        }
        let mut args = match self.host {
            Host::GitHub => vec!["issue", "list", "--limit", "100", "--json", ISSUE_FIELDS],
            Host::GitLab => vec!["issue", "list", "--per-page", "100", "--output", "json"],
        };
        let search = query.map(|q| format!("--search={q}"));
        if let Some(s) = &search {
            args.extend([self.all(), s]);
        }
        let v = self.json(&args).await?;
        let read = match self.host {
            Host::GitHub => github_issue,
            Host::GitLab => gitlab_issue,
        };
        Ok(v.as_array().into_iter().flatten().map(read).collect())
    }

    pub async fn issue(&self, key: &str) -> Result<Issue, Trouble> {
        let key = number(key)?;
        match self.host {
            Host::GitHub => Ok(github_issue(
                &self
                    .json(&["issue", "view", &key, "--json", ISSUE_FIELDS])
                    .await?,
            )),
            Host::GitLab => Ok(gitlab_issue(
                &self
                    .json(&["issue", "view", &key, "--output", "json"])
                    .await?,
            )),
        }
    }

    /// Comments on issues and pull requests changed since `at`, oldest
    /// first. GitHub only.
    pub(crate) async fn comments_since(
        &self,
        at: &str,
    ) -> Result<Vec<crate::channels::Comment>, Trouble> {
        let path = format!(
            "repos/{{owner}}/{{repo}}/issues/comments?sort=created&direction=asc&per_page=100&since={at}"
        );
        let v = self.json(&["api", "--method", "GET", &path]).await?;
        Ok(v.as_array()
            .into_iter()
            .flatten()
            .filter(|c| c["user"]["type"] != "Bot")
            .filter_map(|c| {
                Some(crate::channels::Comment {
                    id: c["id"].as_u64()?,
                    at: c["created_at"].as_str()?.to_owned(),
                    login: c["user"]["login"].as_str()?.to_owned(),
                    body: c["body"].as_str().unwrap_or_default().to_owned(),
                    issue: c["issue_url"].as_str()?.rsplit('/').next()?.to_owned(),
                })
            })
            .collect())
    }

    pub async fn comment(&self, key: &str, body: &str) -> Result<(), Trouble> {
        let key = number(key)?;
        match self.host {
            Host::GitHub => {
                self.ask(&["issue", "comment", &key, "--body-file", "-"], Some(body))
                    .await
            }
            Host::GitLab => {
                self.ask(&["issue", "note", &key, &format!("--message={body}")], None)
                    .await
            }
        }
        .map(drop)
    }

    /// `open` or `closed`, the only states these issues have.
    pub async fn move_issue(&self, key: &str, state: &str) -> Result<(), Trouble> {
        let key = number(key)?;
        let verb = match state.to_ascii_lowercase().as_str() {
            "closed" | "close" | "done" => "close",
            "open" | "reopen" => "reopen",
            _ => {
                return Err(Trouble::other(
                    self.which().name(),
                    "an issue here is open or closed",
                ));
            }
        };
        self.ask(&["issue", verb, &key], None).await.map(drop)
    }

    /// GitHub Projects of `owner` (`@me` for the user's own).
    pub async fn boards(&self, owner: &str) -> Result<Vec<Board>, Trouble> {
        self.only_github("Projects")?;
        let owner = plain("an owner", owner)?;
        let v = self
            .json(&["project", "list", "--owner", owner, "--format", "json"])
            .await?;
        Ok(v["projects"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|p| Board {
                number: p["number"].as_u64().unwrap_or(0),
                title: text(p, "title"),
                url: text(p, "url"),
            })
            .collect())
    }

    pub async fn cards(&self, owner: &str, board: u64) -> Result<Vec<Card>, Trouble> {
        self.only_github("Projects")?;
        let owner = plain("an owner", owner)?;
        let n = board.to_string();
        let v = self
            .json(&[
                "project",
                "item-list",
                &n,
                "--owner",
                owner,
                "--format",
                "json",
                "--limit",
                "200",
            ])
            .await?;
        Ok(v["items"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|i| Card {
                id: text(i, "id"),
                title: i["title"]
                    .as_str()
                    .or_else(|| i["content"]["title"].as_str())
                    .unwrap_or_default()
                    .to_owned(),
                status: text(i, "status"),
                url: i["content"]["url"].as_str().map(str::to_owned),
            })
            .collect())
    }

    /// The board's status field, and its values in the board's order.
    pub async fn columns(&self, owner: &str, board: u64) -> Result<(String, Vec<Column>), Trouble> {
        self.only_github("Projects")?;
        let owner = plain("an owner", owner)?;
        let n = board.to_string();
        let v = self
            .json(&[
                "project",
                "field-list",
                &n,
                "--owner",
                owner,
                "--format",
                "json",
                "--limit",
                "100",
            ])
            .await?;
        let mut all = v["fields"].as_array().into_iter().flatten();
        let status = all
            .find(|f| {
                f["name"]
                    .as_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case("status"))
            })
            .ok_or_else(|| Trouble::other("gh", "that project has no field named Status"))?;
        let columns = status["options"].as_array().into_iter().flatten();
        let columns = columns.map(|o| Column {
            id: text(o, "id"),
            name: text(o, "name"),
        });
        Ok((text(status, "id"), columns.collect()))
    }

    /// Puts a card of a board into the column of that name.
    pub async fn move_card(
        &self,
        owner: &str,
        board: u64,
        card: &str,
        to: &str,
    ) -> Result<(), Trouble> {
        let card = plain("a card", card)?;
        let (field, columns) = self.columns(owner, board).await?;
        let column = columns
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(to))
            .ok_or_else(|| {
                let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
                let m = format!("{to:?} is not a column here: {}", names.join(", "));
                Trouble::other("gh", m)
            })?;
        let n = board.to_string();
        let v = self
            .json(&["project", "view", &n, "--owner", owner, "--format", "json"])
            .await?;
        // By their ids: older versions of `gh` know no names here.
        let args = [
            "project",
            "item-edit",
            "--id",
            card,
            "--project-id",
            &text(&v, "id"),
            "--field-id",
            &field,
            "--single-select-option-id",
            &column.id,
        ];
        self.ask(&args, None).await.map(drop)
    }

    pub(crate) fn only_github(&self, what: &str) -> Result<(), Trouble> {
        if self.host == Host::GitHub {
            Ok(())
        } else {
            Err(Trouble::other(
                "glab",
                format!("{what} are GitHub's; this project is on GitLab"),
            ))
        }
    }
}

fn number(key: &str) -> Result<String, Trouble> {
    let k = key.trim_start_matches('#');
    if !k.is_empty() && k.len() < 12 && k.bytes().all(|b| b.is_ascii_digit()) {
        Ok(k.to_owned())
    } else {
        Err(Trouble::other(
            "git",
            format!("{key:?} is not an issue number"),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whose_a_repository_is() {
        let of = |u| Host::owner_of(u);
        assert_eq!(
            of("https://github.com/ann/shop.git").as_deref(),
            Some("ann")
        );
        assert_eq!(of("git@github.com:ann-co/shop").as_deref(), Some("ann-co"));
        let port = "ssh://git@ssh.github.com:443/ann/shop.git";
        assert_eq!(of(port).as_deref(), Some("ann"));
        let with = "https://user:word@github.com/ann/shop";
        assert_eq!(of(with).as_deref(), Some("ann"));
        assert_eq!(of("shop"), None);
    }

    fn pull(number: u64, head: &str, base: &str) -> Pull {
        Pull {
            number,
            title: String::new(),
            body: String::new(),
            url: String::new(),
            state: "open".into(),
            draft: false,
            head: head.into(),
            base: base.into(),
            author: String::new(),
            review: None,
            mergeable: None,
            auto_merge: false,
            merged_at: None,
            checks: Vec::new(),
        }
    }

    #[test]
    fn a_stack_is_read_from_its_bases_and_a_loop_ends() {
        let open = [
            pull(3, "c", "b"),
            pull(1, "a", "main"),
            pull(9, "other", "main"),
            pull(2, "b", "a"),
        ];
        let n = |b: &str| stack(&open, b).iter().map(|p| p.number).collect::<Vec<_>>();
        assert_eq!(n("b"), [1, 2, 3]);
        assert_eq!(n("a"), [1, 2, 3]);
        assert_eq!(n("other"), [9]);
        assert!(n("none").is_empty());
        let ring = [pull(1, "x", "y"), pull(2, "y", "x")];
        assert_eq!(stack(&ring, "x").len(), 2);
    }

    #[test]
    fn the_service_is_known_from_the_remote_s_server_only() {
        for (u, want) in [
            ("https://github.com/a/b.git", Some(Host::GitHub)),
            ("git@github.com:a/b.git", Some(Host::GitHub)),
            ("ssh://git@gitlab.example.com:22/a/b", Some(Host::GitLab)),
            ("https://example.com/github/b", None),
            ("https://user@gitlab.com/a/b", Some(Host::GitLab)),
        ] {
            assert_eq!(Host::of_remote(u), want, "{u}");
        }
    }
}
