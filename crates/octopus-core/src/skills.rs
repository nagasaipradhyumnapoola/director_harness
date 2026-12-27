//! Skill Engine (spec §36) and Automatic Skill Router (spec §39).
//!
//! Skills are Agent Skills packages (`SKILL.md` with YAML frontmatter, plus
//! `scripts/`, `references/`, `assets/` and anything else), kept whole and
//! owned by Octopus rather than by any one agent conversation. Four scopes,
//! in rising precedence: global (`~/.octopus/skills`), agent
//! (`~/.octopus/agent-skills/<agent>`), project (`.octopus/skills`) and
//! task (`--skill <path>`). A same-name skill in a higher scope shadows the
//! lower ones, and the shadowing is reported.
//!
//! Skills instruct; they never outrank the task, the project's rules or the
//! checks (the compiled context says so), and their scripts are never run by
//! Octopus: on import they are recorded, not made executable. A cloned
//! repository's project skills are its authors' instructions, so they are
//! routed only once the user trusts them, like project policies.
//!
//! Routing is deterministic: the objective's words against each skill's
//! name, keywords and description (stage 1, the index), filtered by the
//! project's languages and nudged by known failures. Selected skills give
//! their `SKILL.md` body (stage 2); their other files are read on demand
//! with `read_skill_file` (stage 3).

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    process::Command,
};

use chrono::{DateTime, Utc};
use octopus_contracts::{ProjectTwin, ToolSpec};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{context::SelectedSkill, home};

pub const SKILL_FILE: &str = "SKILL.md";
/// Provenance of an imported package, written next to its `SKILL.md`.
pub const SOURCE_FILE: &str = ".octopus-source.json";
/// Per-scope choices: disabled, pinned, excluded.
pub const SETTINGS_FILE: &str = "settings.json";
pub const PROJECT_DIR: &str = ".octopus/skills";
pub const TRUST_FILE: &str = "trusted_skills.txt";

const MAX_SKILL_MD: u64 = 256 * 1024;
const MAX_FILES: usize = 2000;
const MAX_IMPORT_BYTES: u64 = 50 * 1024 * 1024;
const MAX_READ: usize = 100 * 1024;

/// Where a skill comes from. Ordered by precedence, lowest first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Global,
    Agent,
    Project,
    Task,
}

impl Scope {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::Agent => "agent",
            Self::Project => "project",
            Self::Task => "task",
        }
    }
}

/// Where an imported package came from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Provenance {
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    pub imported_at: DateTime<Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// Files that look runnable. Octopus never runs them.
    #[serde(default)]
    pub scripts: Vec<String>,
}

/// The frontmatter fields Octopus reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Meta {
    pub name: String,
    pub description: String,
    pub license: Option<String>,
    /// Extra words the router matches (`keywords`, or `metadata.keywords`).
    pub keywords: Vec<String>,
    /// Languages the skill is for; it is not routed to other projects.
    pub languages: Vec<String>,
}

/// One skill package.
#[derive(Debug, Clone, Serialize)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub scope: Scope,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub dir: PathBuf,
    #[serde(skip)]
    pub body: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    pub keywords: Vec<String>,
    pub languages: Vec<String>,
    /// Package files other than `SKILL.md`, relative, with `/`.
    pub files: Vec<String>,
    pub scripts: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<Provenance>,
    /// SHA-256 over every file's path and bytes.
    pub fingerprint: String,
}

/// A scope's choices. Skill names, not paths.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// Never routed, never activated (except by name, by hand).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub disabled: BTreeSet<String>,
    /// Always activated.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub pinned: BTreeSet<String>,
    /// Not for this project (or, in the global settings, anywhere).
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub excluded: BTreeSet<String>,
}

impl Settings {
    pub fn load(root: &Path) -> Self {
        std::fs::read_to_string(root.join(SETTINGS_FILE))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, root: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(root)?;
        let text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(root.join(SETTINGS_FILE), text + "\n")
    }
}

pub fn global_root(home: &Path) -> PathBuf {
    home.join("skills")
}

pub fn agent_root(home: &Path, agent: &str) -> PathBuf {
    home.join("agent-skills").join(agent)
}

pub fn project_root(repo: &Path) -> PathBuf {
    repo.join(octopus_contracts::before::in_project(repo, "skills"))
}

/// Agent Skills naming: lowercase letters, digits and single hyphens, at
/// most 64 characters.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
}

// ---------------------------------------------------------------- parsing

fn unquote(s: &str) -> String {
    let s = s.trim();
    for q in ['"', '\''] {
        if s.len() >= 2 && s.starts_with(q) && s.ends_with(q) {
            return s[1..s.len() - 1].to_owned();
        }
    }
    s.to_owned()
}

fn indent(l: &str) -> usize {
    l.len() - l.trim_start().len()
}

