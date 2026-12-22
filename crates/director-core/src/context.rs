//! Context Compiler (spec §28–29): the agent's first message, assembled in
//! a fixed order from the task, the project's rules, memory, skills and the
//! digital twin.
//!
//! Mandatory parts are pinned and never trimmed: the objective, the Goal
//! Contract (checks, requirements, protected paths), the project's rules and
//! pinned memory. Everything else gets a token budget and is filled by
//! deterministic relevance, deduplicated, with what did not fit named so the
//! agent can `recall` it (progressive retrieval). The same inputs always give
//! the same text, which keeps provider prompt caches warm.

use std::{collections::BTreeSet, fmt::Write as _, path::Path};

use director_contracts::{ContextSection, GoalContract, MemoryKind, MemoryRecord, ProjectTwin};
use serde_json::{Value, json};

use crate::{memory::MemoryStore, prompt, twin};

/// Token budgets per section (estimated as bytes / 4).
#[derive(Debug, Clone, Copy)]
pub struct ContextBudget {
    pub memory_tokens: usize,
    pub skills_tokens: usize,
    pub project_tokens: usize,
    pub places_tokens: usize,
}

impl Default for ContextBudget {
    fn default() -> Self {
        Self {
            memory_tokens: 800,
            skills_tokens: 3000,
            project_tokens: 600,
            places_tokens: 200,
        }
    }
}

/// A skill the router selected, with the instructions to show (stage 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SelectedSkill {
    pub name: String,
    /// Why it was selected, for the journal and the user.
    pub reason: String,
    /// The SKILL.md body.
    pub instructions: String,
    /// Other files in the package, readable on demand (stage 3).
    pub files: Vec<String>,
    /// The package folder, for `read_skill_file`.
    pub dir: std::path::PathBuf,
    /// Its fingerprint, shortened: which version of the skill was used.
    pub version: String,
}

/// Where the compiler draws from. Everything is optional: with nothing, the
/// result is the plain task prompt.
#[derive(Debug, Clone, Default)]
pub struct TaskContext {
    pub memory: Option<MemoryStore>,
    pub twin: Option<ProjectTwin>,
    pub skills: Vec<SelectedSkill>,
    pub budget: ContextBudget,
    /// Tools the host adds to the run, such as an orchestrated worker's
    /// message bus. Kept by every profile: they are how the worker talks to
    /// the rest of the plan, not scaffolding.
    pub host_tools: Option<std::sync::Arc<dyn HostTools>>,
}

/// Tools a host adds to a native run (spec §51, §52). The runner offers
/// [`HostTools::specs`] and sends every call to one of them here.
#[director_providers::async_trait]
pub trait HostTools: Send + Sync + std::fmt::Debug {
    fn specs(&self) -> Vec<director_contracts::ToolSpec>;
    /// The result text and whether it is an error.
    async fn call(&self, name: &str, args: &serde_json::Value) -> (String, bool);
}

impl TaskContext {
    /// The least a run is given (spec §17, direct): the task and the user's
    /// pinned rules, which no profile may drop. No search, skills or project
    /// description.
    #[must_use]
    pub fn pinned_only(&self) -> Self {
        Self {
            memory: self.memory.clone(),
            twin: None,
            skills: Vec::new(),
            budget: ContextBudget {
                memory_tokens: 0,
                skills_tokens: 0,
                project_tokens: 0,
                ..self.budget
            },
            host_tools: self.host_tools.clone(),
        }
    }
}

/// The compiled first message and what it is made of.
#[derive(Debug, Clone)]
pub struct Compiled {
    pub text: String,
    pub sections: Vec<ContextSection>,
}

pub const fn tokens(text: &str) -> usize {
    text.len().div_ceil(4)
}

/// The files a repository keeps its instructions for agents in.
pub const INSTRUCTION_FILES: &[&str] = &["AGENTS.md", "CLAUDE.md"];
/// How much of each is shown; the agent can read the rest.
const INSTRUCTIONS_MAX: usize = 8 * 1024;

/// The repository's instruction files, as one block, and how many there
/// were. A link of that name is not followed; a file with the same text as
/// one already shown (a `CLAUDE.md` copied from `AGENTS.md`) is shown once.
fn instructions(root: &Path) -> (String, usize) {
    let mut s = String::new();
    let mut seen: Vec<String> = Vec::new();
    for name in INSTRUCTION_FILES {
        let p = root.join(name);
        if !std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_file()) {
            continue;
        }
        let Ok(t) = std::fs::read_to_string(&p) else {
            continue;
        };
        let t = t.trim().to_owned();
        if t.is_empty() || seen.contains(&t) {
            continue;
        }
        if seen.is_empty() {
            s.push_str(
                "\nThe repository's instructions for agents (follow them unless the task, the checks or the protected paths say otherwise):\n",
            );
        }
        let body = if t.len() > INSTRUCTIONS_MAX {
            format!(
                "{}\n(cut at {} KB; read {name} for the rest)",
                prompt::clip(&t, INSTRUCTIONS_MAX),
                INSTRUCTIONS_MAX / 1024
            )
        } else {
            t.clone()
        };
        let _ = write!(s, "\n## {name}\n{body}\n");
        seen.push(t);
    }
    (s, seen.len())
}

