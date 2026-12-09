//! Project Digital Twin (spec §35), built without a model from the
//! workspace's files and Director's own records.
//!
//! Incremental: a manifest is parsed again only when its content hash
//! changed since the stored twin (`.director/twin.json`); counting files and
//! languages is a pass over the content digest that already exists.

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write as _,
    path::Path,
};

use chrono::Utc;
use director_contracts::{Component, Manifest, ProjectTwin, SCHEMA_VERSION, TaskSummary};
use director_tools::{ContentDigest, Workspace};

use crate::journal::Journal;

/// Stored next to the journal.
pub const TWIN_FILE: &str = "twin.json";

const MANIFESTS: &[&str] = &[
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "requirements.txt",
    "requirements-dev.txt",
    "go.mod",
];

/// Paths that are someone else's code even when not git-ignored.
const VENDORED: &[&str] = &[
    "node_modules/",
    "vendor/",
    "site-packages/",
    ".venv/",
    "venv/",
    "target/",
    "dist/",
    "build/",
];

const MAX_ENTRY_POINTS: usize = 20;
const MAX_COMPONENTS: usize = 40;

/// The language of a file, by extension.
pub fn language(path: &str) -> Option<&'static str> {
    let ext = path.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "rs" => "Rust",
        "py" | "pyi" => "Python",
        "js" | "mjs" | "cjs" | "jsx" => "JavaScript",
        "ts" | "tsx" | "mts" | "cts" => "TypeScript",
        "go" => "Go",
        "java" => "Java",
        "kt" | "kts" => "Kotlin",
        "swift" => "Swift",
        "c" | "h" => "C",
        "cc" | "cpp" | "cxx" | "hpp" | "hh" => "C++",
        "cs" => "C#",
        "rb" => "Ruby",
        "php" => "PHP",
        "scala" => "Scala",
        "dart" => "Dart",
        "vue" => "Vue",
        "svelte" => "Svelte",
        "html" | "htm" => "HTML",
        "css" | "scss" | "sass" | "less" => "CSS",
        "sql" => "SQL",
        "sh" | "bash" | "zsh" => "Shell",
        "ps1" | "psm1" => "PowerShell",
        _ => return None,
    })
}

fn vendored(path: &str) -> bool {
    VENDORED
        .iter()
        .any(|v| path.starts_with(v) || path.contains(&format!("/{v}")))
}

fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, n)| n)
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(d, _)| d)
}

