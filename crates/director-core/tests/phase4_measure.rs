//! Phase 4 measurements (spec §121): the router picks the right skills on a
//! fixed set of tasks, and the compiled context is a fraction of what
//! loading the whole library and memory would cost, without ever dropping
//! the task or the pinned rules.

use std::path::Path;

use director_contracts::{GoalContract, MemoryCategory};
use director_core::{
    context::{self, ContextBudget, TaskContext},
    memory::{MemoryStore, NewMemory},
    skills::{self, Library},
};
use director_tools::Workspace;

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
    std::fs::write(p, text).expect("write");
}

/// (name, frontmatter after name, body, one reference file's text)
const LIBRARY: &[(&str, &str, &str)] = &[
    (
        "csv-export",
        "description: Write CSV exports with a header row and stable column order.\nkeywords: [csv, export, spreadsheet]",
        "Write the header first. Quote fields containing commas. Use UTF-8 without BOM. Keep column order stable across runs.",
    ),
    (
        "k8s-deploy",
        "description: Deploy services to Kubernetes with Helm charts.\nkeywords: [kubernetes, helm, k8s, cluster]",
        "Use helm upgrade --install with --atomic. Pin chart versions. Never kubectl apply by hand in production.",
    ),
    (
        "rust-errors",
        "description: Define error types in Rust crates with thiserror.\nkeywords: [thiserror, error]\nlanguages: [rust]",
        "One error enum per crate. Use #[from] for wrapped errors. Library crates never use anyhow.",
    ),
    (
        "react-forms",
        "description: Build React forms with validation and accessible labels.\nkeywords: [react, form, validation]\nlanguages: [typescript, javascript]",
        "Every input has a label. Validate on blur and on submit. Show errors next to the field.",
    ),
    (
        "sql-migrations",
        "description: Write reversible SQL database migrations.\nkeywords: [migration, sql, schema, column, table]",
        "Every migration has a down step. Add columns nullable first, backfill, then add constraints.",
    ),
    (
        "pytest-fixtures",
        "description: Structure pytest tests with fixtures and parametrize.\nkeywords: [pytest, fixture, parametrize]\nlanguages: [python]",
        "Put shared fixtures in conftest.py. Parametrize instead of looping. One behaviour per test.",
    ),
    (
        "api-pagination",
        "description: Add cursor pagination to REST API endpoints.\nkeywords: [pagination, paginate, cursor, endpoint]",
        "Return next_cursor, never page numbers. Cursors are opaque. Cap page size at 100.",
    ),
    (
        "structured-logging",
        "description: Emit structured JSON logs with request ids.\nkeywords: [logging, logs, json, structured]",
        "Log JSON objects, one per line. Always include request_id and level. Never log secrets.",
    ),
    (
        "docker-images",
        "description: Build small Docker images with multi-stage builds.\nkeywords: [docker, dockerfile, image, container]",
        "Build in one stage, copy artifacts into a slim runtime stage. Run as a non-root user.",
    ),
    (
        "git-release",
        "description: Cut a release with a changelog entry, version bump and tag.\nkeywords: [release, changelog, version, tag]",
        "Update CHANGELOG.md, bump the version, commit, then tag vX.Y.Z on that commit.",
    ),
];

/// Tasks in a Python project and the skills they should get.
const CASES: &[(&str, &[&str])] = &[
    ("Export the monthly orders to a CSV file", &["csv-export"]),
    (
        "Deploy the API service to the Kubernetes cluster with helm",
        &["k8s-deploy"],
    ),
    (
        "Add a migration that adds an email column to the users table",
        &["sql-migrations"],
    ),
    (
        "Write pytest tests for the parser using fixtures",
        &["pytest-fixtures"],
    ),
    (
        "Paginate the orders API endpoint with a cursor",
        &["api-pagination"],
    ),
    (
        "Switch the service to structured JSON logging",
        &["structured-logging"],
    ),
    (
        "Shrink the Docker image with a multi-stage build",
        &["docker-images"],
    ),
    (
        "Prepare the 2.0 release: update the changelog and tag it",
        &["git-release"],
    ),
    ("Fix the off-by-one bug in the date parser", &[]),
    ("Rename the variable total to grand_total", &[]),
    // Language-specific skills stay out of a project in another language.
    ("Add a new error type with thiserror", &[]),
    ("Build a React signup form with validation", &[]),
];

fn library(home: &Path) {
    let root = skills::global_root(home);
    for (name, meta, body) in LIBRARY {
        write(
            &root,
            &format!("{name}/SKILL.md"),
            &format!("---\nname: {name}\n{meta}\n---\n{body}\n"),
        );
        // A reference file the agent reads only on demand.
        write(
            &root,
            &format!("{name}/references/guide.md"),
            &format!("# {name} guide\n\n{}\n", body.repeat(12)),
        );
    }
}

async fn python_project(dir: &Path) -> (std::path::PathBuf, director_contracts::ProjectTwin) {
    let root = dir.join("repo");
    write(&root, "app.py", "def main():\n    print('x')\n");
    write(
        &root,
        "tests/test_app.py",
        "def test_x():\n    assert True\n",
    );
    let ws = Workspace::new(&root).expect("ws");
    let twin = director_core::twin::refresh(&ws, &root.join(".director"), None)
        .await
        .expect("twin");
    (root, twin)
}