/// The YAML subset skill frontmatter uses: `key: value`, quoted values,
/// inline (`[a, b]`) and block (`- a`) lists, folded and literal block
/// scalars (`>`, `|`), and one level of nested map (`metadata:`), flattened
/// to `metadata.key`. Values are lists; a scalar is a list of one.
fn parse_frontmatter(lines: &[&str]) -> BTreeMap<String, Vec<String>> {
    fn value(rest: &str) -> Vec<String> {
        let rest = rest.trim();
        if rest.starts_with('[') && rest.ends_with(']') {
            return rest[1..rest.len() - 1]
                .split(',')
                .map(unquote)
                .filter(|s| !s.is_empty())
                .collect();
        }
        vec![unquote(rest)]
    }
    let mut out = BTreeMap::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || indent(line) > 0 {
            continue;
        }
        let Some((key, rest)) = t.split_once(':') else {
            continue;
        };
        let key = key.trim().to_owned();
        let rest = rest.trim();
        // Indented lines that belong to this key.
        let start = i;
        while i < lines.len() && (lines[i].trim().is_empty() || indent(lines[i]) > 0) {
            i += 1;
        }
        let block: Vec<&str> = lines[start..i]
            .iter()
            .copied()
            .filter(|l| !l.trim().is_empty())
            .collect();
        if matches!(rest, ">" | ">-" | ">+" | "|" | "|-" | "|+") {
            let sep = if rest.starts_with('>') { " " } else { "\n" };
            let text: Vec<&str> = block.iter().map(|l| l.trim()).collect();
            out.insert(key, vec![text.join(sep)]);
        } else if rest.is_empty() {
            if block
                .iter()
                .all(|l| l.trim_start().starts_with("- ") || l.trim() == "-")
            {
                let items = block
                    .iter()
                    .map(|l| unquote(l.trim_start().trim_start_matches('-')))
                    .filter(|s| !s.is_empty())
                    .collect();
                out.insert(key, items);
            } else {
                for l in block {
                    if let Some((k, v)) = l.trim().split_once(':') {
                        out.insert(format!("{key}.{}", k.trim()), value(v));
                    }
                }
            }
        } else {
            out.insert(key, value(rest));
        }
    }
    out
}

/// Splits `SKILL.md` into its frontmatter and its body, and checks the
/// required fields.
pub fn parse_skill_md(text: &str) -> Result<(Meta, String), String> {
    let text = text.trim_start_matches('\u{feff}');
    let mut lines = text.lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return Err("SKILL.md must start with a `---` frontmatter block".into());
    }
    let mut front = Vec::new();
    let mut closed = false;
    for l in lines.by_ref() {
        if l.trim_end() == "---" {
            closed = true;
            break;
        }
        front.push(l);
    }
    if !closed {
        return Err("SKILL.md frontmatter is not closed with `---`".into());
    }
    let body = lines.collect::<Vec<_>>().join("\n").trim().to_owned();
    let map = parse_frontmatter(&front);
    let one = |k: &str| {
        map.get(k)
            .and_then(|v| v.first())
            .cloned()
            .filter(|s| !s.is_empty())
    };
    let list = |k: &str| -> Vec<String> {
        let items = map
            .get(k)
            .or_else(|| map.get(&format!("metadata.{k}")))
            .cloned()
            .unwrap_or_default();
        items
            .iter()
            .flat_map(|s| s.split(','))
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty())
            .collect()
    };
    let name = one("name").ok_or("SKILL.md has no `name`")?;
    if !valid_name(&name) {
        return Err(format!(
            "skill name `{name}` must be lowercase letters, digits and single hyphens, at most 64 characters"
        ));
    }
    let description = one("description").ok_or("SKILL.md has no `description`")?;
    if description.chars().count() > 1024 {
        return Err("skill description is over 1024 characters".into());
    }
    Ok((
        Meta {
            name,
            description,
            license: one("license"),
            keywords: list("keywords"),
            languages: list("languages"),
        },
        body,
    ))
}

// ---------------------------------------------------------------- loading

fn is_script(rel: &str) -> bool {
    rel.starts_with("scripts/")
        || Path::new(rel)
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| {
                matches!(
                    e.to_ascii_lowercase().as_str(),
                    "sh" | "bash"
                        | "zsh"
                        | "ps1"
                        | "bat"
                        | "cmd"
                        | "py"
                        | "js"
                        | "mjs"
                        | "cjs"
                        | "ts"
                        | "rb"
                        | "pl"
                        | "php"
                        | "exe"
                )
            })
}

/// The package's files, relative with `/`: hidden entries (`.git`, the
/// provenance file) and symbolic links are skipped and never followed.
fn package_files(dir: &Path) -> std::io::Result<Vec<String>> {
    let mut out = Vec::new();
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        for entry in std::fs::read_dir(dir.join(&rel))? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let ty = entry.file_type()?;
            let child = rel.join(&name);
            if ty.is_dir() {
                stack.push(child);
            } else if ty.is_file() {
                out.push(child.to_string_lossy().replace('\\', "/"));
                if out.len() > MAX_FILES {
                    return Err(std::io::Error::other(format!(
                        "more than {MAX_FILES} files"
                    )));
                }
            }
        }
    }
    out.sort();
    Ok(out)
}

fn fingerprint(dir: &Path, files: &[String]) -> std::io::Result<String> {
    let mut acc = String::new();
    for rel in std::iter::once(SKILL_FILE).chain(files.iter().map(String::as_str)) {
        let bytes = std::fs::read(dir.join(rel))?;
        acc.push_str(rel);
        acc.push('\0');
        acc.push_str(&octopus_tools::sha256_bytes(&bytes));
        acc.push('\0');
    }
    Ok(octopus_tools::sha256_hex(&acc))
}

fn read_skill_md(dir: &Path) -> Result<(Meta, String), String> {
    let md = dir.join(SKILL_FILE);
    let meta = std::fs::symlink_metadata(&md).map_err(|e| format!("{}: {e}", md.display()))?;
    if !meta.is_file() {
        return Err(format!("{} is not a regular file", md.display()));
    }
    if meta.len() > MAX_SKILL_MD {
        return Err(format!("{} is over {MAX_SKILL_MD} bytes", md.display()));
    }
    let text = std::fs::read_to_string(&md).map_err(|e| format!("{}: {e}", md.display()))?;
    parse_skill_md(&text)
}

