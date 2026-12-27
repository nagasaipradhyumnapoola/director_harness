//! Looking through a pull request and saying what one thinks of it (parity
//! row O-F05, ADR-095).

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::forge::{Forge, Host, Pull, gitlab_pull};
use crate::trouble::Trouble;

/// So many files at once, and so many times that.
const PAGE: usize = 100;
const PAGES: usize = 10;

const FILES: &str = "query($owner: String!, $name: String!, $number: Int!, $after: String) {
  repository(owner: $owner, name: $name) { pullRequest(number: $number) {
    id headRefOid viewerDidAuthor viewerLatestReview { state }
    files(first: 100, after: $after) {
      nodes { path additions deletions viewerViewedState }
      pageInfo { hasNextPage endCursor } } } } }";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Seen {
    pub path: String,
    pub added: u64,
    pub removed: u64,
    /// Whether the user has marked it so; GitLab keeps that in its page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub viewed: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Look {
    pub pull: Pull,
    /// The commit that was looked at, which a review is about.
    pub commit: String,
    /// The user's own, which nobody approves for themself.
    pub mine: bool,
    /// What the user said of it last.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub said: Option<String>,
    pub files: Vec<Seen>,
    /// There are more files than were read.
    pub more: bool,
    /// The changes, as git writes them.
    pub patch: String,
    /// Why there are none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Comment,
    Approve,
    RequestChanges,
}

/// Something said about one line.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct OnLine {
    pub path: String,
    pub line: u32,
    /// It is a line that was taken out.
    #[serde(default)]
    pub old: bool,
    pub body: String,
}

fn text(v: &Value, key: &str) -> String {
    v[key].as_str().unwrap_or_default().to_owned()
}

/// GitLab gives a file's hunks alone; this puts git's lines before them.
fn whole(v: &Value) -> String {
    let (old, new) = (text(v, "old_path"), text(v, "new_path"));
    let is = |k: &str| v[k].as_bool().unwrap_or(false);
    let from = if is("new_file") {
        "/dev/null".into()
    } else {
        format!("a/{old}")
    };
    let to = if is("deleted_file") {
        "/dev/null".into()
    } else {
        format!("b/{new}")
    };
    let diff = text(v, "diff");
    let end = if diff.is_empty() || diff.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    format!("diff --git a/{old} b/{new}\n--- {from}\n+++ {to}\n{diff}{end}")
}

fn counted(v: &Value) -> Seen {
    let diff = text(v, "diff");
    let n = |c: char| diff.lines().filter(|l| l.starts_with(c)).count() as u64;
    Seen {
        path: text(
            v,
            if v["deleted_file"] == true {
                "old_path"
            } else {
                "new_path"
            },
        ),
        added: n('+'),
        removed: n('-'),
        viewed: None,
    }
}

fn moved(on: &str) -> Trouble {
    Trouble::other(on, "New commits came since you looked at it.")
        .fix("Look at it again, then send your review.")
}

