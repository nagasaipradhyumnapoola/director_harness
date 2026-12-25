//! The Git side of a project (parity row O-F04): what changed, staging,
//! committing, pushing, the graph of commits, and conflicts.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::{DateTime, Utc};
use director_tools::diff::{GIT_AGAIN, git_met_another};
use serde::Serialize;

use crate::Programs;
use crate::program::{Ran, Which, run_with};
use crate::trouble::{Kind, Trouble};

const LOCAL: Duration = Duration::from_secs(120);
const REMOTE: Duration = Duration::from_secs(600);
/// A commit runs the repository's hooks, which may run its tests.
const HOOKS: Duration = Duration::from_secs(1800);
/// A diff longer than this is cut.
const MAX_DIFF: usize = 2_000_000;
/// The largest file compared as a picture or a page.
const MAX_BLOB: usize = 16 * 1024 * 1024;

pub struct Git<'a> {
    pub programs: &'a Programs,
    pub repo: &'a Path,
}

/// Lines of a file that one commit wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Blamed {
    /// The first of them, counted from 1.
    pub line: u32,
    pub lines: u32,
    /// Nothing for lines that are not committed yet.
    pub commit: Option<String>,
    pub by: String,
    pub at: Option<DateTime<Utc>>,
    pub summary: String,
}