fn section(name: &str, text: &str, items: usize, omitted: usize, pinned: bool) -> ContextSection {
    ContextSection {
        name: name.into(),
        tokens: u32::try_from(tokens(text)).unwrap_or(u32::MAX),
        items: u32::try_from(items).unwrap_or(u32::MAX),
        omitted: u32::try_from(omitted).unwrap_or(u32::MAX),
        pinned,
    }
}

const fn kind_label(k: MemoryKind) -> &'static str {
    match k {
        MemoryKind::Instruction => "confirmed",
        MemoryKind::Observation => "verified",
        MemoryKind::Hypothesis => "unverified",
        MemoryKind::Exploratory => "from discussion",
    }
}

fn memory_line(r: &MemoryRecord) -> String {
    format!(
        "- [{} {}] {} ({})\n",
        kind_label(r.kind),
        r.category.as_str().replace('_', " "),
        r.statement,
        r.id
    )
}

/// Words in the objective that name files in the workspace.
fn named_files(objective: &str, root: &Path) -> Vec<String> {
    let mut out = BTreeSet::new();
    for raw in objective
        .split(|c: char| c.is_whitespace() || matches!(c, '`' | '"' | '\'' | ',' | '(' | ')'))
    {
        let w = raw
            .trim_end_matches(['.', ':', ';'])
            .trim_start_matches("./");
        if w.len() < 3 || w.contains("..") || !(w.contains('/') || w.contains('.')) {
            continue;
        }
        if Path::new(w).is_absolute() {
            continue;
        }
        let w = w.replace('\\', "/");
        if root.join(&w).is_file() {
            out.insert(w);
        }
    }
    out.into_iter().collect()
}