/// Loads the package in `dir`. Its folder must carry the skill's name.
pub fn load_skill(dir: &Path, scope: Scope, agent: Option<&str>) -> Result<Skill, String> {
    let (meta, body) = read_skill_md(dir)?;
    let folder = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    if folder != meta.name {
        return Err(format!(
            "{} declares the name `{}`; its folder must have that name",
            dir.display(),
            meta.name
        ));
    }
    let files: Vec<String> = package_files(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .into_iter()
        .filter(|f| f != SKILL_FILE)
        .collect();
    let source = std::fs::read_to_string(dir.join(SOURCE_FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok());
    Ok(Skill {
        fingerprint: fingerprint(dir, &files).map_err(|e| format!("{}: {e}", dir.display()))?,
        scripts: files.iter().filter(|f| is_script(f)).cloned().collect(),
        name: meta.name,
        description: meta.description,
        scope,
        agent: agent.map(str::to_owned),
        dir: dir.to_path_buf(),
        body,
        license: meta.license,
        keywords: meta.keywords,
        languages: meta.languages,
        files,
        source,
    })
}

/// Package folders directly under `root`.
fn packages_in(root: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .filter(|p| p.join(SKILL_FILE).is_file())
        .collect();
    out.sort();
    out
}

/// Every skill Octopus can see for one project, one per name.
#[derive(Debug, Clone, Default)]
pub struct Library {
    /// The skill used for each name (the highest scope), sorted by name.
    pub skills: Vec<Skill>,
    /// Same-name copies in lower scopes, which are not used.
    pub shadowed: Vec<Skill>,
    /// Packages that could not be read, and why.
    pub problems: Vec<String>,
    pub global: Settings,
    pub project: Settings,
    pub repo: String,
    /// Over every project skill: what the user trusts.
    pub project_fingerprint: String,
    pub project_trusted: bool,
}

/// How the user's choices apply to one skill.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Status {
    pub disabled: bool,
    pub excluded: bool,
    pub pinned: bool,
    /// False for project skills the user has not trusted.
    pub trusted: bool,
}

impl Status {
    pub const fn routable(self) -> bool {
        !self.disabled && !self.excluded && self.trusted
    }
}

impl Library {
    /// Loads the global, agent, project and task scopes. `task` paths are
    /// package folders, or folders of packages, given for this run.
    pub fn load(home: Option<&Path>, repo: &Path, agent: Option<&str>, task: &[PathBuf]) -> Self {
        let mut found = Vec::new();
        let mut problems = Vec::new();
        let mut roots: Vec<(PathBuf, Scope, Option<&str>)> = Vec::new();
        if let Some(h) = home {
            roots.push((global_root(h), Scope::Global, None));
            if let Some(a) = agent {
                roots.push((agent_root(h, a), Scope::Agent, Some(a)));
            }
        }
        roots.push((project_root(repo), Scope::Project, None));
        for (root, scope, agent) in &roots {
            for dir in packages_in(root) {
                match load_skill(&dir, *scope, *agent) {
                    Ok(s) => found.push(s),
                    Err(e) => problems.push(e),
                }
            }
        }
        for t in task {
            let dirs = if t.join(SKILL_FILE).is_file() {
                vec![t.clone()]
            } else {
                packages_in(t)
            };
            if dirs.is_empty() {
                problems.push(format!("{}: no SKILL.md there", t.display()));
            }
            for dir in dirs {
                match load_skill(&dir, Scope::Task, None) {
                    Ok(s) => found.push(s),
                    Err(e) => problems.push(e),
                }
            }
        }
        // Highest scope first within each name.
        found.sort_by(|a, b| a.name.cmp(&b.name).then(b.scope.cmp(&a.scope)));
        let mut skills: Vec<Skill> = Vec::new();
        let mut shadowed = Vec::new();
        for s in found {
            if skills.last().is_some_and(|w| w.name == s.name) {
                shadowed.push(s);
            } else {
                skills.push(s);
            }
        }
        let mut acc = String::new();
        for s in skills
            .iter()
            .chain(&shadowed)
            .filter(|s| s.scope == Scope::Project)
        {
            acc.push_str(&s.name);
            acc.push('\0');
            acc.push_str(&s.fingerprint);
            acc.push('\0');
        }
        let has_project = !acc.is_empty();
        let project_fingerprint = octopus_tools::sha256_hex(&acc);
        let repo_id = repo
            .canonicalize()
            .unwrap_or_else(|_| repo.to_path_buf())
            .to_string_lossy()
            .into_owned();
        let project_trusted = !has_project
            || home::is_trusted(
                home,
                TRUST_FILE,
                &format!("{repo_id}\t{project_fingerprint}"),
            );
        // An untrusted project skill must not hide a trusted copy of the
        // same name: the trusted one is used, the project one is shadowed.
        if !project_trusted {
            for w in &mut skills {
                if w.scope != Scope::Project {
                    continue;
                }
                let best = shadowed
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.name == w.name && s.scope != Scope::Project)
                    .max_by_key(|(_, s)| s.scope)
                    .map(|(i, _)| i);
                if let Some(i) = best {
                    std::mem::swap(w, &mut shadowed[i]);
                }
            }
        }
        Self {
            skills,
            shadowed,
            problems,
            global: home
                .map(|h| Settings::load(&global_root(h)))
                .unwrap_or_default(),
            project: Settings::load(&project_root(repo)),
            repo: repo_id,
            project_fingerprint,
            project_trusted,
        }
    }

    pub fn get(&self, name: &str) -> Option<&Skill> {
        self.skills.iter().find(|s| s.name == name)
    }

    pub fn status(&self, s: &Skill) -> Status {
        let any = |f: fn(&Settings) -> &BTreeSet<String>| {
            f(&self.global).contains(&s.name) || f(&self.project).contains(&s.name)
        };
        Status {
            disabled: any(|x| &x.disabled),
            excluded: any(|x| &x.excluded),
            pinned: any(|x| &x.pinned),
            trusted: s.scope != Scope::Project || self.project_trusted,
        }
    }

    /// Records that the user trusts this repository's project skills as
    /// they are now.
    pub fn trust(&self, home: &Path) -> std::io::Result<()> {
        home::add_trusted(
            home,
            TRUST_FILE,
            &format!("{}\t{}", self.repo, self.project_fingerprint),
        )
    }

    /// Selects the skills for a task. Skills given for the task and skills
    /// named by hand (`manual`) always come first, then pinned ones, then
    /// up to `max` that the router matches.
    pub fn route(
        &self,
        objective: &str,
        twin: Option<&ProjectTwin>,
        manual: &[String],
        max: usize,
    ) -> Routed {
        let mut picked: Vec<(&Skill, String)> = Vec::new();
        let mut notes = Vec::new();
        for s in self.skills.iter().filter(|s| s.scope == Scope::Task) {
            picked.push((s, "given for this task".into()));
        }
        for name in manual {
            match self.get(name) {
                Some(s) if !self.status(s).trusted => notes.push(format!(
                    "`{name}` is a project skill this repository ships and you have not trusted yet; \
                     read it with `octopus skills show {name}`, then `octopus skills trust`"
                )),
                Some(s) if !picked.iter().any(|(p, _)| p.name == s.name) => {
                    picked.push((s, "activated by hand".into()));
                }
                Some(_) => {}
                None => notes.push(format!("no skill named `{name}`")),
            }
        }
        for s in &self.skills {
            let st = self.status(s);
            if st.pinned && st.routable() && !picked.iter().any(|(p, _)| p.name == s.name) {
                picked.push((s, "pinned".into()));
            }
        }
        let obj = words(objective);
        let langs: BTreeSet<String> = twin
            .map(|t| t.languages.keys().map(|l| l.to_lowercase()).collect())
            .unwrap_or_default();
        let failures: BTreeSet<String> = twin
            .map(|t| t.known_failures.iter().flat_map(|f| words(f)).collect())
            .unwrap_or_default();
        let mut scored: Vec<(u32, &Skill, String)> = Vec::new();
        for s in &self.skills {
            if picked.iter().any(|(p, _)| p.name == s.name) {
                continue;
            }
            let Some((score, why)) = score(s, &obj, &langs, &failures) else {
                continue;
            };
            let st = self.status(s);
            if !st.trusted {
                notes.push(format!(
                    "project skill `{}` matches the task but this repository's skills are not trusted yet (`octopus skills trust`)",
                    s.name
                ));
            } else if st.routable() {
                scored.push((score, s, why));
            }
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.name.cmp(&b.1.name)));
        // Beside a strong match, a skill scoring under half of it is a
        // stray word ("api" in a deploy task), not a second need.
        let top = scored.first().map_or(0, |x| x.0);
        for (_, s, why) in scored.into_iter().filter(|x| x.0 * 2 >= top).take(max) {
            picked.push((s, why));
        }
        for (i, (a, _)) in picked.iter().enumerate() {
            for (b, _) in &picked[i + 1..] {
                let (x, y) = (words(&a.description), words(&b.description));
                let common = x.intersection(&y).count();
                let union = x.union(&y).count().max(1);
                if common * 2 >= union {
                    notes.push(format!(
                        "skills `{}` and `{}` cover much the same ground; where they disagree, `{}` comes first",
                        a.name, b.name, a.name
                    ));
                }
            }
        }
        Routed {
            selected: picked
                .into_iter()
                .map(|(s, reason)| SelectedSkill {
                    name: s.name.clone(),
                    reason,
                    instructions: s.body.clone(),
                    files: s.files.clone(),
                    dir: s.dir.clone(),
                    version: s.fingerprint.chars().take(12).collect(),
                })
                .collect(),
            notes,
        }
    }
}