/// Builds the twin from the workspace's content digest, reusing manifests
/// from `previous` whose hash did not change.
pub fn build(
    ws: &Workspace,
    digest: &ContentDigest,
    previous: Option<&ProjectTwin>,
) -> ProjectTwin {
    let paths: Vec<&str> = digest
        .files
        .keys()
        .map(String::as_str)
        .filter(|p| !vendored(p))
        .collect();

    let mut languages: BTreeMap<String, usize> = BTreeMap::new();
    for p in &paths {
        if let Some(l) = language(p) {
            *languages.entry(l.to_owned()).or_default() += 1;
        }
    }

    let known: BTreeMap<&str, &Manifest> = previous
        .map(|t| t.manifests.iter().map(|m| (m.path.as_str(), m)).collect())
        .unwrap_or_default();
    let mut manifests = Vec::new();
    for p in paths.iter().filter(|p| MANIFESTS.contains(&file_name(p))) {
        let hash = &digest.files[*p];
        if let Some(m) = known.get(p).filter(|m| &m.hash == hash) {
            manifests.push((*m).clone());
        } else if let Ok(text) = std::fs::read_to_string(ws.root().join(p)) {
            manifests.push(parse_manifest(p, &text, hash.clone()));
        }
    }

    let mut entry_points: BTreeSet<String> = paths
        .iter()
        .filter(|p| is_entry_point(p))
        .map(|p| (*p).to_owned())
        .collect();
    for m in &manifests {
        entry_points.extend(m.entry_points.iter().cloned());
    }

    // A workspace root's command already covers its members.
    let workspace_roots: Vec<(&str, &str)> = manifests
        .iter()
        .filter(|m| !m.members.is_empty())
        .map(|m| (m.ecosystem.as_str(), parent(&m.path)))
        .collect();
    let covered = |m: &Manifest| {
        let dir = parent(&m.path);
        m.members.is_empty()
            && workspace_roots.iter().any(|(eco, root)| {
                *eco == m.ecosystem
                    && dir != *root
                    && (root.is_empty() || dir.starts_with(&format!("{root}/")))
            })
    };
    let mut test_commands: Vec<String> = Vec::new();
    for m in manifests.iter().filter(|m| !covered(m)) {
        if let Some(c) = &m.test_command {
            let dir = parent(&m.path);
            let c = if dir.is_empty() {
                c.clone()
            } else {
                format!("cd {dir} && {c}")
            };
            if !test_commands.contains(&c) {
                test_commands.push(c);
            }
        }
    }
    let python_tests = paths.iter().any(|p| {
        let n = file_name(p);
        (n.starts_with("test_") && n.ends_with(".py")) || n.ends_with("_test.py")
    });
    if python_tests && !test_commands.iter().any(|c| c.contains("pytest")) {
        test_commands.push("pytest".into());
    }

    ProjectTwin {
        schema_version: SCHEMA_VERSION,
        updated_at: Utc::now(),
        version: digest.root.clone(),
        files: paths.len(),
        components: components(&paths, &manifests),
        languages,
        manifests,
        entry_points: entry_points.into_iter().take(MAX_ENTRY_POINTS).collect(),
        test_commands,
        known_failures: previous
            .map(|t| t.known_failures.clone())
            .unwrap_or_default(),
        recent_tasks: previous.map(|t| t.recent_tasks.clone()).unwrap_or_default(),
    }
}

fn is_entry_point(p: &str) -> bool {
    let n = file_name(p);
    let dir = parent(p);
    matches!(n, "main.rs") && (dir == "src" || dir.ends_with("/src"))
        || (n.ends_with(".rs") && (dir == "src/bin" || dir.ends_with("/src/bin")))
        || matches!(n, "__main__.py" | "manage.py")
        || (matches!(n, "main.py" | "app.py" | "main.go") && !dir.contains('/'))
        || (n == "main.go" && dir.starts_with("cmd/"))
        || (matches!(
            n,
            "index.js" | "index.ts" | "main.ts" | "main.js" | "server.js" | "server.ts"
        ) && (dir.is_empty() || dir == "src"))
}

/// Packages (folders with their own manifest) when there are any; otherwise
/// the top-level folders.
fn components(paths: &[&str], manifests: &[Manifest]) -> Vec<Component> {
    let mut roots: BTreeSet<String> = manifests
        .iter()
        .map(|m| parent(&m.path).to_owned())
        .filter(|d| !d.is_empty())
        .collect();
    if roots.is_empty() {
        roots = paths
            .iter()
            .filter_map(|p| p.split_once('/').map(|(d, _)| d.to_owned()))
            .filter(|d| !d.starts_with('.'))
            .collect();
    }
    let mut out: Vec<Component> = roots
        .into_iter()
        .map(|root| {
            let prefix = format!("{root}/");
            let mut langs: BTreeMap<&str, usize> = BTreeMap::new();
            let mut files = 0;
            for p in paths.iter().filter(|p| p.starts_with(&prefix)) {
                files += 1;
                if let Some(l) = language(p) {
                    *langs.entry(l).or_default() += 1;
                }
            }
            let language = langs
                .into_iter()
                .max_by_key(|(_, n)| *n)
                .map(|(l, _)| l.to_owned());
            Component {
                path: root,
                files,
                language,
            }
        })
        .collect();
    out.sort_by(|a, b| b.files.cmp(&a.files).then_with(|| a.path.cmp(&b.path)));
    out.truncate(MAX_COMPONENTS);
    out
}