/// Compiles the first message for `goal`.
/// `native`: the agent is Director's own model loop, which offers `recall`
/// and `read_skill_file`; an external agent CLI does not have them.
pub async fn compile(
    goal: &GoalContract,
    ctx: &TaskContext,
    root: &Path,
    native: bool,
) -> Compiled {
    let mut text = prompt::task_prompt(goal);
    let mut sections = vec![section("task", &text, 1, 0, true)];
    let b = ctx.budget;

    // Project memory: pinned records always, then the best matches that fit.
    let mut memory_paths: Vec<String> = Vec::new();
    if let Some(store) = &ctx.memory {
        let pinned = store
            .list(&crate::memory::Filter {
                pinned_only: true,
                ..Default::default()
            })
            .await
            .unwrap_or_default();
        if !pinned.is_empty() {
            let mut s = String::from("\nPinned project memory (always applies):\n");
            for r in &pinned {
                s.push_str(&memory_line(r));
            }
            sections.push(section("pinned memory", &s, pinned.len(), 0, true));
            text.push_str(&s);
        }
        let shown: BTreeSet<String> = pinned.iter().map(|r| r.statement.clone()).collect();
        // No memory budget: pinned records only, not even a pointer to more.
        let matches: Vec<MemoryRecord> = if b.memory_tokens == 0 {
            Vec::new()
        } else {
            store
                .search(&goal.user_objective, 30)
                .await
                .unwrap_or_default()
                .into_iter()
                .filter(|r| !r.pinned && !shown.contains(&r.statement))
                .collect()
        };
        let mut s = String::new();
        let mut used = 0;
        for r in &matches {
            let line = memory_line(r);
            if tokens(&s) + tokens(&line) > b.memory_tokens {
                break;
            }
            s.push_str(&line);
            memory_paths.extend(r.applies_to.iter().cloned());
            used += 1;
        }
        let omitted = matches.len() - used;
        if used > 0 || omitted > 0 {
            let mut block = String::from(
                "\nFrom project memory (what earlier work established; verified and confirmed entries outrank unverified ones):\n",
            );
            block.push_str(&s);
            match (omitted, native) {
                (0, true) => {
                    block.push_str("Call `recall` to search project memory for anything else.\n")
                }
                (0, false) => {}
                (n, true) => {
                    let _ = writeln!(
                        block,
                        "{n} more matching record(s) were left out; call `recall` with a query or an id to read them."
                    );
                }
                (n, false) => {
                    let _ = writeln!(block, "{n} more matching record(s) were left out.");
                }
            }
            sections.push(section("memory", &block, used, omitted, false));
            text.push_str(&block);
        }
    }

    // The repository's own instructions for agents (O-A12). An external
    // agent reads these files itself.
    if native {
        let (s, n) = instructions(root);
        if n > 0 {
            sections.push(section("instructions", &s, n, 0, true));
            text.push_str(&s);
        }
    }

    // Selected skills (stage 2: their instructions), below the rules.
    if !ctx.skills.is_empty() {
        let mut s = String::from(
            "\nSkills selected for this task (follow them unless the task, the project rules or the checks say otherwise):\n",
        );
        let mut used = 0;
        for k in &ctx.skills {
            let mut one = format!("\n## Skill: {}\n{}\n", k.name, k.instructions.trim());
            if native && !k.files.is_empty() {
                let _ = writeln!(
                    one,
                    "(Its other files, readable with `read_skill_file`: {})",
                    k.files.join(", ")
                );
            }
            if used > 0 && tokens(&s) + tokens(&one) > b.skills_tokens {
                continue;
            }
            if tokens(&one) > b.skills_tokens {
                one = prompt::clip(&one, b.skills_tokens * 4);
                one.push_str(
                    "\n(cut to fit; `read_skill_file` with path SKILL.md reads it whole)\n",
                );
            }
            s.push_str(&one);
            used += 1;
        }
        let omitted = ctx.skills.len() - used;
        sections.push(section("skills", &s, used, omitted, false));
        text.push_str(&s);
    }

    // The digital twin: what the project is made of.
    if let Some(t) = &ctx.twin {
        let s = format!(
            "\nAbout this project (from its files):\n{}",
            twin::summary(t, b.project_tokens * 4)
        );
        sections.push(section("project", &s, 1, 0, false));
        text.push_str(&s);
    }

    // Places to look first: files the task names, files memory ties to it.
    let mut places: Vec<String> = named_files(&goal.user_objective, root);
    for p in memory_paths {
        if !places.contains(&p) && root.join(&p).is_file() {
            places.push(p);
        }
    }
    if !places.is_empty() {
        let mut s = String::from("\nPlaces to look first:\n");
        let mut used = 0;
        for p in &places {
            let line = format!("- {p}\n");
            if tokens(&s) + tokens(&line) > b.places_tokens {
                break;
            }
            s.push_str(&line);
            used += 1;
        }
        sections.push(section("places", &s, used, places.len() - used, false));
        text.push_str(&s);
    }

    Compiled { text, sections }
}

/// The `recall` tool: project memory on demand.
pub fn recall_tool() -> director_contracts::ToolSpec {
    director_contracts::ToolSpec {
        name: "recall".into(),
        description: "Search project memory: decisions, requirements, past fixes and failures from earlier work. Pass `query` (keywords) or `id` (a mem_... id).".into(),
        input_schema: json!({"type":"object","properties":{
            "query":{"type":"string"},
            "id":{"type":"string"}}}),
    }
}