#[tokio::test]
async fn the_router_picks_the_right_skills_on_fixed_tasks() {
    let dir = tempfile::tempdir().expect("tmp");
    let home = dir.path().join("home");
    library(&home);
    let (root, twin) = python_project(dir.path()).await;
    let lib = Library::load(Some(&home), &root, None, &[]);
    assert_eq!(lib.skills.len(), LIBRARY.len(), "{:?}", lib.problems);

    let (mut tp, mut fp, mut fn_) = (0u32, 0u32, 0u32);
    let mut report = String::new();
    for (objective, want) in CASES {
        let got: Vec<String> = lib
            .route(objective, Some(&twin), &[], 3)
            .selected
            .into_iter()
            .map(|s| s.name)
            .collect();
        for g in &got {
            if want.contains(&g.as_str()) {
                tp += 1;
            } else {
                fp += 1;
            }
        }
        for w in *want {
            if !got.iter().any(|g| g == w) {
                fn_ += 1;
            }
        }
        report.push_str(&format!("{objective:<62} want {want:?} got {got:?}\n"));
    }
    let precision = f64::from(tp) / f64::from((tp + fp).max(1));
    let recall = f64::from(tp) / f64::from((tp + fn_).max(1));
    eprintln!(
        "{report}precision {precision:.2}, recall {recall:.2} over {} tasks",
        CASES.len()
    );
    assert_eq!(fp, 0, "no task may get a skill it should not:\n{report}");
    assert!(recall >= 0.85, "recall {recall:.2}:\n{report}");
}

#[tokio::test]
async fn compiled_context_is_a_fraction_of_loading_everything() {
    let dir = tempfile::tempdir().expect("tmp");
    let home = dir.path().join("home");
    library(&home);
    let (root, twin) = python_project(dir.path()).await;
    let memory = MemoryStore::open(&root.join(".director/memory.db"))
        .await
        .expect("memory");
    let mut pinned = NewMemory::from_user(
        MemoryCategory::Security,
        "Never commit files under secrets/.",
    );
    pinned.pinned = true;
    memory.add(pinned).await.expect("add");
    let topics = [
        "orders", "billing", "auth", "search", "email", "reports", "users", "cache",
    ];
    let mut all_memory = String::from("Never commit files under secrets/.\n");
    for i in 0..40 {
        let t = topics[i % topics.len()];
        let s = format!(
            "The {t} module keeps its fixtures in tests/{t}/ and its config in config/{t}_{i}.toml."
        );
        all_memory.push_str(&s);
        all_memory.push('\n');
        memory
            .add(NewMemory::from_user(MemoryCategory::Architecture, s))
            .await
            .expect("add");
    }

    let objective = "Export the monthly orders to a CSV file";
    let goal = GoalContract::from_objective(objective, vec![]);
    let lib = Library::load(Some(&home), &root, None, &[]);
    let routed = lib.route(objective, Some(&twin), &[], 3);

    // Loading everything: the Phase 3 prompt, every skill with its files,
    // every memory record and the project summary.
    let mut everything = director_core::prompt::task_prompt(&goal);
    for s in &lib.skills {
        everything.push_str(&s.body);
        for f in &s.files {
            everything.push_str(&std::fs::read_to_string(s.dir.join(f)).unwrap_or_default());
        }
    }
    everything.push_str(&all_memory);
    everything.push_str(&director_core::twin::summary(&twin, 4000));

    let ctx = TaskContext {
        memory: Some(memory.clone()),
        twin: Some(twin.clone()),
        skills: routed.selected,
        budget: ContextBudget::default(),
        host_tools: None,
    };
    let compiled = context::compile(&goal, &ctx, &root, true).await;
    let (c, e) = (
        context::tokens(&compiled.text),
        context::tokens(&everything),
    );
    eprintln!(
        "compiled {c} tokens vs {e} loading everything ({:.0}%)",
        c as f64 * 100.0 / e as f64
    );
    for s in &compiled.sections {
        eprintln!(
            "  {:<16} {:>5} tokens, {} item(s), {} left out",
            s.name, s.tokens, s.items, s.omitted
        );
    }
    assert!(c * 3 < e, "compiled {c} should be under a third of {e}");
    assert!(compiled.text.contains("## Skill: csv-export"));
    assert!(compiled.text.contains("Never commit files under secrets/."));

    // A budget too small for anything optional still keeps the task and the
    // pinned rule, and says what it left out.
    let tiny = TaskContext {
        budget: ContextBudget {
            memory_tokens: 1,
            skills_tokens: 1,
            project_tokens: 1,
            places_tokens: 1,
        },
        ..ctx
    };
    let squeezed = context::compile(&goal, &tiny, &root, true).await;
    assert!(squeezed.text.contains(objective));
    assert!(squeezed.text.contains("Never commit files under secrets/."));
    assert!(context::tokens(&squeezed.text) < c);
    assert!(
        squeezed.sections.iter().any(|s| s.omitted > 0),
        "{:?}",
        squeezed.sections
    );
}