/// Reads `git blame --porcelain`: each line comes as its commit and place,
/// then what is known of the commit the first time it is named, then its
/// text after a tab.
fn blamed(out: &str) -> Vec<Blamed> {
    #[derive(Clone, Default)]
    struct About {
        by: String,
        at: Option<DateTime<Utc>>,
        summary: String,
    }
    let mut known = std::collections::HashMap::<&str, About>::new();
    let mut all = Vec::<Blamed>::new();
    let mut now = ("", 0u32);
    for l in out.lines() {
        let (word, rest) = l.split_once(' ').unwrap_or((l, ""));
        if l.starts_with('\t') {
            let (id, line) = now;
            let commit = id.bytes().any(|b| b != b'0').then(|| id.to_owned());
            if let Some(last) = all.last_mut()
                && last.commit == commit
                && last.line + last.lines == line
            {
                last.lines += 1;
                continue;
            }
            let a = known.get(id).cloned().unwrap_or_default();
            let new = commit.is_none();
            all.push(Blamed {
                line,
                lines: 1,
                commit,
                by: a.by,
                at: a.at.filter(|_| !new),
                summary: if new { String::new() } else { a.summary },
            });
        } else if word.len() >= 40 && word.bytes().all(|b| b.is_ascii_hexdigit()) {
            let line = rest.split(' ').nth(1).and_then(|n| n.parse().ok());
            now = (word, line.unwrap_or(0));
            known.entry(word).or_default();
        } else if let Some(a) = known.get_mut(now.0) {
            match word {
                "author" => a.by = rest.to_owned(),
                "author-time" => {
                    a.at = rest
                        .parse()
                        .ok()
                        .and_then(|t| DateTime::from_timestamp(t, 0));
                }
                "summary" => a.summary = rest.to_owned(),
                _ => {}
            }
        }
    }
    all
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Change {
    pub path: String,
    /// The old name of a renamed or copied file.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// `added`, `modified`, `deleted`, `renamed`, `copied` or `type`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub staged: Option<&'static str>,
    /// The same, or `untracked`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unstaged: Option<&'static str>,
    pub conflict: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Status {
    /// `None` with a detached HEAD.
    pub branch: Option<String>,
    /// `None` before the first commit.
    pub head: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// `merge`, `rebase`, `cherry-pick` or `revert`, when one is under way.
    pub operation: Option<&'static str>,
    pub changes: Vec<Change>,
}

fn word(c: u8) -> Option<&'static str> {
    Some(match c {
        b'A' => "added",
        b'M' => "modified",
        b'D' => "deleted",
        b'R' => "renamed",
        b'C' => "copied",
        b'T' => "type",
        _ => return None,
    })
}

/// Reads `git status --porcelain=v2 --branch -z`.
fn parse_status(out: &[u8]) -> Status {
    let mut s = Status::default();
    let text = String::from_utf8_lossy(out);
    let mut parts = text.split('\0');
    while let Some(line) = parts.next() {
        if let Some(h) = line.strip_prefix("# ") {
            match h.split_once(' ') {
                Some(("branch.oid", o)) if o != "(initial)" => s.head = Some(o.to_owned()),
                Some(("branch.head", b)) if b != "(detached)" => s.branch = Some(b.to_owned()),
                Some(("branch.upstream", u)) => s.upstream = Some(u.to_owned()),
                Some(("branch.ab", ab)) => {
                    for n in ab.split(' ') {
                        if let Some(a) = n.strip_prefix('+') {
                            s.ahead = a.parse().unwrap_or(0);
                        } else if let Some(b) = n.strip_prefix('-') {
                            s.behind = b.parse().unwrap_or(0);
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        let Some((kind, rest)) = line.split_once(' ') else {
            continue;
        };
        // Fields before the path: 7 for a change, 8 for a rename, 9 for a
        // conflict. The path itself may hold spaces.
        let (fields, conflict) = match kind {
            "1" => (7, false),
            "2" => (8, false),
            "u" => (9, true),
            "?" => {
                s.changes.push(Change {
                    path: rest.to_owned(),
                    from: None,
                    staged: None,
                    unstaged: Some("untracked"),
                    conflict: false,
                });
                continue;
            }
            _ => continue,
        };
        let Some(path) = rest.splitn(fields + 1, ' ').nth(fields) else {
            continue;
        };
        let xy = rest.as_bytes();
        let from = (kind == "2")
            .then(|| parts.next().map(str::to_owned))
            .flatten();
        s.changes.push(Change {
            path: path.to_owned(),
            from,
            staged: if conflict { None } else { word(xy[0]) },
            unstaged: if conflict {
                Some("modified")
            } else {
                xy.get(1).copied().and_then(word)
            },
            conflict,
        });
    }
    s.changes.sort_by(|a, b| a.path.cmp(&b.path));
    s
}

/// `path` as named from the folder `prefix` (`app/`), both from the top of
/// the repository: a project may be a folder in a larger one.
fn from_folder(prefix: &str, path: &str) -> String {
    let mut up: Vec<&str> = prefix.split('/').filter(|p| !p.is_empty()).collect();
    let mut rest = path;
    let mut same = 0;
    for dir in &up {
        match rest.strip_prefix(dir).and_then(|r| r.strip_prefix('/')) {
            Some(r) => {
                rest = r;
                same += 1;
            }
            None => break,
        }
    }
    up.drain(..same);
    format!("{}{rest}", "../".repeat(up.len()))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Commit {
    pub id: String,
    pub parents: Vec<String>,
    pub author: String,
    pub at: Option<DateTime<Utc>>,
    pub subject: String,
    /// Branches and tags that point at it.
    pub refs: Vec<String>,
}

/// Which side of a conflict to keep.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// This branch's file.
    Ours,
    /// The other branch's file.
    Theirs,
    /// The file as it is now: the user edited it.
    Edited,
}

impl Side {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "ours" => Some(Self::Ours),
            "theirs" => Some(Self::Theirs),
            "edited" => Some(Self::Edited),
            _ => None,
        }
    }
}

/// Commands that read or write the files or the index, and so would run a
/// filter program the repository's configuration names.
const TOUCHES_FILES: &[&str] = &[
    "status",
    "blame",
    "diff",
    "add",
    "reset",
    "checkout",
    "rm",
    "commit",
    "pull",
    "merge",
    "rebase",
    "cherry-pick",
    "revert",
    "stash",
];
/// Commands that reach the remote because the user asked for it.
const REMOTE_ONES: &[&str] = &["fetch", "pull", "push", "ls-remote"];

impl Git<'_> {
    async fn raw(
        &self,
        args: &[&str],
        input: Option<&str>,
        limit: Duration,
    ) -> Result<Ran, Trouble> {
        self.raw_with(args, input, limit, &[]).await
    }

    /// Every git command goes through here, and so through its checks.
    async fn raw_with(
        &self,
        args: &[&str],
        input: Option<&str>,
        limit: Duration,
        more: &[(&str, &str)],
    ) -> Result<Ran, Trouble> {
        // Not the repository's own monitor: it would be a program it names.
        // And a path is that path, whatever `*` or `:(top)` is in its name.
        let mut all = vec!["-c", "core.fsmonitor=false", "--literal-pathspecs"];
        let command = args.iter().find(|a| !a.starts_with('-')).copied();
        // Staging is no reason to run a hook; git has one for every change of
        // the index.
        if command.is_some_and(|c| c == "add" || c == "reset") {
            all.extend(["-c", "core.hooksPath=/dev/null"]);
        }
        all.extend(args);
        if command.is_some_and(|c| TOUCHES_FILES.contains(&c)) {
            self.safe_to_read().await?;
        }
        // A partial clone fetches what it lacks with a program its
        // configuration names. Only a command meant to reach the remote may.
        let mut env = more.to_vec();
        if !command.is_some_and(|c| REMOTE_ONES.contains(&c)) {
            env.push(("GIT_NO_LAZY_FETCH", "1"));
        }
        // Agents that work side by side often write the same content at the
        // same moment.
        let mut again = GIT_AGAIN.into_iter();
        loop {
            let r = run_with(
                self.programs,
                Which::Git,
                self.repo,
                &all,
                input,
                limit,
                &env,
            )
            .await?;
            match again.next() {
                Some(wait) if !r.ok && git_met_another(&r.stderr) => {
                    tokio::time::sleep(wait).await;
                }
                _ => return Ok(r),
            }
        }
    }

    /// Looking at a folder must not run what is in it. A clone never brings
    /// filter programs along, but a copied `.git` folder can.
    async fn safe_to_read(&self) -> Result<(), Trouble> {
        Self::no_filters(self.repo).await
    }

    /// The same for the submodules at or under `paths`: staging one makes
    /// git look at its files, and those of the submodules in it, each with
    /// its own configuration.
    async fn safe_submodules(&self, paths: &[String]) -> Result<(), Trouble> {
        let mut at = 0;
        while at < paths.len() {
            // As many as fit a command line on Windows.
            let mut size = 0;
            let n = paths[at..]
                .iter()
                .take_while(|p| {
                    size += p.len() + 3;
                    size < 20_000
                })
                .count()
                .max(1);
            for sub in self.submodules(&paths[at..at + n]).await? {
                self.safe_inside(sub, 0).await?;
            }
            at += n;
        }
        Ok(())
    }

    /// The checked-out submodules at or under `paths`, or all of them.
    /// Git says which: it reads a path here as it does in `git add`.
    async fn submodules(&self, paths: &[String]) -> Result<Vec<PathBuf>, Trouble> {
        let mut args = vec!["ls-files", "--stage", "-z", "--"];
        args.extend(paths.iter().map(String::as_str));
        let out = self.ask(&args, LOCAL).await?;
        Ok(out
            .split('\0')
            .filter(|l| l.starts_with("160000 "))
            .filter_map(|l| Some(self.repo.join(l.split_once('\t')?.1)))
            // One that cannot be looked at counts as there.
            .filter(|p| p.join(".git").try_exists().unwrap_or(true))
            .collect())
    }

    async fn safe_inside(&self, sub: PathBuf, depth: u8) -> Result<(), Trouble> {
        if depth > 8 {
            return Err(Trouble::other(
                "git",
                "The submodules are nested too deep to check.",
            ));
        }
        Self::no_filters(&sub).await?;
        let git = Git {
            programs: self.programs,
            repo: &sub,
        };
        for s in git.submodules(&[]).await? {
            Box::pin(self.safe_inside(s, depth + 1)).await?;
        }
        Ok(())
    }

    async fn no_filters(repo: &Path) -> Result<(), Trouble> {
        let named = director_tools::repo_filter_drivers(repo)
            .await
            .map_err(|e| Trouble::read("git", &e))?;
        if named.is_empty() {
            return Ok(());
        }
        Err(Trouble::new(
            Kind::Other,
            "git",
            format!(
                "This repository's own configuration names programs to run on its files ({}), so \
                 Director does not read its changes.",
                named.join(", ")
            ),
        )
        .fix("If you set them, move them to your configuration with `git config --global`."))
    }

    async fn ask(&self, args: &[&str], limit: Duration) -> Result<String, Trouble> {
        let r = self.raw(args, None, limit).await?;
        if r.ok {
            Ok(r.text())
        } else {
            // A hook prints why on either stream.
            let said = if r.stderr.trim().is_empty() {
                r.text()
            } else {
                r.stderr
            };
            Err(Trouble::read("git", &said))
        }
    }

    pub async fn status(&self) -> Result<Status, Trouble> {
        let r = self
            .raw(
                &[
                    "--no-optional-locks",
                    "status",
                    "--porcelain=v2",
                    "--branch",
                    "--untracked-files=all",
                    // Git would look inside them with their configuration.
                    "--ignore-submodules=dirty",
                    "-z",
                ],
                None,
                LOCAL,
            )
            .await?;
        if !r.ok {
            return Err(Trouble::read("git", &r.stderr));
        }
        let mut s = parse_status(&r.stdout);
        let at = self
            .ask(&["rev-parse", "--absolute-git-dir", "--show-prefix"], LOCAL)
            .await?;
        let mut at = at.lines();
        let dir = Path::new(at.next().unwrap_or_default());
        if let Some(prefix) = at.next().filter(|p| !p.is_empty()) {
            for c in &mut s.changes {
                c.path = from_folder(prefix, &c.path);
                c.from = c.from.as_deref().map(|f| from_folder(prefix, f));
            }
        }
        s.operation = [
            ("rebase-merge", "rebase"),
            ("rebase-apply", "rebase"),
            ("MERGE_HEAD", "merge"),
            ("CHERRY_PICK_HEAD", "cherry-pick"),
            ("REVERT_HEAD", "revert"),
        ]
        .into_iter()
        .find(|(f, _)| dir.join(f).exists())
        .map(|(_, op)| op);
        Ok(s)
    }

    /// The diff of what is staged, or of what is not; of one file or all. A
    /// new file that is not staged is shown when it is asked for by name.
    pub async fn diff(
        &self,
        path: Option<&str>,
        staged: bool,
        ignore_space: bool,
    ) -> Result<String, Trouble> {
        let mut args = vec!["diff", "--no-ext-diff", "--no-textconv", "--no-color"];
        if let Some(p) = path.filter(|_| !staged) {
            // Only what git itself lists: `--no-index` reads any file.
            let new = self
                .ask(
                    &["ls-files", "--others", "--exclude-standard", "--", p],
                    LOCAL,
                )
                .await?;
            if !new.trim().is_empty() && !p.ends_with('/') {
                args.extend(["--no-index", "--", "/dev/null", p]);
                // It answers 1 when the two differ, which they do.
                let r = self.raw(&args, None, LOCAL).await?;
                return Ok(director_tools::bound(&r.text(), MAX_DIFF).0);
            }
        }
        args.push("--ignore-submodules=dirty");
        if staged {
            args.push("--cached");
        }
        if ignore_space {
            args.push("-w");
        }
        args.push("--");
        args.extend(path);
        let text = self.ask(&args, LOCAL).await?;
        Ok(director_tools::bound(&text, MAX_DIFF).0)
    }

    /// A file as last committed, or with `staged` as it is staged; `None`
    /// when it was not there. For comparing pictures and pages.
    pub async fn blob(&self, path: &str, staged: bool) -> Result<Option<Vec<u8>>, Trouble> {
        let name = format!("{}:./{path}", if staged { "" } else { "HEAD" });
        let size = self.raw(&["cat-file", "-s", &name], None, LOCAL).await?;
        if !size.ok {
            return Ok(None);
        }
        if size.text().trim().parse::<usize>().unwrap_or(usize::MAX) > MAX_BLOB {
            return Err(Trouble::other("git", "The file is too large to compare."));
        }
        let r = self.raw(&["cat-file", "blob", &name], None, LOCAL).await?;
        Ok(r.ok.then_some(r.stdout))
    }

    /// Who wrote the lines of a file as it is on disk, by git's history.
    /// Lines of the same commit that follow each other are one entry.
    pub async fn blame(&self, path: &str) -> Result<Vec<Blamed>, Trouble> {
        let args = ["blame", "--porcelain", "--no-textconv", "--", path];
        Ok(blamed(&self.ask(&args, LOCAL).await?))
    }

    /// Runs a command on `paths`, which go in through its input: a few
    /// hundred do not fit a command line on Windows.
    async fn on(&self, args: &[&str], paths: &[String]) -> Result<(), Trouble> {
        if paths.is_empty() {
            return Err(Trouble::other("git", "no files were named"));
        }
        let mut all = args.to_vec();
        all.extend(["--pathspec-from-file=-", "--pathspec-file-nul"]);
        let r = self.raw(&all, Some(&paths.join("\0")), LOCAL).await?;
        if r.ok {
            Ok(())
        } else {
            Err(Trouble::read("git", &r.stderr))
        }
    }

    pub async fn stage(&self, paths: &[String]) -> Result<(), Trouble> {
        self.safe_submodules(paths).await?;
        self.on(&["add", "-A"], paths).await
    }

    /// Stages files that [`Self::unsaved`] named, those that are gone too.
    pub(crate) async fn stage_unsaved(&self, paths: &[String]) -> Result<(), Trouble> {
        let left = self.to_add(paths, &[]).await?;
        if left.is_empty() {
            return Ok(());
        }
        self.stage(&left).await
    }

    /// `paths` without those that neither the folder nor the index has any
    /// more, as after `git rm`: their going is staged, and `git add` refuses
    /// to be told of them.
    async fn to_add(
        &self,
        paths: &[String],
        index: &[(&str, &str)],
    ) -> Result<Vec<String>, Trouble> {
        let gone: Vec<&str> = paths
            .iter()
            .map(String::as_str)
            .filter(|p| self.repo.join(p).symlink_metadata().is_err())
            .collect();
        let mut settled: HashSet<&str> = gone.iter().copied().collect();
        // A few at a time: Windows limits the length of a command line.
        for some in gone.chunks(50) {
            let mut args = vec!["ls-files", "-z", "--"];
            args.extend(some);
            let r = self.raw_with(&args, None, LOCAL, index).await?;
            if !r.ok {
                return Err(Trouble::read("git", &r.stderr));
            }
            for known in r.text().split('\0') {
                settled.remove(known);
            }
        }
        Ok(paths
            .iter()
            .filter(|p| !settled.contains(p.as_str()))
            .cloned()
            .collect())
    }

    pub async fn unstage(&self, paths: &[String]) -> Result<(), Trouble> {
        self.on(&["reset", "-q"], paths).await
    }

    /// Commits what is staged, with the repository's hooks. Returns its id.
    pub async fn commit(&self, message: &str) -> Result<String, Trouble> {
        if message.trim().is_empty() {
            return Err(Trouble::other("git", "the commit message is empty"));
        }
        let s = self.status().await?;
        if s.changes.iter().any(|c| c.conflict) {
            return Err(Trouble::new(
                Kind::Conflict,
                "git",
                "Some files still have conflicts.",
            ));
        }
        if s.operation.is_none() && s.changes.iter().all(|c| c.staged.is_none()) {
            return Err(Trouble::other("git", "nothing is staged"));
        }
        let r = self
            .raw(
                &["commit", "-q", "--cleanup=strip", "-F", "-"],
                Some(message),
                HOOKS,
            )
            .await?;
        if !r.ok {
            let said = format!("{}\n{}", r.stderr, r.text());
            return Err(Trouble::read("git", &said));
        }
        Ok(self
            .ask(&["rev-parse", "HEAD"], LOCAL)
            .await?
            .trim()
            .to_owned())
    }

    /// The branch a remote starts from, if git knows it (`main`).
    pub async fn default_branch(&self, remote: &str) -> Option<String> {
        let r = self
            .ask(
                &[
                    "symbolic-ref",
                    "-q",
                    "--short",
                    &format!("refs/remotes/{remote}/HEAD"),
                ],
                LOCAL,
            )
            .await
            .ok()?;
        r.trim()
            .strip_prefix(&format!("{remote}/"))
            .map(str::to_owned)
    }

    /// Every address a push to `remote` goes to, which need not be the one
    /// it is fetched from.
    async fn pushed_to(&self, remote: &str) -> Result<Vec<String>, Trouble> {
        let said = self
            .ask(&["remote", "get-url", "--push", "--all", remote], LOCAL)
            .await?;
        let all: Vec<String> = said.lines().map(str::to_owned).collect();
        for url in &all {
            // Asked by its address, git may rewrite it once more
            // (`url.<base>.insteadOf`) and so ask another server.
            let asked = self
                .ask(&["ls-remote", "--get-url", "--", url], LOCAL)
                .await?;
            if asked.trim_end_matches(['\r', '\n']) != url {
                return Err(Trouble::new(
                    Kind::Protected,
                    "git",
                    format!(
                        "The configuration rewrites the address {remote} is pushed to, so \
                         Director cannot ask it for its default branch and does not \
                         force-push."
                    ),
                ));
            }
        }
        if all.is_empty() {
            return Err(Trouble::other("git", format!("{remote} has no address.")));
        }
        Ok(all)
    }

    /// The default branch as the server itself says now. What this
    /// repository remembers of it may be missing or old, and a forced push
    /// must not guess.
    async fn default_on(&self, remote: &str) -> Result<String, Trouble> {
        let said = self
            .ask(&["ls-remote", "--symref", "--", remote, "HEAD"], REMOTE)
            .await?;
        said.lines()
            .find_map(|l| l.strip_prefix("ref: refs/heads/")?.strip_suffix("\tHEAD"))
            .map(str::to_owned)
            .ok_or_else(|| {
                Trouble::new(
                    Kind::Protected,
                    "git",
                    "The server does not say which branch is its default, so Director does \
                         not force-push.",
                )
            })
    }

    async fn remote(&self) -> Result<String, Trouble> {
        let all = self.ask(&["remote"], LOCAL).await?;
        let mut names = all.lines().map(str::trim).filter(|n| !n.is_empty());
        let first = names.next().map(str::to_owned);
        if first.as_deref() == Some("origin") || names.any(|n| n == "origin") {
            return Ok("origin".into());
        }
        first.ok_or_else(|| {
            Trouble::other("git", "The repository has no remote.")
                .fix("Add one with `git remote add origin <url>`.")
        })
    }

    /// `director.forge` of the repository, for a server whose name does not
    /// say what runs on it.
    pub(crate) async fn forge_setting(&self) -> Option<String> {
        let said = self
            .ask(&["config", "--get", "director.forge"], LOCAL)
            .await
            .ok()?;
        Some(said.trim().to_ascii_lowercase())
    }

    pub async fn remote_url(&self) -> Result<String, Trouble> {
        let r = self.remote().await?;
        Ok(self
            .ask(&["remote", "get-url", &r], LOCAL)
            .await?
            .trim()
            .to_owned())
    }

    pub async fn fetch(&self) -> Result<(), Trouble> {
        let r = self.remote().await?;
        self.ask(&["fetch", "--prune", "--", &r], REMOTE)
            .await
            .map(drop)
    }

    /// Brings the branch up to its upstream when it has nothing of its own.
    pub async fn pull(&self) -> Result<(), Trouble> {
        self.ask(&["pull", "--ff-only"], REMOTE).await.map(drop)
    }

    /// Pushes the branch to the branch of the same name, and follows it.
    ///
    /// `force` replaces what is there only if it is still what this
    /// repository last saw (`--force-with-lease`) and has been looked at
    /// here (`--force-if-includes`), and never on the default branch.
    pub async fn push(&self, force: bool) -> Result<String, Trouble> {
        let s = self.status().await?;
        let branch = s
            .branch
            .ok_or_else(|| Trouble::other("git", "HEAD is not on a branch"))?;
        let remote = self.remote().await?;
        let lease = format!("--force-with-lease=refs/heads/{branch}");
        let mut args = vec!["push", "-u"];
        if force {
            for url in self.pushed_to(&remote).await? {
                if self.default_on(&url).await? == branch {
                    return Err(Trouble::new(
                        Kind::Protected,
                        "git",
                        format!("{branch} is the default branch; Director does not force-push it."),
                    ));
                }
            }
            args.extend([lease.as_str(), "--force-if-includes"]);
        }
        let spec = format!("refs/heads/{branch}:refs/heads/{branch}");
        args.extend(["--", remote.as_str(), spec.as_str()]);
        self.ask(&args, REMOTE).await?;
        Ok(format!("{remote}/{branch}"))
    }

    /// The latest commits of every branch, newest first, children before
    /// their parents.
    pub async fn graph(&self, limit: u32) -> Result<Vec<Commit>, Trouble> {
        if self.status().await?.head.is_none() {
            return Ok(Vec::new());
        }
        let n = format!("-n{}", limit.clamp(1, 2000));
        let out = self
            .ask(
                &[
                    "log",
                    "--branches",
                    "--remotes",
                    "--tags",
                    "HEAD",
                    "--topo-order",
                    "--decorate=short",
                    "--no-show-signature",
                    &n,
                    "--format=%H%x1f%P%x1f%an%x1f%cI%x1f%D%x1f%s%x1e",
                ],
                LOCAL,
            )
            .await?;
        Ok(out
            .split('\u{1e}')
            .filter_map(|r| {
                let f: Vec<&str> = r.trim_start_matches(['\r', '\n']).split('\u{1f}').collect();
                let [id, parents, author, at, refs, subject] = f.as_slice() else {
                    return None;
                };
                Some(Commit {
                    id: (*id).to_owned(),
                    parents: parents.split_whitespace().map(str::to_owned).collect(),
                    author: (*author).to_owned(),
                    at: DateTime::parse_from_rfc3339(at)
                        .ok()
                        .map(|t| t.with_timezone(&Utc)),
                    refs: refs
                        .split(", ")
                        .filter(|r| !r.is_empty())
                        .map(str::to_owned)
                        .collect(),
                    subject: (*subject).to_owned(),
                })
            })
            .collect())
    }

    /// The commit `name` stands for.
    pub(crate) async fn commit_of(&self, name: &str) -> Result<String, Trouble> {
        let spec = format!("{name}^{{commit}}");
        let r = self
            .raw(&["rev-parse", "--verify", "-q", &spec], None, LOCAL)
            .await?;
        // With `-q` git says nothing when the name is all that is wrong.
        if r.ok {
            Ok(r.text().trim().to_owned())
        } else if r.stderr.trim().is_empty() {
            Err(Trouble::other("git", "The repository has no commit yet."))
        } else {
            Err(Trouble::read("git", &r.stderr))
        }
    }

    /// How many commits only `a` has, and only `b`.
    pub(crate) async fn apart(&self, a: &str, b: &str) -> Result<(u32, u32), Trouble> {
        let range = format!("{a}...{b}");
        let out = self
            .ask(&["rev-list", "--left-right", "--count", &range], LOCAL)
            .await?;
        let mut n = out.split_whitespace().map(|n| n.parse().unwrap_or(0));
        Ok((n.next().unwrap_or(0), n.next().unwrap_or(0)))
    }

    /// `paths` from the top of the repository, as seen from this folder.
    async fn seen_from_here(
        &self,
        paths: impl Iterator<Item = &str>,
    ) -> Result<Vec<String>, Trouble> {
        let prefix = self.ask(&["rev-parse", "--show-prefix"], LOCAL).await?;
        let prefix = prefix.trim_end_matches(['\r', '\n']);
        Ok(paths
            .filter(|p| !p.is_empty())
            .map(|p| from_folder(prefix, p))
            .collect())
    }

    /// The files `b` changed since it and `a` parted.
    pub(crate) async fn changed_since(&self, a: &str, b: &str) -> Result<Vec<String>, Trouble> {
        let range = format!("{a}...{b}");
        let args = [
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-renames",
            "--ignore-submodules=dirty",
            "--name-only",
            "-z",
            &range,
        ];
        let out = self.ask(&args, LOCAL).await?;
        self.seen_from_here(out.split('\0')).await
    }

    /// The files that differ from what is committed, without the new ones at
    /// or under `but`.
    pub(crate) async fn unsaved(&self, but: &[String]) -> Result<Vec<String>, Trouble> {
        let under = |p: &str| {
            but.iter().any(|b| {
                p.strip_prefix(b.trim_end_matches('/'))
                    .is_some_and(|r| r.is_empty() || r.starts_with('/'))
            })
        };
        let mut out = Vec::new();
        for c in self.status().await?.changes {
            if c.unstaged == Some("untracked") && under(&c.path) {
                continue;
            }
            out.extend(c.from);
            out.push(c.path);
        }
        Ok(out)
    }

    /// A commit of the files as they are now, new ones included. It is on no
    /// branch, and neither the files nor what is staged change. Without
    /// changes it is `HEAD` itself.
    ///
    /// New files at or under `but` are left out.
    pub(crate) async fn snapshot(&self, but: &[String]) -> Result<String, Trouble> {
        let head = self.commit_of("HEAD").await?;
        let paths = self.unsaved(but).await?;
        if paths.is_empty() {
            return Ok(head);
        }
        let dir = self
            .ask(&["rev-parse", "--absolute-git-dir"], LOCAL)
            .await?;
        let mut raw = [0u8; 8];
        getrandom::fill(&mut raw).map_err(|e| Trouble::other("git", e.to_string()))?;
        let name = format!("director-look-{:016x}", u64::from_ne_bytes(raw));
        let index = Path::new(dir.trim()).join(name);
        // Starting from what git knows of the files saves reading them all.
        let known = copy_index(&Path::new(dir.trim()).join("index"), &index).is_ok();
        let r = self.snapshot_in(&index, known, &head, &paths).await;
        let _ = std::fs::remove_file(&index);
        let _ = std::fs::remove_file(index.with_extension("lock"));
        r
    }

    async fn snapshot_in(
        &self,
        index: &Path,
        known: bool,
        head: &str,
        paths: &[String],
    ) -> Result<String, Trouble> {
        self.safe_submodules(paths).await?;
        let at = index.to_string_lossy();
        let own = [("GIT_INDEX_FILE", at.as_ref())];
        let add = ["add", "-A", "--pathspec-from-file=-", "--pathspec-file-nul"];
        let mut tree = String::new();
        if !known {
            let _ = std::fs::remove_file(index);
            let r = self
                .raw_with(&["read-tree", head], None, LOCAL, &own)
                .await?;
            if !r.ok {
                return Err(Trouble::read("git", &r.stderr));
            }
        }
        let paths = self.to_add(paths, &own).await?;
        for (args, input) in [(&add[..], Some(paths.join("\0"))), (&["write-tree"], None)] {
            if input.as_ref().is_some_and(String::is_empty) {
                continue;
            }
            let r = self.raw_with(args, input.as_deref(), LOCAL, &own).await?;
            if !r.ok {
                return Err(Trouble::read("git", &r.stderr));
            }
            tree = r.text().trim().to_owned();
        }
        // Nobody made this commit and it is on no branch, so looking at work
        // does not need the user's name.
        let nobody = [
            ("GIT_AUTHOR_NAME", "Director"),
            ("GIT_AUTHOR_EMAIL", "director@localhost"),
            ("GIT_COMMITTER_NAME", "Director"),
            ("GIT_COMMITTER_EMAIL", "director@localhost"),
        ];
        let args = ["commit-tree", &tree, "-p", head, "-m", "snapshot"];
        let r = self.raw_with(&args, None, LOCAL, &nobody).await?;
        if !r.ok {
            return Err(Trouble::read("git", &r.stderr));
        }
        Ok(r.text().trim().to_owned())
    }

    /// A commit of `tree`, on no branch.
    pub(crate) async fn commit_tree(
        &self,
        tree: &str,
        parents: &[&str],
        message: &str,
    ) -> Result<String, Trouble> {
        let mut args = vec!["commit-tree", tree];
        for p in parents {
            args.extend(["-p", p]);
        }
        args.extend(["-m", message]);
        Ok(self.ask(&args, LOCAL).await?.trim().to_owned())
    }

    /// Merges two commits in git's store: the merged tree, or the files both
    /// changed in the same places. No file of the folder is touched.
    pub(crate) async fn merged(
        &self,
        ours: &str,
        theirs: &str,
    ) -> Result<Result<String, Vec<String>>, Trouble> {
        let named = director_tools::repo_merge_drivers(self.repo)
            .await
            .map_err(|e| Trouble::read("git", &e))?;
        if !named.is_empty() {
            return Err(Trouble::other(
                "git",
                format!(
                    "This repository's own configuration names programs to merge its files with \
                     ({}), so Director does not merge in it.",
                    named.join(", ")
                ),
            ));
        }
        let r = self
            .raw(
                &[
                    "merge-tree",
                    "--write-tree",
                    "--name-only",
                    "--no-messages",
                    "-z",
                    ours,
                    theirs,
                ],
                None,
                LOCAL,
            )
            .await?;
        let text = r.text();
        let mut parts = text.split('\0').filter(|p| !p.trim().is_empty());
        let tree = parts.next().unwrap_or_default().trim().to_owned();
        let id = tree.len() >= 40 && tree.bytes().all(|b| b.is_ascii_hexdigit());
        match (id, r.ok) {
            (true, true) => Ok(Ok(tree)),
            (true, false) => {
                let mut files = self.seen_from_here(parts).await?;
                files.dedup();
                Ok(Err(files))
            }
            _ if r.stderr.contains("usage:") || r.stderr.contains("unknown option") => Err(
                Trouble::other("git", "Landing work needs git 2.38 or newer."),
            ),
            _ => Err(Trouble::read("git", &r.stderr)),
        }
    }

    /// Moves the branch, and the files with it, forward to `commit`. A file
    /// git ignores that is in the way stops it.
    pub(crate) async fn forward(&self, commit: &str) -> Result<(), Trouble> {
        self.ask(
            &["merge", "--ff-only", "--no-overwrite-ignore", "-q", commit],
            LOCAL,
        )
        .await
        .map(drop)
    }

    /// Takes back a [`Self::forward`] to `from`, unless something came on top
    /// of it. Changes of the user's own stay, or stop it.
    pub(crate) async fn back(&self, from: &str, to: &str) -> Result<(), Trouble> {
        if self.commit_of("HEAD").await? != from {
            return Err(Trouble::other("git", "it has moved on since"));
        }
        self.ask(&["reset", "--keep", "-q", to], LOCAL)
            .await
            .map(drop)
    }

    /// Settles one file's conflict.
    pub async fn resolve(&self, path: &str, side: Side) -> Result<(), Trouble> {
        let s = self.status().await?;
        if !s.changes.iter().any(|c| c.conflict && c.path == path) {
            return Err(Trouble::other("git", format!("{path} has no conflict")));
        }
        let which = match side {
            Side::Edited => {
                let text = std::fs::read(self.repo.join(path)).unwrap_or_default();
                if text
                    .split(|b| *b == b'\n')
                    .any(|l| l.starts_with(b"<<<<<<< ") || l.starts_with(b">>>>>>> "))
                {
                    return Err(Trouble::new(
                        Kind::Conflict,
                        "git",
                        format!("{path} still has conflict markers."),
                    ));
                }
                return self.stage(&[path.to_owned()]).await;
            }
            Side::Ours => "--ours",
            Side::Theirs => "--theirs",
        };
        // A side that deleted the file has no version to check out.
        let has = self.ask(&["ls-files", "-u", "--", path], LOCAL).await?;
        let stage = if side == Side::Ours { " 2\t" } else { " 3\t" };
        if has.lines().any(|l| l.contains(stage)) {
            self.ask(&["checkout", which, "--", path], LOCAL).await?;
            self.stage(&[path.to_owned()]).await
        } else {
            self.ask(&["rm", "-q", "-f", "--", path], LOCAL)
                .await
                .map(drop)
        }
    }

    /// Goes on with the merge, rebase, cherry-pick or revert under way, or
    /// gives it up and puts everything back.
    pub async fn operation(&self, go_on: bool) -> Result<(), Trouble> {
        let s = self.status().await?;
        let op = s
            .operation
            .ok_or_else(|| Trouble::other("git", "nothing is under way"))?;
        self.ask(&[op, if go_on { "--continue" } else { "--abort" }], HOOKS)
            .await
            .map(drop)
    }

    /// The commits of this branch that `base` does not have, oldest first.
    pub async fn subjects_since(&self, base: &str) -> Result<Vec<String>, Trouble> {
        let range = format!("{base}..HEAD");
        Ok(self
            .ask(
                &["log", "--reverse", "--format=%s", "-n200", &range, "--"],
                LOCAL,
            )
            .await?
            .lines()
            .map(str::to_owned)
            .collect())
    }

    /// The diff of this branch since it left `base`.
    pub async fn diff_since(&self, base: &str) -> Result<String, Trouble> {
        self.diff_between(base, "HEAD").await
    }

    /// What `to` changed since it left `base`.
    pub(crate) async fn diff_between(&self, base: &str, to: &str) -> Result<String, Trouble> {
        let range = format!("{base}...{to}");
        let text = self
            .ask(
                &[
                    "diff",
                    "--no-ext-diff",
                    "--no-textconv",
                    "--no-color",
                    &range,
                    "--",
                ],
                LOCAL,
            )
            .await?;
        Ok(director_tools::bound(&text, MAX_DIFF).0)
    }

    pub async fn recent_subjects(&self) -> Vec<String> {
        self.ask(&["log", "--format=%s", "-n12"], LOCAL)
            .await
            .map(|t| t.lines().map(str::to_owned).collect())
            .unwrap_or_default()
    }
}

/// Copies git's index with its time. A file written in the same moment as the
/// index looks unchanged by its own time and size; git then reads it, but only
/// while the index is not younger than the file.
pub fn copy_index(from: &Path, to: &Path) -> std::io::Result<()> {
    // The time first: an index that is written meanwhile then counts as older.
    let written = std::fs::metadata(from)?.modified()?;
    std::fs::copy(from, to)?;
    std::fs::File::options()
        .write(true)
        .open(to)?
        .set_modified(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Git tells a change of the same size in the same moment by the time of
    /// its index, so a copy of the index must not look younger.
    #[tokio::test]
    async fn a_change_right_after_a_checkout_is_in_the_snapshot() {
        let tmp = tempfile::tempdir().expect("tmp");
        let repo = tmp.path();
        let sh = |args: &[&str]| {
            let who = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
            let o = std::process::Command::new("git")
                .arg("-C")
                .arg(repo)
                .args(who)
                .args(args)
                .output()
                .expect("git");
            assert!(o.status.success(), "{args:?}: {o:?}");
        };
        let then = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        let at_once = |name: &str| {
            let f = std::fs::File::options()
                .write(true)
                .open(repo.join(name))
                .expect("open");
            f.set_modified(then).expect("time");
        };
        sh(&["init", "-q"]);
        // As if all happened in the same moment.
        sh(&["config", "core.trustctime", "false"]);
        for name in ["list.txt", "other.txt"] {
            std::fs::write(repo.join(name), "two\n").expect("write");
            at_once(name);
        }
        sh(&["add", "."]);
        sh(&["commit", "-qm", "first"]);
        at_once(".git/index");
        std::fs::write(repo.join("list.txt"), "TWO\n").expect("write");
        at_once("list.txt");

        let programs = Programs::on_path();
        let git = Git {
            programs: &programs,
            repo,
        };
        let seen = git.snapshot(&[]).await.expect("snapshot");
        assert_eq!(
            git.changed_since("HEAD", &seen).await.expect("changed"),
            ["list.txt"]
        );
        // Without an index to start from, the rest is still there.
        std::fs::remove_file(repo.join(".git/index")).expect("remove");
        let seen = git.snapshot(&[]).await.expect("snapshot");
        assert_eq!(
            git.changed_since("HEAD", &seen).await.expect("changed"),
            ["list.txt"]
        );
    }

    #[tokio::test]
    async fn a_file_that_git_was_told_to_remove_is_no_obstacle() {
        let dir = tempfile::tempdir().expect("dir");
        let repo = dir.path();
        let sh = |args: &[&str]| {
            let o = std::process::Command::new("git")
                .arg("-C")
                .arg(repo)
                .args(["-c", "user.name=Ann", "-c", "user.email=ann@example.com"])
                .args(args)
                .output()
                .expect("git");
            assert!(o.status.success(), "{args:?}: {o:?}");
        };
        sh(&["init", "-q"]);
        for name in ["kept.txt", "removed.txt", "deleted.txt"] {
            std::fs::write(repo.join(name), name).expect("write");
        }
        sh(&["add", "."]);
        sh(&["commit", "-qm", "first"]);
        let programs = Programs::on_path();
        let git = Git {
            programs: &programs,
            repo,
        };
        sh(&["rm", "-q", "removed.txt"]);
        // Alone, there is nothing left to stage.
        let seen = git.snapshot(&[]).await.expect("snapshot");
        let what = git.changed_since("HEAD", &seen).await.expect("changed");
        assert_eq!(what, ["removed.txt"]);

        std::fs::remove_file(repo.join("deleted.txt")).expect("remove");
        std::fs::write(repo.join("new.txt"), "new").expect("write");
        let seen = git.snapshot(&[]).await.expect("snapshot");
        let what = git.changed_since("HEAD", &seen).await.expect("changed");
        assert_eq!(what, ["deleted.txt", "new.txt", "removed.txt"]);
        let paths = git.unsaved(&[]).await.expect("unsaved");
        git.stage_unsaved(&paths).await.expect("stage");
        let left = git.status().await.expect("status").changes;
        assert!(left.iter().all(|c| c.unstaged.is_none()), "{left:?}");
        // One that was never there is still an error.
        assert!(git.stage(&["typo.txt".to_owned()]).await.is_err());
    }

    #[test]
    fn a_path_is_named_from_the_project_s_folder() {
        for (prefix, path, want) in [
            ("", "a/b.rs", "a/b.rs"),
            ("app/", "app/b.rs", "b.rs"),
            ("app/", "lib/b.rs", "../lib/b.rs"),
            ("x/app/", "x/b.rs", "../b.rs"),
            ("app/", "apple/b.rs", "../apple/b.rs"),
        ] {
            assert_eq!(from_folder(prefix, path), want, "{prefix} {path}");
        }
    }

    #[test]
    fn status_reads_branches_renames_conflicts_and_spaces() {
        let out = b"# branch.oid abc\0# branch.head work\0# branch.upstream origin/work\0# branch.ab +2 -1\0\
1 M. N... 100644 100644 100644 a b src/a b.rs\0\
1 .M N... 100644 100644 100644 a b c.rs\0\
2 R. N... 100644 100644 100644 a b R100 new name.rs\0old name.rs\0\
u UU N... 100644 100644 100644 100644 a b c both.rs\0? note.txt\0";
        let s = parse_status(out);
        assert_eq!(
            (s.branch.as_deref(), s.upstream.as_deref()),
            (Some("work"), Some("origin/work"))
        );
        assert_eq!((s.ahead, s.behind), (2, 1));
        let get = |p: &str| {
            s.changes
                .iter()
                .find(|c| c.path == p)
                .unwrap_or_else(|| panic!("{p}"))
        };
        assert_eq!(get("src/a b.rs").staged, Some("modified"));
        assert_eq!(get("src/a b.rs").unstaged, None);
        assert_eq!(get("c.rs").unstaged, Some("modified"));
        assert_eq!(get("new name.rs").from.as_deref(), Some("old name.rs"));
        assert!(get("both.rs").conflict);
        assert_eq!(get("note.txt").unstaged, Some("untracked"));
        let first = parse_status(b"# branch.oid (initial)\0# branch.head (detached)\0");
        assert_eq!((first.head, first.branch), (None, None));
    }
}