/// Runs a `recall` call.
pub async fn recall(store: &MemoryStore, args: &Value) -> (String, bool) {
    if let Some(id) = args["id"].as_str().filter(|s| !s.trim().is_empty()) {
        let Ok(id) = id.trim().parse() else {
            return (
                format!("`{id}` is not a memory id (they look like mem_...)"),
                true,
            );
        };
        return match store.get(id).await {
            Ok(r) if r.valid => {
                let mut s = memory_line(&r);
                if !r.applies_to.is_empty() {
                    let _ = writeln!(s, "  applies to: {}", r.applies_to.join(", "));
                }
                let _ = writeln!(s, "  source: {}", r.source);
                (s, false)
            }
            Ok(r) => (format!("{} was forgotten or replaced", r.id), true),
            Err(e) => (e.to_string(), true),
        };
    }
    let query = args["query"].as_str().unwrap_or_default();
    if query.trim().is_empty() {
        return ("pass `query` or `id`".into(), true);
    }
    match store.search(query, 10).await {
        Ok(hits) if hits.is_empty() => ("no matching memory".into(), false),
        Ok(hits) => (hits.iter().map(memory_line).collect(), false),
        Err(e) => (e.to_string(), true),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::memory::NewMemory;
    use director_contracts::{AcceptanceCriterion, MemoryCategory};

    async fn store() -> MemoryStore {
        let m = MemoryStore::in_memory().await.expect("store");
        let mut pin = NewMemory::from_user(MemoryCategory::Security, "Never log card numbers.");
        pin.pinned = true;
        m.add(pin).await.expect("add");
        let mut fix = NewMemory::from_user(
            MemoryCategory::RootCause,
            "Invoice totals were wrong because rounding happened per line in billing/total.py.",
        );
        fix.kind = MemoryKind::Observation;
        fix.applies_to = vec!["billing/total.py".into()];
        m.add(fix).await.expect("add");
        for i in 0..40 {
            m.add(NewMemory::from_user(
                MemoryCategory::Decision,
                format!("Invoice export format decision number {i} keeps CSV columns stable."),
            ))
            .await
            .expect("add");
        }
        m
    }

    #[tokio::test]
    async fn pinned_parts_survive_any_budget_and_the_rest_is_recallable() {
        let dir = tempfile::tempdir().expect("tmp");
        std::fs::create_dir_all(dir.path().join("billing")).expect("mkdir");
        std::fs::write(dir.path().join("billing/total.py"), "x = 1\n").expect("write");
        let mut goal = GoalContract::from_objective(
            "Fix the invoice total rounding in `billing/total.py`.",
            vec![AcceptanceCriterion::deterministic(
                "tests pass",
                "pytest -q",
            )],
        );
        goal.constraints = vec!["Money amounts are integers in cents.".into()];
        let ctx = TaskContext {
            memory: Some(store().await),
            budget: ContextBudget {
                memory_tokens: 60,
                skills_tokens: 0,
                project_tokens: 0,
                places_tokens: 40,
            },
            ..TaskContext::default()
        };
        let c = compile(&goal, &ctx, dir.path(), true).await;
        for must in [
            "Fix the invoice total rounding",
            "pytest -q",
            "Money amounts are integers in cents.",
            "Never log card numbers.",
        ] {
            assert!(
                c.text.contains(must),
                "pinned `{must}` missing:\n{}",
                c.text
            );
        }
        let mem = c
            .sections
            .iter()
            .find(|s| s.name == "memory")
            .expect("memory");
        assert!(mem.tokens <= 60 + 60, "{mem:?}");
        assert!(mem.omitted > 0 && mem.items >= 1, "{mem:?}");
        assert!(c.text.contains("call `recall`"));
        assert!(c.text.contains("- billing/total.py"), "{}", c.text);
        // Same inputs, same text (stable for prompt caching).
        assert_eq!(compile(&goal, &ctx, dir.path(), true).await.text, c.text);
    }

    #[tokio::test]
    async fn recall_by_query_and_id() {
        let m = store().await;
        let (hits, err) = recall(&m, &json!({"query": "rounding totals"})).await;
        assert!(!err && hits.contains("per line"), "{hits}");
        let id = hits
            .split('(')
            .nth(1)
            .and_then(|s| s.split(')').next())
            .expect("id");
        let (one, err) = recall(&m, &json!({"id": id})).await;
        assert!(
            !err && one.contains("applies to: billing/total.py"),
            "{one}"
        );
        assert!(recall(&m, &json!({})).await.1);
        assert!(recall(&m, &json!({"id": "nope"})).await.1);
    }

    #[tokio::test]
    async fn the_repository_s_instructions_reach_director_s_own_runs() {
        let dir = tempfile::tempdir().expect("tmp");
        let rule = "Never edit generated files under gen/.";
        std::fs::write(dir.path().join("AGENTS.md"), format!("# Rules\n{rule}\n")).expect("w");
        // The same text again is shown once.
        std::fs::write(dir.path().join("CLAUDE.md"), format!("# Rules\n{rule}\n")).expect("w");
        let goal = GoalContract::from_objective("do x", vec![]);
        let c = compile(&goal, &TaskContext::default(), dir.path(), true).await;
        assert_eq!(c.text.matches(rule).count(), 1, "{}", c.text);
        assert!(
            c.sections
                .iter()
                .any(|s| s.name == "instructions" && s.pinned)
        );
        // An external agent reads them itself.
        let c = compile(&goal, &TaskContext::default(), dir.path(), false).await;
        assert!(!c.text.contains(rule));
        // A long file is cut, and says where the rest is.
        std::fs::write(dir.path().join("AGENTS.md"), "x".repeat(20_000)).expect("w");
        std::fs::remove_file(dir.path().join("CLAUDE.md")).expect("rm");
        let c = compile(&goal, &TaskContext::default(), dir.path(), true).await;
        assert!(c.text.contains("read AGENTS.md for the rest") && c.text.len() < 12_000);
    }

    #[tokio::test]
    async fn without_sources_it_is_the_task_prompt() {
        let dir = tempfile::tempdir().expect("tmp");
        let goal = GoalContract::from_objective("do x", vec![]);
        let c = compile(&goal, &TaskContext::default(), dir.path(), true).await;
        assert_eq!(c.text, prompt::task_prompt(&goal));
        assert_eq!(c.sections.len(), 1);
    }
}