fn keys(v: Option<&toml::Value>) -> Vec<String> {
    v.and_then(toml::Value::as_table)
        .map(|t| t.keys().cloned().collect())
        .unwrap_or_default()
}

fn json_keys(v: &serde_json::Value) -> Vec<String> {
    v.as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default()
}

/// The package name in a requirement string (`requests>=2; python_version<"3.9"`).
fn requirement_name(req: &str) -> Option<String> {
    let name: String = req
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    (!name.is_empty()).then_some(name)
}

fn str_list(v: Option<&toml::Value>) -> Vec<String> {
    v.and_then(toml::Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(toml::Value::as_str)
                .filter_map(requirement_name)
                .collect()
        })
        .unwrap_or_default()
}

/// Parses one manifest. Unparseable manifests still appear, with what
/// their name tells (the ecosystem), so they are not silently missing.
pub fn parse_manifest(path: &str, text: &str, hash: String) -> Manifest {
    let mut m = Manifest {
        path: path.to_owned(),
        ecosystem: String::new(),
        name: None,
        dependencies: Vec::new(),
        dev_dependencies: Vec::new(),
        members: Vec::new(),
        test_command: None,
        entry_points: Vec::new(),
        hash,
    };
    let dir = parent(path);
    let rel = |p: &str| {
        let p = p.trim_start_matches("./");
        if dir.is_empty() {
            p.to_owned()
        } else {
            format!("{dir}/{p}")
        }
    };
    match file_name(path) {
        "Cargo.toml" => {
            m.ecosystem = "cargo".into();
            if let Ok(t) = text.parse::<toml::Table>() {
                m.name = t
                    .get("package")
                    .and_then(|p| p.get("name"))
                    .and_then(toml::Value::as_str)
                    .map(str::to_owned);
                m.dependencies = keys(t.get("dependencies"));
                m.dev_dependencies = keys(t.get("dev-dependencies"));
                if let Some(ws) = t.get("workspace") {
                    m.dependencies.extend(keys(ws.get("dependencies")));
                    m.members = ws
                        .get("members")
                        .and_then(toml::Value::as_array)
                        .map(|a| {
                            a.iter()
                                .filter_map(|v| v.as_str().map(str::to_owned))
                                .collect()
                        })
                        .unwrap_or_default();
                    m.test_command = Some("cargo test --workspace".into());
                } else if m.name.is_some() {
                    m.test_command = Some("cargo test".into());
                }
            }
        }
        "package.json" => {
            m.ecosystem = "npm".into();
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(text) {
                m.name = v["name"].as_str().map(str::to_owned);
                m.dependencies = json_keys(&v["dependencies"]);
                m.dev_dependencies = json_keys(&v["devDependencies"]);
                let ws = if v["workspaces"].is_array() {
                    &v["workspaces"]
                } else {
                    &v["workspaces"]["packages"]
                };
                m.members = ws
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .filter_map(|x| x.as_str().map(str::to_owned))
                            .collect()
                    })
                    .unwrap_or_default();
                let test = v["scripts"]["test"].as_str().unwrap_or_default();
                // npm init's placeholder only prints an error.
                if !test.is_empty() && !test.contains("no test specified") {
                    m.test_command = Some("npm test".into());
                }
                if let Some(main) = v["main"].as_str() {
                    m.entry_points.push(rel(main));
                }
                match &v["bin"] {
                    serde_json::Value::String(b) => m.entry_points.push(rel(b)),
                    serde_json::Value::Object(o) => m
                        .entry_points
                        .extend(o.values().filter_map(|b| b.as_str()).map(rel)),
                    _ => {}
                }
            }
        }
        "pyproject.toml" => {
            m.ecosystem = "python".into();
            if let Ok(t) = text.parse::<toml::Table>() {
                let project = t.get("project");
                let poetry = t.get("tool").and_then(|x| x.get("poetry"));
                m.name = project
                    .or(poetry)
                    .and_then(|p| p.get("name"))
                    .and_then(toml::Value::as_str)
                    .map(str::to_owned);
                m.dependencies = str_list(project.and_then(|p| p.get("dependencies")));
                m.dependencies.extend(
                    keys(poetry.and_then(|p| p.get("dependencies")))
                        .into_iter()
                        .filter(|k| k != "python"),
                );
                if let Some(opt) = project
                    .and_then(|p| p.get("optional-dependencies"))
                    .and_then(toml::Value::as_table)
                {
                    for v in opt.values() {
                        m.dev_dependencies.extend(str_list(Some(v)));
                    }
                }
                if let Some(groups) = poetry
                    .and_then(|p| p.get("group"))
                    .and_then(toml::Value::as_table)
                {
                    for g in groups.values() {
                        m.dev_dependencies.extend(keys(g.get("dependencies")));
                    }
                }
                let mentions_pytest = text.contains("pytest");
                if mentions_pytest {
                    m.test_command = Some("pytest".into());
                }
            }
        }
        "requirements.txt" | "requirements-dev.txt" => {
            m.ecosystem = "python".into();
            let names = text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with('-'))
                .filter_map(requirement_name);
            if file_name(path) == "requirements.txt" {
                m.dependencies = names.collect();
            } else {
                m.dev_dependencies = names.collect();
            }
        }
        "go.mod" => {
            m.ecosystem = "go".into();
            let mut in_block = false;
            for line in text.lines().map(str::trim) {
                if let Some(module) = line.strip_prefix("module ") {
                    m.name = Some(module.trim().to_owned());
                } else if line.starts_with("require (") {
                    in_block = true;
                } else if in_block && line == ")" {
                    in_block = false;
                } else if let Some(dep) = line.strip_prefix("require ").or(in_block.then_some(line))
                {
                    if let Some(name) = dep
                        .split_whitespace()
                        .next()
                        .filter(|n| !n.starts_with("//"))
                    {
                        m.dependencies.push(name.to_owned());
                    }
                }
            }
            m.test_command = Some("go test ./...".into());
        }
        _ => {}
    }
    m.dependencies.sort();
    m.dependencies.dedup();
    m.dev_dependencies.sort();
    m.dev_dependencies.dedup();
    m
}