/// What the router chose, and what the user should know about it.
#[derive(Debug, Clone, Default)]
pub struct Routed {
    pub selected: Vec<SelectedSkill>,
    pub notes: Vec<String>,
}

// ---------------------------------------------------------------- routing

const STOP: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "into", "when", "use", "using", "your",
    "you", "are", "was", "will", "can", "all", "any", "not", "but", "its", "has", "have", "how",
    "what", "make", "add", "fix", "new", "code", "file", "files", "task", "should", "must", "need",
    "like", "get", "set", "run", "work", "change", "skill", "use", "used", "one", "also", "only",
    "more", "most", "other", "than", "then", "them", "they", "there", "these", "those", "about",
    "which", "while", "where", "each", "such", "some", "help", "helps",
];

fn stem(w: &str) -> String {
    for suffix in ["ing", "ed", "es", "s"] {
        if w.len() > suffix.len() + 3
            && let Some(stem) = w.strip_suffix(suffix)
        {
            return stem.to_owned();
        }
    }
    w.to_owned()
}

/// The content words of `s`, lowercased and lightly stemmed.
pub fn words(s: &str) -> BTreeSet<String> {
    s.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '+' || c == '#'))
        .filter(|w| w.len() >= 3 || matches!(*w, "go" | "js" | "ts" | "ui" | "db" | "c#" | "ci"))
        .filter(|w| !STOP.contains(w))
        .map(stem)
        .collect()
}

/// The router's score for one skill: 3 per name word the objective uses, 2
/// per keyword, 1 per description word, +1 for the project's language and
/// +1 for a known failure it speaks to. Selected at 3 and above, so one
/// shared description word never selects a skill on its own. A skill that
/// names languages is never routed to a project in none of them.
fn score(
    s: &Skill,
    obj: &BTreeSet<String>,
    langs: &BTreeSet<String>,
    failures: &BTreeSet<String>,
) -> Option<(u32, String)> {
    let name = words(&s.name.replace('-', " "));
    let keywords: BTreeSet<String> = s.keywords.iter().flat_map(|k| words(k)).collect();
    let desc = words(&s.description);
    let hit_name: Vec<&String> = obj.intersection(&name).collect();
    let hit_kw: Vec<&String> = obj
        .intersection(&keywords)
        .filter(|w| !name.contains(*w))
        .collect();
    let hit_desc: Vec<&String> = obj
        .intersection(&desc)
        .filter(|w| !name.contains(*w) && !keywords.contains(*w))
        .collect();
    let mut score =
        u32::try_from(3 * hit_name.len() + 2 * hit_kw.len() + hit_desc.len()).unwrap_or(u32::MAX);
    if score == 0 {
        return None;
    }
    let hits: Vec<&str> = hit_name
        .iter()
        .chain(&hit_kw)
        .chain(&hit_desc)
        .map(|w| w.as_str())
        .collect();
    let mut why = vec![format!("the task mentions {}", hits.join(", "))];
    if !s.languages.is_empty() && !langs.is_empty() {
        let own: BTreeSet<String> = s.languages.iter().map(|l| l.to_lowercase()).collect();
        let shared: Vec<&String> = own.intersection(langs).collect();
        if shared.is_empty() {
            return None;
        }
        score += 1;
        why.push(format!("a {} project", shared[0]));
    }
    if failures
        .iter()
        .any(|f| desc.contains(f) || keywords.contains(f))
    {
        score += 1;
        why.push("it speaks to a known failure".into());
    }
    (score >= 3).then(|| (score, why.join("; ")))
}

