//! `director workspace machine`: a machine for one workspace (ADR-089).
//!
//! The project's own commands make it and end it. The workspace here stays
//! the place its work lands from: what the agent did on the machine is
//! brought into it, files that are not committed too, and what landing made
//! of it goes back. Work travels as a bundle of git over the way the machine
//! is reached anyway, so it needs no other access.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use chrono::Utc;
use director_cloud::host::{Host, HostError, Hosts, Reach};
use director_core::workspace_machines::{self as machines, Answer, Phase, Recipe, Rented};
use director_core::{home::project_state_dir, together, worktrees};
use director_tools::diff::git_output;

/// Making a machine can include installing what the project needs.
const COMMAND: Duration = Duration::from_secs(30 * 60);
/// From being made to answering.
const BOOT: Duration = Duration::from_secs(5 * 60);
const MOVE: Duration = Duration::from_secs(15 * 60);
const GIT: Duration = Duration::from_secs(5 * 60);
/// A bundle passes through memory.
const MOST: u64 = 1024 * 1024 * 1024;
/// What the scripts end with when the files there changed in the same places
/// as what comes.
const CLASH: i32 = 9;
const NO_GIT: i32 = 10;
const MERGING: i32 = 11;
/// The work from here, as the machine's git calls it.
const HERE: &str = "refs/director/in/work";