/// Adds what Director's journal knows: recent tasks and failures it
/// diagnosed that no verified fix has closed.
pub async fn add_history(twin: &mut ProjectTwin, journal: &Journal) {
    if let Ok(tasks) = journal.recent_tasks(10).await {
        twin.recent_tasks = tasks
            .into_iter()
            .map(|(task_id, objective, state, updated_at)| TaskSummary {
                task_id,
                objective: crate::prompt::first_line(&objective, 160),
                state,
                updated_at,
            })
            .collect();
    }
    if let Ok(records) = journal.failures(None, 50).await {
        let verified_tasks: BTreeSet<String> = twin
            .recent_tasks
            .iter()
            .filter(|t| t.state == "verified")
            .map(|t| t.task_id.clone())
            .collect();
        let mut known: Vec<String> = Vec::new();
        for (rec, res) in records {
            let fixed = res.is_some_and(|r| r.verified)
                || verified_tasks.contains(&rec.task_id.to_string());
            let line = match rec.hypotheses.first().and_then(|h| h.location.as_ref()) {
                Some(l) => format!("{} (suspected cause: {l})", rec.symptom),
                None => rec.symptom.clone(),
            };
            if !fixed && !known.contains(&line) {
                known.push(line);
            }
            if known.len() == 10 {
                break;
            }
        }
        twin.known_failures = known;
    }
}

/// Loads the stored twin, if any.
pub fn load(state_dir: &Path) -> Option<ProjectTwin> {
    let text = std::fs::read_to_string(state_dir.join(TWIN_FILE)).ok()?;
    serde_json::from_str(&text).ok()
}