// ---------------------------------------------------------------- stage 3

pub fn read_skill_file_tool() -> ToolSpec {
    ToolSpec {
        name: "read_skill_file".into(),
        description: "Read a file of a selected skill (its references, templates, scripts, examples), or its SKILL.md in full. Pass `skill` and `path` relative to the skill's folder. Reading a script does not run it.".into(),
        input_schema: json!({"type":"object","properties":{
            "skill":{"type":"string"},
            "path":{"type":"string"}},"required":["skill","path"]}),
    }
}

/// Runs a `read_skill_file` call against the selected skills.
pub fn read_skill_file(skills: &[SelectedSkill], args: &Value) -> (String, bool) {
    let name = args["skill"].as_str().unwrap_or_default();
    let Some(skill) = skills.iter().find(|s| s.name == name) else {
        let names: Vec<&str> = skills.iter().map(|s| s.name.as_str()).collect();
        return (
            format!("no selected skill `{name}`; selected: {}", names.join(", ")),
            true,
        );
    };
    let rel = args["path"]
        .as_str()
        .unwrap_or_default()
        .trim()
        .replace('\\', "/");
    let rel = rel.trim_start_matches("./");
    if rel.is_empty()
        || rel.starts_with('/')
        || rel.contains(':')
        || rel.split('/').any(|p| p == "..")
    {
        return (
            "`path` must be a path inside the skill's folder".into(),
            true,
        );
    }
    // Only the files the package lists (what its fingerprint covers): never
    // a hidden file, never anything reached through a link.
    let listed = rel == SKILL_FILE || skill.files.iter().any(|f| f == rel);
    let path = skill.dir.join(rel);
    let inside = listed
        && match (path.canonicalize(), skill.dir.canonicalize()) {
            (Ok(p), Ok(d)) => p.starts_with(&d) && p.is_file(),
            _ => false,
        };
    if !inside {
        let mut avail = vec![SKILL_FILE.to_owned()];
        avail.extend(skill.files.iter().cloned());
        return (
            format!(
                "`{rel}` is not a file of `{name}`; its files: {}",
                avail.join(", ")
            ),
            true,
        );
    }
    match std::fs::read(&path) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) if text.len() > MAX_READ => (
                format!(
                    "{}\n[cut at {MAX_READ} bytes of {}]",
                    crate::prompt::clip(&text, MAX_READ),
                    text.len()
                ),
                false,
            ),
            Ok(text) => (text, false),
            Err(e) => (
                format!(
                    "`{rel}` is binary ({} bytes); not shown",
                    e.into_bytes().len()
                ),
                false,
            ),
        },
        Err(e) => (e.to_string(), true),
    }
}

// ---------------------------------------------------------------- import