/// A folder as the recipe or the user writes it.
const FOLDER: &str = r#"
case $1 in "~") d=$HOME ;; "~/"*) d=$HOME/${1#"~/"} ;; *) d=$1 ;; esac
command -v git >/dev/null || exit 10
"#;

/// The files as they are, as a tree: `$tree`. Nothing there changes. The
/// copy of the index keeps its time, as in `director_connect::git::copy_index`.
const TREE: &str = r#"
g=$(git rev-parse --absolute-git-dir)
i=$g/director-look
rm -f "$i" "$i.lock"
[ ! -f "$g/index" ] || cp -p "$g/index" "$i"
GIT_INDEX_FILE=$i git add -A
tree=$(GIT_INDEX_FILE=$i git write-tree)
rm -f "$i"
"#;

/// The commits that are there already.
const HAVE: &str = r#"
[ -d "$d" ] && cd "$d" && [ -e .git ] || exit 0
git rev-parse -q --verify HEAD || :
git for-each-ref --count=200 --format='%(objectname)'
"#;

/// Folder, branch, the tree the files had when they last were the same (none
/// at first), the branch the work lands on, the commit of the work, that of
/// the newest project and that of the files as they are here, and who the
/// user is to git. Prints the folder.
const PUT: &str = r#"
mkdir -p "$d" && cd "$d"
[ -e .git ] || git init -q .
f=$(git rev-parse --absolute-git-dir)/director-in
trap 'rm -f "$f"' EXIT
cat >"$f"
[ ! -s "$f" ] || git fetch -q --no-tags "$f" '+refs/director/out/*:refs/director/came/*'
git update-ref refs/director/in/work "$5"
if [ -n "$8" ] && [ -n "$9" ] && ! git config user.email >/dev/null; then
  git config user.name "$8"
  git config user.email "$9"
fi
if [ -n "$3" ]; then
  tree_of_files
  in_the_middle
  [ "$busy" = - ] || exit 11
  export GIT_AUTHOR_NAME=Director GIT_AUTHOR_EMAIL=director@localhost
  export GIT_COMMITTER_NAME=Director GIT_COMMITTER_EMAIL=director@localhost
  result=
  if [ "$tree" != "$3" ]; then
    base=$(git commit-tree "$3" -m same)
    now=$(git commit-tree "$tree" -p "$base" -m now)
    result=$(git merge-tree --write-tree --merge-base="$base" "$7" "$now" 2>/dev/null) || exit 9
  fi
  git add -A
  git read-tree --reset -u "${result:-$7}"
  git reset -q --soft "$5"
else
  git checkout -q -B "$2" "$5"
  if [ "$7" != "$5" ]; then
    git read-tree --reset -u "$7"
    git reset -q --soft "$5"
  fi
fi
if [ -n "$4" ] && [ "$(git symbolic-ref -q --short HEAD || :)" != "$4" ]; then
  git branch -q -f "$4" "$6"
fi
pwd -P
"#;

/// Prints where the folder is.
const WHERE: &str = r#"
cd "$d" && pwd -P
"#;

/// Folder, then the commits that are here. Prints a line with the commit it
/// is on, the commit of its files, their tree, and what it is in the middle
/// of; then the bundle.
const GET: &str = r#"
cd "$d"
tree_of_files
head=$(git rev-parse HEAD)
in_the_middle
export GIT_AUTHOR_NAME=Director GIT_AUTHOR_EMAIL=director@localhost
export GIT_COMMITTER_NAME=Director GIT_COMMITTER_EMAIL=director@localhost
now=$(git commit-tree "$tree" -p "$head" -m snapshot)
git update-ref refs/director/out/now "$now"
shift
n=$#
while [ "$n" -gt 0 ]; do
  c=$1
  shift
  n=$((n - 1))
  if git cat-file -e "$c^{commit}" 2>/dev/null; then set -- "$@" "^$c"; fi
done
printf '%s %s %s %s\n' "$head" "$now" "$tree" "$busy"
git bundle create -q - refs/director/out/now "$@"
"#;

/// What git is in the middle of there, or `-`: `$busy`.
const BUSY: &str = r#"
busy=-
for s in MERGE_HEAD CHERRY_PICK_HEAD REVERT_HEAD rebase-merge rebase-apply; do
  [ ! -e "$g/$s" ] || busy=$s
done
"#;

fn script(body: &str) -> String {
    format!("set -eu\n{FOLDER}\ntree_of_files() {{{TREE}}}\nin_the_middle() {{{BUSY}}}\n{body}")
}

/// The project whose workspaces have machines.
pub struct Place {
    pub home: PathBuf,
    pub repo: PathBuf,
    pub state: PathBuf,
}

fn e(s: String) -> anyhow::Error {
    anyhow!(s)
}

/// What git says in `dir`, or why it could not.
async fn git(dir: &Path, index: Option<&Path>, args: &[&str]) -> Result<String> {
    let o = git_output(dir, index, args, GIT).await.map_err(e)?;
    if !o.status.success() {
        let why = String::from_utf8_lossy(&o.stderr);
        bail!("git {}: {}", args.first().unwrap_or(&""), why.trim());
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_owned())
}

async fn yes(dir: &Path, args: &[&str]) -> Result<bool> {
    let o = git_output(dir, None, args, GIT).await.map_err(e)?;
    Ok(o.status.success())
}

/// The files of a workspace here as they are now, as a tree.
async fn tree_of(dir: &Path) -> Result<String> {
    let g = PathBuf::from(git(dir, None, &["rev-parse", "--absolute-git-dir"]).await?);
    let look = g.join("director-machine-look");
    let _ = std::fs::remove_file(&look);
    if g.join("index").exists() {
        director_connect::git::copy_index(&g.join("index"), &look)?;
    }
    let tree = async {
        git(dir, Some(&look), &["add", "-A"]).await?;
        git(dir, Some(&look), &["write-tree"]).await
    }
    .await;
    let _ = std::fs::remove_file(&look);
    tree
}

/// A file that is gone when this is.
struct Passing(PathBuf);

impl Drop for Passing {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

impl Place {
    pub fn new(home: &Path, repo: &Path) -> Self {
        Self {
            home: home.to_owned(),
            repo: repo.to_owned(),
            state: project_state_dir(home, repo),
        }
    }

    pub fn of(&self, workspace: &str) -> Result<Option<Rented>> {
        let all = machines::load(&self.state).map_err(e)?;
        Ok(all.into_iter().find(|r| r.workspace == workspace))
    }

    fn need(&self, workspace: &str) -> Result<Rented> {
        self.of(workspace)?
            .ok_or_else(|| anyhow!("workspace {workspace} has no machine of its own"))
    }

    async fn folder(&self, workspace: &str) -> Result<worktrees::Info> {
        worktrees::list(&self.home, &self.repo)
            .await
            .map_err(e)?
            .into_iter()
            .find(|w| w.name == workspace)
            .ok_or_else(|| anyhow!("no workspace `{workspace}`"))
    }

    fn change(&self, workspace: &str, f: impl FnOnce(&mut Rented)) -> Result<Rented> {
        machines::update(&self.state, |all| {
            let r = all.iter_mut().find(|r| r.workspace == workspace)?;
            f(r);
            r.at = Utc::now();
            Some(r.clone())
        })
        .map_err(e)?
        .ok_or_else(|| anyhow!("the machine of {workspace} is gone"))
    }

    fn phase(&self, workspace: &str, phase: Phase) -> Result<Rented> {
        self.change(workspace, |r| {
            r.phase = phase;
            r.detail = None;
        })
    }

    /// Notes why `workspace`'s machine is not as it should be. It stays on
    /// the list: whatever was made may still cost money.
    fn failed(&self, workspace: &str, why: anyhow::Error) -> anyhow::Error {
        let text = format!("{why:#}");
        let _ = self.change(workspace, |r| {
            r.phase = Phase::Failed;
            r.detail = Some(text);
        });
        why
    }

    /// Runs one of the recipe's commands on this computer, in the workspace
    /// while that is there.
    async fn run(&self, r: &Rented, command: &str) -> Result<Option<Answer>> {
        let dir = match self.folder(&r.workspace).await {
            Ok(w) => w.path,
            Err(_) => self.repo.clone(),
        };
        let vars = [
            ("DIRECTOR_WORKSPACE", r.workspace.clone()),
            ("DIRECTOR_MACHINE", r.host.clone()),
            ("DIRECTOR_MACHINE_ID", r.id.clone().unwrap_or_default()),
        ];
        let vars: Vec<(String, String)> =
            vars.into_iter().map(|(k, v)| (k.to_owned(), v)).collect();
        let o = director_tools::run_script(command, &dir, COMMAND, &vars)
            .await
            .with_context(|| format!("`{command}` could not run"))?;
        if o.timed_out {
            bail!(
                "`{command}` did not end within {} minutes",
                COMMAND.as_secs() / 60
            );
        }
        if o.exit_code != Some(0) {
            let end: Vec<&str> = o.output.trim().lines().rev().take(12).collect();
            let end: Vec<&str> = end.into_iter().rev().collect();
            bail!("`{command}` failed:\n{}", end.join("\n"));
        }
        machines::answer(&o.output).map_err(|t| anyhow!("`{command}`: {t}"))
    }

    /// Puts the machine among the user's, as the answer says it is reached.
    async fn reach(&self, r: &Rented, a: &Answer) -> Result<Host> {
        let reach = if let Some(distro) = &a.wsl {
            Reach::Wsl {
                distro: distro.clone(),
            }
        } else {
            let known = machines::known_hosts_file(&self.state, &r.workspace).map_err(e)?;
            let known_hosts = match &a.host_key {
                Some(k) => {
                    std::fs::write(&known, machines::known_hosts(k).map_err(e)?)?;
                    Some(known)
                }
                None => None,
            };
            let identity = match &a.identity {
                Some(i) => Some(self.folder(&r.workspace).await?.path.join(i)),
                None => None,
            };
            Reach::Ssh {
                target: a.ssh.clone().unwrap_or_default(),
                port: a.port,
                identity,
                known_hosts,
                windows: a.windows,
            }
        };
        let h = Host::new(&r.host, reach)?;
        // An address can be another machine's by now.
        let _ = h.sign_out().await;
        Hosts::update(&self.home, |all| all.put(h.clone()))?;
        Ok(h)
    }

    /// Waits until the machine answers. What only the user can settle is
    /// said at once.
    async fn wait(&self, h: &Host) -> Result<()> {
        let until = tokio::time::Instant::now() + BOOT;
        loop {
            match h.run("exit 0", &[], b"", Duration::from_secs(20)).await {
                Ok(_) => return Ok(()),
                Err(t @ HostError::Unreachable { .. })
                    if !t.to_string().contains("sign-in")
                        && tokio::time::Instant::now() < until =>
                {
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
                Err(t) => return Err(t.into()),
            }
        }
    }

    fn host(&self, r: &Rented) -> Result<Host> {
        Ok(Hosts::load(&self.home)?.get(&r.host)?.clone())
    }

    /// Makes a machine as `recipe` says, for a workspace that has none, and
    /// brings its work there.
    pub async fn create(&self, workspace: &str, recipe: &str) -> Result<Rented> {
        let _held = self.turn(workspace).await?;
        let recipe = machines::recipe(&self.home, &self.repo, recipe).map_err(e)?;
        if together::find(&self.home, &self.repo, workspace)
            .map_err(e)?
            .is_some()
        {
            bail!("work over several repositories stays on this computer");
        }
        self.folder(workspace).await?;
        let taken: Vec<String> = Hosts::load(&self.home)?
            .hosts
            .into_iter()
            .map(|h| h.name)
            .collect();
        let project = self.repo.file_name().unwrap_or_default().to_string_lossy();
        let r = machines::update(&self.state, |all| {
            if all.iter().any(|r| r.workspace == workspace) {
                return None;
            }
            let mut taken = taken;
            taken.extend(all.iter().map(|r| r.host.clone()));
            let r = Rented {
                workspace: workspace.to_owned(),
                recipe,
                host: machines::host_name(&project, workspace, &taken),
                id: None,
                folder: None,
                phase: Phase::Creating,
                detail: None,
                at: Utc::now(),
                same: None,
            };
            all.push(r.clone());
            Some(r)
        })
        .map_err(e)?
        .ok_or_else(|| anyhow!("workspace {workspace} has a machine already"))?;
        self.made(&r).await.map_err(|t| self.failed(workspace, t))
    }

    async fn made(&self, r: &Rented) -> Result<Rented> {
        let a = self.run(r, &r.recipe.create).await?.ok_or_else(|| {
            anyhow!(
                "`{}` did not end with a line of JSON that says how to reach the machine, \
                     such as {{\"ssh\":\"me@10.0.0.7\"}}",
                r.recipe.create
            )
        })?;
        // First of all: with it the machine can be ended whatever happens.
        self.change(&r.workspace, |r| r.id.clone_from(&a.id))?;
        let h = self.reach(r, &a).await?;
        self.wait(&h).await?;
        let project = self.repo.file_name().unwrap_or_default().to_string_lossy();
        let folder = a
            .folder
            .clone()
            .unwrap_or_else(|| format!("~/director/{project}-{}", r.workspace));
        self.send(&h, &r.workspace, &folder, None).await?;
        let set_up = self.set_up(&h, &r.workspace).await;
        // Its agent can look into what the setup lacks.
        self.change(&r.workspace, |r| {
            r.phase = Phase::Ready;
            r.detail = set_up.err().map(|t| format!("{t:#}"));
        })
    }

    /// Runs there what each new workspace of the project runs.
    async fn set_up(&self, h: &Host, workspace: &str) -> Result<()> {
        let (c, text) = worktrees::load(&self.repo).map_err(e)?;
        if !worktrees::trusted(&self.home, &self.repo, &text) {
            return Ok(());
        }
        let folder = self.need(workspace)?.folder.unwrap_or_default();
        for command in &c.setup {
            // A login shell, since that is where most are put on the PATH.
            let line = "cd \"$1\"\nexec sh -lc \"$2\"";
            let o = h.run(line, &[&folder, command], b"", COMMAND).await?;
            if o.code != 0 {
                let mut said = String::from_utf8_lossy(&o.stdout).into_owned();
                said.push_str(&o.stderr);
                let end: Vec<&str> = said.trim().lines().rev().take(12).collect();
                let end: Vec<&str> = end.into_iter().rev().collect();
                bail!("`{command}` failed on {}:\n{}", h.name, end.join("\n"));
            }
        }
        Ok(())
    }

    /// Brings the workspace's commits, and the newest project, to the
    /// machine. `there` is the tree of the files that have to be there; at
    /// first it is none.
    async fn send(
        &self,
        h: &Host,
        workspace: &str,
        folder: &str,
        there: Option<&str>,
    ) -> Result<()> {
        let w = self.folder(workspace).await?;
        let branch = w.branch.clone().unwrap_or_else(|| workspace.to_owned());
        let target = git(&self.repo, None, &["symbolic-ref", "-q", "--short", "HEAD"])
            .await
            .unwrap_or_default();
        let newest = git(&self.repo, None, &["rev-parse", "HEAD"]).await?;
        let work = git(&w.path, None, &["rev-parse", "HEAD"]).await?;
        let same = tree_of(&w.path).await?;
        let files = if same == git(&w.path, None, &["rev-parse", "HEAD^{tree}"]).await? {
            work.clone()
        } else {
            let (name, mail) = ("user.name=Director", "user.email=director@localhost");
            let now = ["commit-tree", &same, "-p", &work, "-m", "snapshot"];
            let args = [&["-c", name, "-c", mail][..], &now].concat();
            git(&w.path, None, &args).await?
        };
        let o = h.run(&script(HAVE), &[folder], b"", GIT).await?;
        if o.code == NO_GIT {
            bail!("{} has no git", h.name);
        }
        // Of what is there, only what is known here can be left out.
        let mut without = Vec::new();
        for c in String::from_utf8_lossy(&o.stdout).lines().map(str::trim) {
            let id = c.len() >= 40 && c.bytes().all(|b| b.is_ascii_hexdigit());
            let c = format!("^{c}");
            if id
                && !without.contains(&c)
                && yes(
                    &self.repo,
                    &["cat-file", "-e", &format!("{}^{{commit}}", &c[1..])],
                )
                .await?
            {
                without.push(c);
            }
        }
        let names =
            ["work", "newest", "files"].map(|n| format!("refs/director/out/{workspace}/{n}"));
        for (name, at) in names.iter().zip([&work, &newest, &files]) {
            git(&self.repo, None, &["update-ref", name, at]).await?;
        }
        let mut range = vec!["rev-list", "-n", "1"];
        range.extend(names.iter().map(String::as_str));
        range.extend(without.iter().map(String::as_str));
        let news = git(&self.repo, None, &range).await;
        let out = Passing(
            self.state
                .join("workspace-machines")
                .join(format!("{workspace}.out")),
        );
        let file = out.0.to_string_lossy().into_owned();
        let made = match &news {
            // It has everything already.
            Ok(n) if n.is_empty() => std::fs::write(&out.0, b"").map_err(Into::into),
            Ok(_) => {
                let mut args = vec!["bundle", "create", "-q", &file];
                args.extend(&range[3..]);
                git(&self.repo, None, &args).await.map(drop)
            }
            Err(t) => Err(anyhow!("{t}")),
        };
        for name in &names {
            let _ = git(&self.repo, None, &["update-ref", "-d", name]).await;
        }
        made?;
        let size = std::fs::metadata(&out.0)?.len();
        if size > MOST {
            bail!(
                "the project's history is {} MB, too much to send. Have the machine's `create` \
                 clone it, and print its folder",
                size / (1024 * 1024)
            );
        }
        let bytes = std::fs::read(&out.0)?;
        // A new machine knows nobody, and git refuses to commit there.
        let who = async |what| {
            git(&w.path, None, &["config", "--get", what])
                .await
                .unwrap_or_default()
        };
        let args = [
            folder,
            &branch,
            there.unwrap_or_default(),
            &target,
            &work,
            &newest,
            &files,
            &who("user.name").await,
            &who("user.email").await,
        ];
        let o = h.run(&script(PUT), &args, &bytes, MOVE).await?;
        match o.code {
            0 => {}
            CLASH => bail!(
                "its agent on {} changed the same places since. Tell it to commit its work and run \
                 `git merge {HERE}`",
                h.name
            ),
            MERGING => bail!("its agent on {} is in the middle of a merge", h.name),
            NO_GIT => bail!("{} has no git", h.name),
            _ => bail!("on {}: {}", h.name, o.stderr.trim()),
        }
        let at = String::from_utf8_lossy(&o.stdout).trim().to_owned();
        self.change(workspace, |r| {
            r.folder = Some(at);
            r.same = Some(same);
        })?;
        Ok(())
    }

    /// Brings what is on the machine into the workspace here: its commits,
    /// and its files as they are.
    async fn fetch(&self, r: &Rented) -> Result<()> {
        let (Some(folder), Some(same)) = (&r.folder, &r.same) else {
            bail!("the work never got to the machine of {}", r.workspace);
        };
        let w = self.folder(&r.workspace).await?;
        let h = self.host(r)?;
        if tree_of(&w.path).await? != *same {
            bail!(
                "files of {} were changed on this computer, and its agent works on {}. Undo them \
                 here, or make the change there",
                r.workspace,
                r.host
            );
        }
        let here = git(&w.path, None, &["rev-parse", "HEAD"]).await?;
        let base = format!("refs/director/machine/{}", r.workspace);
        let args = [folder.as_str(), &here];
        let o = h.run(&script(GET), &args, b"", MOVE).await?;
        match o.code {
            0 => {}
            NO_GIT => bail!("{} has no git", h.name),
            _ => bail!("on {}: {}", h.name, o.stderr.trim()),
        }
        let end = o.stdout.iter().position(|b| *b == b'\n').unwrap_or(0);
        let line = String::from_utf8_lossy(&o.stdout[..end]).into_owned();
        let mut words = line.split(' ');
        let (Some(head), Some(now), Some(tree), Some(busy)) =
            (words.next(), words.next(), words.next(), words.next())
        else {
            bail!("{} did not say what is there", h.name);
        };
        let id = |s: &str| s.len() >= 40 && s.bytes().all(|b| b.is_ascii_hexdigit());
        if !(id(head) && id(now) && id(tree)) {
            bail!("{} did not say what is there", h.name);
        }
        if busy != "-" {
            bail!("its agent on {} is in the middle of a merge", h.name);
        }
        if head == here && tree == same {
            return Ok(());
        }
        let bundle = Passing(
            self.state
                .join("workspace-machines")
                .join(format!("{}.in", r.workspace)),
        );
        std::fs::write(&bundle.0, &o.stdout[end + 1..])?;
        let from = bundle.0.to_string_lossy().into_owned();
        let into = format!("+refs/director/out/now:{base}");
        git(&w.path, None, &["fetch", "-q", "--no-tags", &from, &into]).await?;
        if git(&w.path, None, &["rev-parse", &format!("{base}^{{tree}}")]).await? != tree {
            bail!("what came from {} is not what is there", h.name);
        }
        if !yes(&w.path, &["merge-base", "--is-ancestor", &here, head]).await? {
            bail!(
                "{} has commits here that its agent on {} does not have. Tell it to commit its \
                 work and run `git merge {HERE}`",
                r.workspace,
                h.name
            );
        }
        // Everything is staged first, so that files that are gone there go
        // here too. Only then does the branch move. What was not committed
        // there stays staged: the git of Windows would forget otherwise
        // which files can be run.
        git(&w.path, None, &["add", "-A"]).await?;
        git(&w.path, None, &["read-tree", "--reset", "-u", now]).await?;
        git(&w.path, None, &["reset", "-q", "--soft", head]).await?;
        self.change(&r.workspace, |r| r.same = Some(tree.to_owned()))?;
        Ok(())
    }

    /// Its turn with the machine. The app fetches the work every now and
    /// then, and nobody should be refused because of that.
    async fn turn(&self, workspace: &str) -> Result<std::fs::File> {
        worktrees::check_name(workspace).map_err(e)?;
        let end = std::time::Instant::now() + Duration::from_secs(60);
        loop {
            match machines::hold(&self.state, workspace) {
                Ok(f) => return Ok(f),
                Err(t) if std::time::Instant::now() > end => bail!(t),
                Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
            }
        }
    }

    fn ready(&self, workspace: &str) -> Result<Rented> {
        let r = self.need(workspace)?;
        match r.phase {
            Phase::Ready => Ok(r),
            Phase::Suspended => bail!("the machine of {workspace} is suspended; resume it first"),
            _ => bail!(
                "the machine of {workspace} is not ready{}",
                r.detail.map(|d| format!(": {d}")).unwrap_or_default()
            ),
        }
    }

    /// Brings the machine's work here.
    pub async fn get(&self, workspace: &str) -> Result<Rented> {
        let _held = self.turn(workspace).await?;
        let r = self.ready(workspace)?;
        self.fetch(&r).await?;
        self.need(workspace)
    }

    /// Brings the work as it is here, and the newest project, to the machine.
    pub async fn put(&self, workspace: &str) -> Result<Rented> {
        let _held = self.turn(workspace).await?;
        let r = self.ready(workspace)?;
        let (h, folder) = (self.host(&r)?, r.folder.clone().unwrap_or_default());
        self.send(&h, workspace, &folder, r.same.as_deref()).await?;
        self.need(workspace)
    }

    pub async fn suspend(&self, workspace: &str) -> Result<Rented> {
        let _held = self.turn(workspace).await?;
        let r = self.ready(workspace)?;
        let Some(command) = r.recipe.suspend.clone() else {
            bail!(
                "machine {} has no `suspend` in {}",
                r.recipe.name,
                worktrees::FILE
            );
        };
        self.fetch(&r).await?;
        self.phase(workspace, Phase::Suspending)?;
        let done = async {
            let _ = self.host(&r)?.sign_out().await;
            self.run(&r, &command).await
        };
        match done.await {
            Ok(_) => self.phase(workspace, Phase::Suspended),
            Err(t) => Err(self.failed(workspace, t)),
        }
    }

    /// Starts it again; also one where something had failed.
    pub async fn resume(&self, workspace: &str) -> Result<Rented> {
        let _held = self.turn(workspace).await?;
        let r = self.need(workspace)?;
        if r.phase == Phase::Ready {
            return Ok(r);
        }
        if r.folder.is_none() {
            bail!("the machine of {workspace} was never ready; end it and make another");
        }
        self.phase(workspace, Phase::Resuming)?;
        let done = async {
            let said = match &r.recipe.resume {
                Some(c) => self.run(&r, c).await?,
                None => None,
            };
            let h = match &said {
                Some(a) => {
                    if a.id.is_some() {
                        self.change(workspace, |r| r.id.clone_from(&a.id))?;
                    }
                    self.reach(&r, a).await?
                }
                None => self.host(&r)?,
            };
            self.wait(&h).await?;
            // Its disk can be at another place now.
            if let Some(f) = said.as_ref().and_then(|a| a.folder.as_deref()) {
                let o = h.run(&script(WHERE), &[f], b"", GIT).await?;
                if o.code != 0 {
                    bail!("on {}: {}", h.name, o.stderr.trim());
                }
                let at = String::from_utf8_lossy(&o.stdout).trim().to_owned();
                self.change(workspace, |r| r.folder = Some(at))?;
            }
            Ok(())
        };
        match done.await {
            Ok(()) => self.phase(workspace, Phase::Ready),
            Err(t) => Err(self.failed(workspace, t)),
        }
    }

    /// Ends the machine. Its work comes here first; with `force` it is ended
    /// even when that fails.
    pub async fn destroy(&self, workspace: &str, force: bool) -> Result<()> {
        let _held = self.turn(workspace).await?;
        let r = self.need(workspace)?;
        let there = self.folder(workspace).await.is_ok() && r.folder.is_some();
        if there && !force {
            if r.phase == Phase::Suspended {
                // It was brought here before it was suspended.
            } else {
                self.fetch(&r).await.context(
                    "its work was not brought here, so the machine stays. --force ends it anyway",
                )?;
            }
        }
        self.phase(workspace, Phase::Destroying)?;
        if let Ok(h) = self.host(&r) {
            let _ = h.sign_out().await;
        }
        if let Err(t) = self.run(&r, &r.recipe.destroy).await {
            return Err(self.failed(workspace, t));
        }
        self.dropped(&r).await
    }

    /// Takes a machine off the list without ending it, as when it is gone at
    /// its provider already.
    pub async fn forget(&self, workspace: &str) -> Result<()> {
        let _held = self.turn(workspace).await?;
        self.dropped(&self.need(workspace)?).await
    }

    async fn dropped(&self, r: &Rented) -> Result<()> {
        let workspace = r.workspace.as_str();
        machines::update(&self.state, |all| all.retain(|x| x.workspace != workspace)).map_err(e)?;
        Hosts::update(&self.home, |all| all.remove(&r.host))?;
        if let Ok(k) = machines::known_hosts_file(&self.state, workspace) {
            let _ = std::fs::remove_file(k);
        }
        let base = format!("refs/director/machine/{workspace}");
        let _ = git(&self.repo, None, &["update-ref", "-d", &base]).await;
        Ok(())
    }
}

/// What a recipe can do, for people.
pub fn commands(r: &Recipe) -> Vec<(&'static str, &str)> {
    let mut all = vec![("create", r.create.as_str())];
    if let (Some(s), Some(u)) = (&r.suspend, &r.resume) {
        all.push(("suspend", s));
        all.push(("resume", u));
    }
    all.push(("destroy", &r.destroy));
    all
}