/// Rebuilds the twin incrementally and stores it.
pub async fn refresh(
    ws: &Workspace,
    state_dir: &Path,
    journal: Option<&Journal>,
) -> std::io::Result<ProjectTwin> {
    let previous = load(state_dir);
    let digest = director_tools::digest_async(ws).await;
    let ws2 = ws.clone();
    let mut twin = tokio::task::spawn_blocking(move || build(&ws2, &digest, previous.as_ref()))
        .await
        .map_err(std::io::Error::other)?;
    if let Some(j) = journal {
        add_history(&mut twin, j).await;
    }
    std::fs::create_dir_all(state_dir)?;
    let json = serde_json::to_string_pretty(&twin).map_err(std::io::Error::other)?;
    std::fs::write(state_dir.join(TWIN_FILE), json)?;
    Ok(twin)
}

/// A compact description for the model, at most about `max_chars`.
pub fn summary(twin: &ProjectTwin, max_chars: usize) -> String {
    let mut s = String::new();
    let mut langs: Vec<_> = twin.languages.iter().collect();
    langs.sort_by(|a, b| b.1.cmp(a.1).then_with(|| a.0.cmp(b.0)));
    let langs: Vec<String> = langs
        .iter()
        .take(5)
        .map(|(l, n)| format!("{l} ({n} files)"))
        .collect();
    let _ = writeln!(
        s,
        "{} files{}",
        twin.files,
        if langs.is_empty() {
            String::new()
        } else {
            format!(": {}", langs.join(", "))
        }
    );
    if !twin.test_commands.is_empty() {
        let _ = writeln!(s, "Tests: {}", twin.test_commands.join("; "));
    }
    if !twin.entry_points.is_empty() {
        let _ = writeln!(s, "Entry points: {}", twin.entry_points.join(", "));
    }
    for m in &twin.manifests {
        let mut deps = m.dependencies.clone();
        let more = deps.len().saturating_sub(12);
        deps.truncate(12);
        let _ = writeln!(
            s,
            "{} ({}{}): {}{}",
            m.path,
            m.ecosystem,
            m.name
                .as_deref()
                .map(|n| format!(", {n}"))
                .unwrap_or_default(),
            if deps.is_empty() {
                "no dependencies".to_owned()
            } else {
                deps.join(", ")
            },
            if more > 0 {
                format!(" and {more} more")
            } else {
                String::new()
            }
        );
    }
    if !twin.components.is_empty() {
        let parts: Vec<String> = twin
            .components
            .iter()
            .take(15)
            .map(|c| match &c.language {
                Some(l) => format!("{} ({l}, {})", c.path, c.files),
                None => format!("{} ({})", c.path, c.files),
            })
            .collect();
        let _ = writeln!(s, "Components: {}", parts.join(", "));
    }
    for f in &twin.known_failures {
        let _ = writeln!(s, "Known failure: {f}");
    }
    crate::prompt::clip(&s, max_chars)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, rel: &str, text: &str) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
        std::fs::write(p, text).expect("write");
    }

    fn project() -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("tmp");
        let r = dir.path();
        write(
            r,
            "Cargo.toml",
            "[workspace]\nmembers = [\"crates/core\"]\n[workspace.dependencies]\nserde = \"1\"\n",
        );
        write(
            r,
            "crates/core/Cargo.toml",
            "[package]\nname = \"core\"\n[dependencies]\ntokio = \"1\"\n[dev-dependencies]\ntempfile = \"3\"\n",
        );
        write(r, "crates/core/src/main.rs", "fn main() {}\n");
        write(r, "crates/core/src/lib.rs", "\n");
        write(
            r,
            "web/package.json",
            "{\"name\":\"web\",\"main\":\"src/index.js\",\"scripts\":{\"test\":\"vitest\"},\"dependencies\":{\"react\":\"19\"},\"devDependencies\":{\"vitest\":\"3\"}}",
        );
        write(r, "web/src/index.js", "\n");
        write(
            r,
            "tools/pyproject.toml",
            "[project]\nname = \"tools\"\ndependencies = [\"requests>=2\", \"rich; python_version>'3.8'\"]\n[tool.pytest.ini_options]\n",
        );
        write(r, "tools/test_x.py", "\n");
        write(r, "node_modules/left-pad/index.js", "\n");
        dir
    }

    #[test]
    fn describes_languages_packages_tests_and_entry_points() {
        let dir = project();
        let ws = Workspace::new(dir.path()).expect("ws");
        let t = build(&ws, &director_tools::digest(&ws), None);
        assert_eq!(t.languages["Rust"], 2);
        assert_eq!(
            t.languages["JavaScript"], 1,
            "node_modules is not the project"
        );
        let m: BTreeMap<&str, &Manifest> =
            t.manifests.iter().map(|m| (m.path.as_str(), m)).collect();
        assert_eq!(m["Cargo.toml"].members, ["crates/core"]);
        assert_eq!(m["crates/core/Cargo.toml"].dependencies, ["tokio"]);
        assert_eq!(m["crates/core/Cargo.toml"].dev_dependencies, ["tempfile"]);
        assert_eq!(m["web/package.json"].dependencies, ["react"]);
        assert_eq!(m["tools/pyproject.toml"].dependencies, ["requests", "rich"]);
        assert_eq!(
            t.test_commands,
            [
                "cargo test --workspace",
                "cd tools && pytest",
                "cd web && npm test"
            ]
        );
        assert!(
            t.entry_points
                .contains(&"crates/core/src/main.rs".to_owned())
        );
        assert!(t.entry_points.contains(&"web/src/index.js".to_owned()));
        let comps: Vec<&str> = t.components.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(comps, ["crates/core", "tools", "web"]);
        let s = summary(&t, 2000);
        assert!(s.contains("Tests: cargo test --workspace"), "{s}");
        assert!(s.contains("web/package.json (npm, web): react"), "{s}");
    }

    #[test]
    fn unchanged_manifests_are_reused_changed_ones_reparsed() {
        let dir = project();
        let ws = Workspace::new(dir.path()).expect("ws");
        let mut first = build(&ws, &director_tools::digest(&ws), None);
        // Mark the stored copy so reuse is visible.
        for m in &mut first.manifests {
            m.dev_dependencies.push("marker".into());
        }
        write(
            dir.path(),
            "web/package.json",
            "{\"name\":\"web\",\"dependencies\":{\"vue\":\"3\"}}",
        );
        let second = build(&ws, &director_tools::digest(&ws), Some(&first));
        let m: BTreeMap<&str, &Manifest> = second
            .manifests
            .iter()
            .map(|m| (m.path.as_str(), m))
            .collect();
        assert!(
            m["crates/core/Cargo.toml"]
                .dev_dependencies
                .contains(&"marker".to_owned())
        );
        assert_eq!(m["web/package.json"].dependencies, ["vue"]);
        assert!(
            !m["web/package.json"]
                .dev_dependencies
                .contains(&"marker".to_owned())
        );
        assert_ne!(first.version, second.version);
    }

    #[test]
    fn go_and_requirements() {
        let g = parse_manifest(
            "go.mod",
            "module example.com/x\n\nrequire (\n\tgithub.com/a/b v1.0.0\n\t// note\n)\nrequire github.com/c/d v2\n",
            String::new(),
        );
        assert_eq!(g.name.as_deref(), Some("example.com/x"));
        assert_eq!(g.dependencies, ["github.com/a/b", "github.com/c/d"]);
        let r = parse_manifest(
            "requirements.txt",
            "# pinned\nflask==3.0\n-r other.txt\nnumpy>=2\n",
            String::new(),
        );
        assert_eq!(r.dependencies, ["flask", "numpy"]);
        let bad = parse_manifest("Cargo.toml", "not = [toml", String::new());
        assert_eq!(bad.ecosystem, "cargo");
    }
}