/// A canonical path as people write it: without Windows' `\\?\` prefix.
pub fn display_path(p: &Path) -> String {
    let s = p.to_string_lossy();
    s.strip_prefix(r"\\?\").unwrap_or(&s).to_owned()
}

fn is_git_url(s: &str) -> bool {
    ["https://", "http://", "ssh://", "git://", "git@"]
        .iter()
        .any(|p| s.starts_with(p))
        || (s.ends_with(".git") && !Path::new(s).exists())
}

/// Removes a temporary clone when dropped.
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn git(args: &[&str], cwd: Option<&Path>) -> Result<String, String> {
    let mut c = Command::new("git");
    // Never run a transport that executes commands, and never prompt.
    c.args(["-c", "protocol.ext.allow=never"])
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0");
    if let Some(d) = cwd {
        c.current_dir(d);
    }
    let out = c.output().map_err(|e| format!("git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {}: {}",
            args.first().unwrap_or(&""),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// Copies a package. Symbolic links and hidden entries are skipped, and no
/// file is left executable.
fn copy_package(src: &Path, dst: &Path, budget: &mut u64) -> Result<(), String> {
    let files = package_files(src).map_err(|e| format!("{}: {e}", src.display()))?;
    for rel in
        std::iter::once(SKILL_FILE.to_owned()).chain(files.into_iter().filter(|f| f != SKILL_FILE))
    {
        let from = src.join(&rel);
        let to = dst.join(&rel);
        let len = std::fs::symlink_metadata(&from)
            .map_err(|e| e.to_string())?
            .len();
        *budget = budget
            .checked_sub(len)
            .ok_or_else(|| format!("the package is over {MAX_IMPORT_BYTES} bytes"))?;
        if let Some(p) = to.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        std::fs::copy(&from, &to).map_err(|e| format!("{rel}: {e}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o644));
        }
    }
    Ok(())
}

/// Imports the packages at `source` (a folder holding a `SKILL.md`, a folder
/// of such folders, or a git URL, optionally with `subdir`) into `dest_root`.
/// Every package is checked before any is copied; an existing skill of the
/// same name is never overwritten. Returns the names imported.
pub fn import(source: &str, dest_root: &Path, subdir: Option<&str>) -> Result<Vec<String>, String> {
    if subdir.is_some_and(|s| Path::new(s).is_absolute() || s.split(['/', '\\']).any(|p| p == ".."))
    {
        return Err("the subfolder must be relative and inside the source".into());
    }
    let mut _clone = None;
    let (base, origin, revision) = if is_git_url(source) {
        let nanos = Utc::now().timestamp_nanos_opt().unwrap_or_default();
        let tmp = std::env::temp_dir().join(format!(
            "octopus-skill-import-{}-{nanos}",
            std::process::id()
        ));
        let tmp_s = tmp.to_string_lossy().into_owned();
        _clone = Some(TempDir(tmp.clone()));
        git(
            &["clone", "--depth", "1", "--quiet", "--", source, &tmp_s],
            None,
        )?;
        let rev = git(&["rev-parse", "HEAD"], Some(&tmp)).ok();
        (tmp, source.to_owned(), rev)
    } else {
        let p = Path::new(source)
            .canonicalize()
            .map_err(|e| format!("{source}: {e}"))?;
        let rev = git(&["rev-parse", "HEAD"], Some(&p)).ok();
        (p.clone(), display_path(&p), rev)
    };
    let root = subdir.map_or_else(|| base.clone(), |s| base.join(s));
    let packages = if root.join(SKILL_FILE).is_file() {
        vec![root.clone()]
    } else {
        packages_in(&root)
    };
    if packages.is_empty() {
        return Err(format!("no SKILL.md in {} or its folders", root.display()));
    }
    let mut plan = Vec::new();
    for dir in &packages {
        let (meta, _) = read_skill_md(dir)?;
        let dest = dest_root.join(&meta.name);
        if dest.exists() {
            return Err(format!(
                "a skill named `{}` is already installed at {}; remove it first",
                meta.name,
                dest.display()
            ));
        }
        if plan
            .iter()
            .any(|(m, _, _): &(Meta, PathBuf, PathBuf)| m.name == meta.name)
        {
            return Err(format!(
                "two packages in {source} are named `{}`",
                meta.name
            ));
        }
        plan.push((meta, dir.clone(), dest));
    }
    let mut names = Vec::new();
    for (meta, dir, dest) in plan {
        let mut budget = MAX_IMPORT_BYTES;
        if let Err(e) = copy_package(&dir, &dest, &mut budget) {
            let _ = std::fs::remove_dir_all(&dest);
            return Err(format!("{}: {e}", meta.name));
        }
        let files = package_files(&dest).unwrap_or_default();
        let license = meta.license.clone().or_else(|| {
            files
                .iter()
                .find(|f| f.to_ascii_uppercase().starts_with("LICENSE"))
                .map(|f| format!("see {f}"))
        });
        let provenance = Provenance {
            source: match subdir {
                Some(s) => format!("{origin} ({s})"),
                None => origin.clone(),
            },
            revision: revision.clone(),
            imported_at: Utc::now(),
            license,
            scripts: files.iter().filter(|f| is_script(f)).cloned().collect(),
        };
        let text = serde_json::to_string_pretty(&provenance).map_err(|e| e.to_string())?;
        std::fs::write(dest.join(SOURCE_FILE), text + "\n").map_err(|e| e.to_string())?;
        names.push(meta.name);
    }
    Ok(names)
}

/// Deletes an installed skill from `root`.
pub fn remove(root: &Path, name: &str) -> Result<PathBuf, String> {
    if !valid_name(name) {
        return Err(format!("`{name}` is not a skill name"));
    }
    let dir = root.join(name);
    if !dir.join(SKILL_FILE).is_file() {
        return Err(format!("no skill `{name}` in {}", root.display()));
    }
    std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

// ---------------------------------------------------------------- evaluation

/// Tasks needed on each side before a skill's rates are compared at all.
pub const MIN_COMPARE: u32 = 5;

/// Task states that say something about a skill. Cancelled tasks do not.
const COUNTED: &[&str] = &[
    "VERIFIED",
    "PARTIALLY_VERIFIED",
    "COMPLETED_WITH_LIMITATIONS",
    "FAILED",
];

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct VersionStats {
    pub version: String,
    pub tasks: u32,
    pub verified: u32,
}

/// How tasks went with and without one skill (spec §40), from the journal:
/// real outcomes only, never a model's opinion of the skill.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct SkillStats {
    pub name: String,
    pub tasks_with: u32,
    pub verified_with: u32,
    pub tasks_without: u32,
    pub verified_without: u32,
    /// Its share of the skills section, averaged over the tasks it was in.
    pub avg_tokens: u32,
    pub failures_with: u32,
    pub failures_without: u32,
    pub versions: Vec<VersionStats>,
}

impl SkillStats {
    /// Whether there are enough tasks on both sides to compare.
    pub const fn comparable(&self) -> bool {
        self.tasks_with >= MIN_COMPARE && self.tasks_without >= MIN_COMPARE
    }
}

fn rate(n: u32, of: u32) -> f64 {
    if of == 0 {
        0.0
    } else {
        f64::from(n) / f64::from(of)
    }
}

impl SkillStats {
    pub fn rate_with(&self) -> f64 {
        rate(self.verified_with, self.tasks_with)
    }

    pub fn rate_without(&self) -> f64 {
        rate(self.verified_without, self.tasks_without)
    }
}

/// Per-skill outcomes over the journal's tasks, most used first.
///
/// "Without" is every other finished task in the project, not a controlled
/// trial: tasks that get a skill differ from those that do not, so a gap is
/// a reason to look closer, not proof. `octopus run --no-context` on the
/// same task gives the controlled comparison.
pub fn stats(runs: &[crate::journal::SkillRun]) -> Vec<SkillStats> {
    let done: Vec<&crate::journal::SkillRun> = runs
        .iter()
        .filter(|r| COUNTED.contains(&r.state.as_str()))
        .collect();
    let names: BTreeSet<&str> = done
        .iter()
        .flat_map(|r| r.skills.iter().map(String::as_str))
        .collect();
    let mut out: Vec<SkillStats> = names
        .into_iter()
        .map(|name| {
            let mut st = SkillStats {
                name: name.to_owned(),
                ..SkillStats::default()
            };
            let mut tokens = 0u64;
            let mut versions: BTreeMap<String, (u32, u32)> = BTreeMap::new();
            for r in &done {
                let ok = u32::from(r.state == "VERIFIED");
                if let Some(i) = r.skills.iter().position(|s| s == name) {
                    st.tasks_with += 1;
                    st.verified_with += ok;
                    st.failures_with += r.failures;
                    let n = u32::try_from(r.skills.len()).unwrap_or(1).max(1);
                    tokens += u64::from(r.skill_tokens / n);
                    let v = r
                        .versions
                        .get(i)
                        .cloned()
                        .unwrap_or_else(|| "unrecorded".into());
                    let e = versions.entry(v).or_default();
                    e.0 += 1;
                    e.1 += ok;
                } else {
                    st.tasks_without += 1;
                    st.verified_without += ok;
                    st.failures_without += r.failures;
                }
            }
            st.avg_tokens =
                u32::try_from(tokens / u64::from(st.tasks_with.max(1))).unwrap_or(u32::MAX);
            st.versions = versions
                .into_iter()
                .map(|(version, (tasks, verified))| VersionStats {
                    version,
                    tasks,
                    verified,
                })
                .collect();
            st
        })
        .collect();
    out.sort_by(|a, b| b.tasks_with.cmp(&a.tasks_with).then(a.name.cmp(&b.name)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    }

    fn package(root: &Path, name: &str, front: &str, body: &str) -> PathBuf {
        let dir = root.join(name);
        write(
            &dir,
            SKILL_FILE,
            &format!("---\nname: {name}\n{front}\n---\n{body}\n"),
        );
        dir
    }

    #[test]
    fn stats_compare_tasks_with_and_without_and_split_versions() {
        use crate::journal::SkillRun;
        let run = |state: &str, skills: &[&str], versions: &[&str], failures: u32| SkillRun {
            task_id: String::new(),
            state: state.into(),
            skills: skills.iter().map(|s| (*s).to_owned()).collect(),
            versions: versions.iter().map(|s| (*s).to_owned()).collect(),
            skill_tokens: 400,
            failures,
        };
        let mut runs = Vec::new();
        for i in 0..6 {
            runs.push(run("VERIFIED", &["csv", "style"], &["v1", "s1"], 0));
            runs.push(run(if i < 2 { "VERIFIED" } else { "FAILED" }, &[], &[], 1));
        }
        runs.push(run("VERIFIED", &["csv"], &["v2"], 0));
        runs.push(run("CANCELLED", &["csv"], &["v2"], 0));
        let st = stats(&runs);
        let csv = st.iter().find(|s| s.name == "csv").expect("csv");
        assert_eq!((csv.tasks_with, csv.verified_with), (7, 7));
        assert_eq!((csv.tasks_without, csv.verified_without), (6, 2));
        assert!(csv.comparable());
        assert_eq!(csv.avg_tokens, (6 * 200 + 400) / 7);
        assert_eq!((csv.failures_with, csv.failures_without), (0, 6));
        assert_eq!(
            csv.versions,
            [
                VersionStats {
                    version: "v1".into(),
                    tasks: 6,
                    verified: 6
                },
                VersionStats {
                    version: "v2".into(),
                    tasks: 1,
                    verified: 1
                }
            ]
        );
        assert_eq!(st[0].name, "csv", "most used first");
    }

    #[test]
    fn frontmatter_subset() {
        let text = "---\nname: pdf-tools\ndescription: >\n  Fill and merge\n  PDF forms.\nlicense: \"MIT\"\nkeywords: [pdf, forms]\nmetadata:\n  languages: python, rust\n---\n# Body\n";
        let (m, body) = parse_skill_md(text).expect("parse");
        assert_eq!(m.name, "pdf-tools");
        assert_eq!(m.description, "Fill and merge PDF forms.");
        assert_eq!(m.license.as_deref(), Some("MIT"));
        assert_eq!(m.keywords, ["pdf", "forms"]);
        assert_eq!(m.languages, ["python", "rust"]);
        assert_eq!(body, "# Body");
        let list = "---\nname: x\ndescription: d\nkeywords:\n  - a\n  - \"b c\"\n---\n";
        assert_eq!(
            parse_skill_md(list).expect("parse").0.keywords,
            ["a", "b c"]
        );
        for bad in [
            "no frontmatter",
            "---\nname: X_Y\ndescription: d\n---",
            "---\nname: ok\n---",
            "---\nname: ok\ndescription: d\n",
        ] {
            assert!(parse_skill_md(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn scopes_shadow_by_precedence_and_project_skills_need_trust() {
        let home = tempfile::tempdir().expect("home");
        let repo = tempfile::tempdir().expect("repo");
        package(
            &global_root(home.path()),
            "lint",
            "description: global lint rules",
            "global",
        );
        package(
            &project_root(repo.path()),
            "lint",
            "description: project lint rules",
            "project",
        );
        write(
            &project_root(repo.path()),
            "misnamed/SKILL.md",
            "---\nname: other\ndescription: d\n---\n",
        );
        package(
            &project_root(repo.path()),
            "deploy",
            "description: project deploy steps",
            "deploy",
        );
        let lib = Library::load(Some(home.path()), repo.path(), None, &[]);
        // Untrusted, the project copy cannot hide the trusted global one.
        let lint = lib.get("lint").expect("lint");
        assert_eq!(lint.scope, Scope::Global);
        assert!(lib.status(lint).routable());
        assert_eq!(lib.shadowed.len(), 1);
        assert_eq!(lib.problems.len(), 1, "{:?}", lib.problems);
        assert!(!lib.project_trusted);
        let deploy = lib.get("deploy").expect("deploy");
        assert!(!lib.status(deploy).routable());
        // Nor is it activated by name before the user trusts it.
        let r = lib.route("x", None, &["deploy".into()], 3);
        assert!(
            r.selected.is_empty() && r.notes[0].contains("not trusted"),
            "{:?}",
            r.notes
        );
        lib.trust(home.path()).expect("trust");
        let lib = Library::load(Some(home.path()), repo.path(), None, &[]);
        assert!(lib.project_trusted);
        assert_eq!(lib.get("lint").expect("lint").scope, Scope::Project);
        // A change to a project skill needs trusting again.
        write(
            &project_root(repo.path()),
            "lint/SKILL.md",
            "---\nname: lint\ndescription: changed\n---\n",
        );
        assert!(!Library::load(Some(home.path()), repo.path(), None, &[]).project_trusted);
    }

    #[test]
    fn router_selects_by_name_keywords_and_language_only() {
        let home = tempfile::tempdir().expect("home");
        let repo = tempfile::tempdir().expect("repo");
        let g = global_root(home.path());
        package(
            &g,
            "django-migrations",
            "description: Write safe Django schema migrations.\nlanguages: python",
            "migrate",
        );
        package(
            &g,
            "rust-errors",
            "description: Error handling with thiserror and anyhow.\nlanguages: rust\nkeywords: [error, result]",
            "errors",
        );
        package(
            &g,
            "release-notes",
            "description: Draft release notes from the changelog.",
            "notes",
        );
        package(&g, "pinned-style", "description: House style.", "style");
        let mut st = Settings::default();
        st.pinned.insert("pinned-style".into());
        st.save(&g).expect("save");
        let lib = Library::load(Some(home.path()), repo.path(), None, &[]);
        let twin: ProjectTwin = serde_json::from_value(json!({
            "schema_version": 1, "updated_at": "2026-01-01T00:00:00Z", "version": "v", "files": 10,
            "languages": {"Python": 10}, "manifests": [], "components": [], "entry_points": [],
            "test_commands": []
        }))
        .expect("twin");
        let pick = |obj: &str| -> Vec<String> {
            lib.route(obj, Some(&twin), &[], 3)
                .selected
                .into_iter()
                .map(|s| s.name)
                .collect()
        };
        assert_eq!(
            pick("Add a migration for the new orders table"),
            ["pinned-style", "django-migrations"]
        );
        // A Rust skill never goes to a Python project, whatever the words.
        assert_eq!(
            pick("improve error handling and result types"),
            ["pinned-style"]
        );
        // One shared description word is not enough.
        assert_eq!(pick("update the changelog"), ["pinned-style"]);
        assert_eq!(
            pick("write release notes"),
            ["pinned-style", "release-notes"]
        );
        let r = lib.route("x", None, &["rust-errors".into(), "nope".into()], 3);
        assert_eq!(r.selected[0].name, "rust-errors");
        assert_eq!(r.selected[0].reason, "activated by hand");
        assert!(r.notes.iter().any(|n| n.contains("`nope`")));
    }

    #[test]
    fn import_keeps_the_whole_package_and_records_provenance() {
        let src = tempfile::tempdir().expect("src");
        let dest = tempfile::tempdir().expect("dest");
        let dir = package(
            src.path(),
            "pdf-forms",
            "description: Fill PDF forms.\nlicense: Apache-2.0",
            "Use scripts/fill.py.",
        );
        write(&dir, "scripts/fill.py", "print('x')\n");
        write(&dir, "references/spec.md", "# spec\n");
        write(&dir, ".git/config", "x");
        let names = import(&src.path().to_string_lossy(), dest.path(), None).expect("import");
        assert_eq!(names, ["pdf-forms"]);
        let s = load_skill(&dest.path().join("pdf-forms"), Scope::Global, None).expect("load");
        assert_eq!(s.files, ["references/spec.md", "scripts/fill.py"]);
        let p = s.source.expect("provenance");
        assert_eq!(p.scripts, ["scripts/fill.py"]);
        assert_eq!(p.license.as_deref(), Some("Apache-2.0"));
        assert!(!dest.path().join("pdf-forms/.git").exists());
        // Never overwrites; reports instead.
        assert!(
            import(&src.path().to_string_lossy(), dest.path(), None)
                .expect_err("dup")
                .contains("already installed")
        );
        assert!(import(&src.path().to_string_lossy(), dest.path(), Some("../x")).is_err());
        assert_eq!(
            remove(dest.path(), "pdf-forms").expect("remove"),
            dest.path().join("pdf-forms")
        );
    }

    #[test]
    fn read_skill_file_stays_inside_the_package() {
        let root = tempfile::tempdir().expect("root");
        let dir = package(root.path(), "s", "description: d", "body");
        write(&dir, "references/a.md", "alpha");
        write(root.path(), "secret.txt", "no");
        write(&dir, ".hidden/x.md", "not fingerprinted");
        let sel = vec![SelectedSkill {
            name: "s".into(),
            reason: String::new(),
            instructions: "body".into(),
            files: vec!["references/a.md".into()],
            dir,
            version: "v1".into(),
        }];
        assert_eq!(
            read_skill_file(&sel, &json!({"skill":"s","path":"references/a.md"})),
            ("alpha".into(), false)
        );
        assert!(!read_skill_file(&sel, &json!({"skill":"s","path":"SKILL.md"})).1);
        for bad in [
            "../secret.txt",
            "/etc/passwd",
            "C:/x",
            "references/../../secret.txt",
            "missing.md",
            ".hidden/x.md",
        ] {
            assert!(
                read_skill_file(&sel, &json!({"skill":"s","path":bad})).1,
                "{bad}"
            );
        }
        assert!(read_skill_file(&sel, &json!({"skill":"t","path":"x"})).1);
    }
}