impl Forge<'_> {
    /// The pull request, its files and their changes.
    pub async fn look(&self, number: u64) -> Result<Look, Trouble> {
        match self.host {
            Host::GitHub => self.look_github(number).await,
            Host::GitLab => self.look_gitlab(number).await,
        }
    }

    async fn look_github(&self, number: u64) -> Result<Look, Trouble> {
        let n = number.to_string();
        let diff = ["pr", "diff", &n, "--color", "never"];
        let (pull, (about, files, more), patch) = tokio::join!(
            self.pull(Some(&n)),
            async {
                match self.files_github(number).await {
                    Ok((a, f, m)) => (Ok(a), f, m),
                    Err(e) => (Err(e), Vec::new(), false),
                }
            },
            // Refused by GitHub when it is very large.
            self.ask(&diff, None)
        );
        let (pull, about) = (pull?, about?);
        let (patch, problem) = match patch {
            Ok(p) => (p, None),
            Err(t) => (String::new(), Some(t.to_string())),
        };
        Ok(Look {
            pull,
            commit: text(&about, "headRefOid"),
            mine: about["viewerDidAuthor"] == true,
            said: about["viewerLatestReview"]["state"]
                .as_str()
                .map(|s| s.to_ascii_lowercase().replace('_', " ")),
            files,
            more,
            patch,
            problem,
        })
    }

    async fn files_github(&self, number: u64) -> Result<(Value, Vec<Seen>, bool), Trouble> {
        let number = format!("number={number}");
        let (mut files, mut after) = (Vec::new(), "after=null".to_owned());
        let mut page = 0;
        loop {
            let args = [
                "api",
                "graphql",
                "-F",
                "owner={owner}",
                "-F",
                "name={repo}",
                "-F",
                &number,
                "-F",
                &after,
                "-F",
                "query=@-",
            ];
            let mut v = self.answer(&args, Some(FILES)).await?;
            let p = v["data"]["repository"]["pullRequest"].take();
            files.extend(
                p["files"]["nodes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|f| Seen {
                        path: text(f, "path"),
                        added: f["additions"].as_u64().unwrap_or(0),
                        removed: f["deletions"].as_u64().unwrap_or(0),
                        viewed: Some(f["viewerViewedState"] == "VIEWED"),
                    }),
            );
            page += 1;
            let next = &p["files"]["pageInfo"];
            let more = next["hasNextPage"] == true;
            match next["endCursor"].as_str() {
                Some(c) if more && page < PAGES => after = format!("after={c}"),
                _ => return Ok((p, files, more)),
            }
        }
    }

    async fn look_gitlab(&self, number: u64) -> Result<Look, Trouble> {
        let at = format!("projects/:id/merge_requests/{number}");
        let approvals = format!("{at}/approvals");
        let n = number.to_string();
        let view = ["mr", "view", &n, "--output", "json"];
        let (user, approved) = (["api", "user"], ["api", approvals.as_str()]);
        let (v, me, a) = tokio::try_join!(
            self.answer(&view, None),
            self.answer(&user, None),
            self.answer(&approved, None)
        )?;
        let (mut files, mut patch, mut more) = (Vec::new(), String::new(), false);
        for page in 1..=PAGES {
            let path = format!("{at}/diffs?per_page={PAGE}&page={page}");
            let d = self.answer(&["api", &path], None).await?;
            let all = d.as_array().map(Vec::as_slice).unwrap_or_default();
            for f in all {
                patch.push_str(&whole(f));
                files.push(counted(f));
            }
            more = all.len() == PAGE;
            if !more {
                break;
            }
        }
        Ok(Look {
            mine: v["author"]["username"] == me["username"],
            pull: gitlab_pull(&v),
            commit: text(&v, "sha"),
            said: (a["user_has_approved"] == true).then(|| "approved".into()),
            files,
            more,
            patch,
            problem: None,
        })
    }

    /// Sends a review of `commit`, which must still be the newest.
    pub async fn review(
        &self,
        number: u64,
        commit: &str,
        verdict: Verdict,
        body: &str,
        lines: &[OnLine],
    ) -> Result<(), Trouble> {
        let (on, body) = (self.which().name(), body.trim());
        let bare = body.is_empty() && lines.is_empty();
        if verdict == Verdict::RequestChanges && body.is_empty()
            || bare && verdict != Verdict::Approve
        {
            return Err(Trouble::other(
                on,
                "Say in a few words what you think of it.",
            ));
        }
        if commit.is_empty() || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Trouble::other(on, "that is not a commit"));
        }
        let n = number.to_string();
        if self.host == Host::GitLab {
            return self.review_gitlab(&n, commit, verdict, body, lines).await;
        }
        let v = self
            .answer(&["pr", "view", &n, "--json", "headRefOid"], None)
            .await?;
        if v["headRefOid"] != commit {
            return Err(moved(on));
        }
        let about: Vec<Value> = lines
            .iter()
            .map(|l| {
                json!({"path": l.path, "line": l.line, "body": l.body,
                       "side": if l.old { "LEFT" } else { "RIGHT" }})
            })
            .collect();
        let sent = json!({
            "commit_id": commit,
            "event": match verdict {
                Verdict::Comment => "COMMENT",
                Verdict::Approve => "APPROVE",
                Verdict::RequestChanges => "REQUEST_CHANGES",
            },
            "body": body,
            "comments": about,
        });
        let path = format!("repos/{{owner}}/{{repo}}/pulls/{n}/reviews");
        let args = ["api", "--method", "POST", &path, "--input", "-"];
        self.ask(&args, Some(&sent.to_string())).await.map(drop)
    }

    async fn review_gitlab(
        &self,
        n: &str,
        commit: &str,
        verdict: Verdict,
        body: &str,
        lines: &[OnLine],
    ) -> Result<(), Trouble> {
        if verdict == Verdict::RequestChanges {
            let m = "GitLab takes a request for changes only on its own page.";
            return Err(Trouble::other("glab", m).fix("Send it as a comment, or open the page."));
        }
        if !lines.is_empty() {
            let m = "Comments on lines are for GitHub.";
            return Err(Trouble::other("glab", m));
        }
        if verdict == Verdict::Approve {
            // GitLab itself refuses when that is no longer the newest.
            let path = format!("projects/:id/merge_requests/{n}/approve?sha={commit}");
            self.ask(&["api", "--method", "POST", &path], None).await?;
        }
        if !body.is_empty() {
            let m = format!("--message={body}");
            self.ask(&["mr", "note", n, &m], None).await?;
        }
        Ok(())
    }

    /// Marks a file as viewed, or takes that back. GitHub only.
    pub async fn viewed(&self, number: u64, path: &str, on: bool) -> Result<(), Trouble> {
        self.only_github("Viewed files")?;
        let n = number.to_string();
        let v = self
            .answer(&["pr", "view", &n, "--json", "id"], None)
            .await?;
        let verb = if on {
            "markFileAsViewed"
        } else {
            "unmarkFileAsViewed"
        };
        let query = format!(
            "mutation($id: ID!, $path: String!) {{ \
             {verb}(input: {{pullRequestId: $id, path: $path}}) {{ clientMutationId }} }}"
        );
        let sent = json!({"query": query, "variables": {"id": v["id"], "path": path}});
        let args = ["api", "graphql", "--input", "-"];
        self.ask(&args, Some(&sent.to_string())).await.map(drop)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_from_gitlab_reads_like_one_from_git() {
        let v = json!({"old_path": "a.txt", "new_path": "a.txt", "deleted_file": true,
                       "diff": "@@ -1,2 +0,0 @@\n-one\n-two"});
        let all =
            "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-one\n-two\n";
        assert_eq!(whole(&v), all);
        let s = counted(&v);
        assert_eq!((s.path.as_str(), s.added, s.removed), ("a.txt", 0, 2));
        let v = json!({"old_path": "b", "new_path": "b", "new_file": true, "diff": ""});
        assert!(whole(&v).contains("--- /dev/null\n+++ b/b\n"));
    }
}
