//! Trusted project policies (spec §29, §33): rules in
//! `.director/policies/*.toml` that hold for every task in the project.
//!
//! A policy is enforced in code where it can be (refused commands, protected
//! paths, required checks) and pinned into the model's context where it
//! cannot (constraints). It is never left to memory retrieval alone.
//!
//! ```toml
//! constraints = ["Money amounts are integers in cents."]
//! protect = ["tests/golden"]
//! deny_commands = ["git push", "npm publish"]
//! required_checks = ["cargo test --workspace"]
//! ```

use std::path::{Path, PathBuf};

use director_contracts::{AcceptanceCriterion, GoalContract};
use director_tools::{Workspace, canonical_protected};
use serde::Deserialize;

/// Where a project's policies live, relative to the repository root.
pub const POLICY_DIR: &str = ".director/policies";

#[derive(Debug, thiserror::Error)]
pub enum PolicyError {
    #[error("reading {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    /// A policy that cannot be read is an error, never an empty policy: a
    /// typo must not silently switch a rule off.
    #[error("{path}: {message}")]
    Parse { path: PathBuf, message: String },
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct PolicyFile {
    #[serde(default)]
    constraints: Vec<String>,
    #[serde(default)]
    protect: Vec<String>,
    #[serde(default)]
    deny_commands: Vec<String>,
    #[serde(default)]
    required_checks: Vec<String>,
}

/// The project's policies, merged from every file in name order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Policies {
    /// Files they came from, relative to the repository.
    pub files: Vec<String>,
    pub constraints: Vec<String>,
    pub protect: Vec<String>,
    pub deny_commands: Vec<String>,
    pub required_checks: Vec<String>,
}

impl Policies {
    /// Loads `<repo>/.director/policies/*.toml`. No directory means no
    /// policies.
    pub fn load(repo: &Path) -> Result<Self, PolicyError> {
        let dir = repo.join(POLICY_DIR);
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(source) => return Err(PolicyError::Io { path: dir, source }),
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_file() && p.extension().is_some_and(|x| x == "toml"))
            .collect();
        paths.sort();
        let mut out = Self::default();
        for path in paths {
            let text = std::fs::read_to_string(&path).map_err(|source| PolicyError::Io {
                path: path.clone(),
                source,
            })?;
            let file: PolicyFile = toml::from_str(&text).map_err(|e| PolicyError::Parse {
                path: path.clone(),
                message: e.message().to_owned(),
            })?;
            let name = path.file_name().map_or_else(String::new, |n| {
                format!("{POLICY_DIR}/{}", n.to_string_lossy())
            });
            out.files.push(name);
            merge(&mut out.constraints, file.constraints);
            merge(&mut out.protect, file.protect);
            merge(&mut out.deny_commands, file.deny_commands);
            merge(&mut out.required_checks, file.required_checks);
        }
        Ok(out)
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Adds the policies to a Goal Contract: constraints pinned, required
    /// checks as regression checks, the protected paths and the policy
    /// folder itself protected. Returns warnings for paths that do not exist.
    pub fn apply(&self, goal: &mut GoalContract, ws: &Workspace) -> Vec<String> {
        let mut warnings = Vec::new();
        if self.is_empty() {
            return warnings;
        }
        merge(&mut goal.constraints, self.constraints.clone());
        for c in &self.required_checks {
            let known = goal
                .acceptance_criteria
                .iter()
                .any(|k| k.check_command.as_deref() == Some(c.as_str()));
            if !known {
                goal.acceptance_criteria
                    .push(AcceptanceCriterion::regression(
                        format!("`{c}` keeps passing (project policy)"),
                        c.clone(),
                    ));
            }
        }
        let wanted = self.protect.iter().map(String::as_str).chain([POLICY_DIR]);
        for p in wanted {
            match canonical_protected(ws, p) {
                Some(rel) if ws.root().join(&rel).exists() => {
                    if !goal.protected_paths.contains(&rel) {
                        goal.protected_paths.push(rel);
                    }
                }
                _ => warnings.push(format!(
                    "a policy protects {p}, which is not in the repository"
                )),
            }
        }
        warnings
    }
}

/// Appends trimmed, non-empty, not yet present entries.
fn merge(into: &mut Vec<String>, more: Vec<String>) {
    for m in more {
        let m = m.trim();
        if !m.is_empty() && !into.iter().any(|x| x == m) {
            into.push(m.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, name: &str, text: &str) {
        let dir = root.join(POLICY_DIR);
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(dir.join(name), text).expect("write");
    }

    #[test]
    fn files_merge_in_name_order_without_duplicates() {
        let tmp = tempfile::tempdir().expect("tmp");
        write(
            tmp.path(),
            "b.toml",
            "constraints = [\"Use cents.\"]\ndeny_commands = [\"git push\"]\n",
        );
        write(
            tmp.path(),
            "a.toml",
            "constraints = [\"No new dependencies.\", \"Use cents.\"]\nprotect = [\"tests\"]\nrequired_checks = [\"cargo test\"]\n",
        );
        write(tmp.path(), "notes.md", "not a policy");
        let p = Policies::load(tmp.path()).expect("load");
        assert_eq!(
            p.files,
            [".director/policies/a.toml", ".director/policies/b.toml"]
        );
        assert_eq!(p.constraints, ["No new dependencies.", "Use cents."]);
        assert_eq!(p.protect, ["tests"]);
        assert_eq!(p.deny_commands, ["git push"]);
        assert_eq!(p.required_checks, ["cargo test"]);
    }

    #[test]
    fn applying_pins_rules_adds_checks_and_protects_the_policy_folder() {
        let tmp = tempfile::tempdir().expect("tmp");
        std::fs::create_dir_all(tmp.path().join("tests")).expect("mkdir");
        write(
            tmp.path(),
            "a.toml",
            "constraints = [\"Use cents.\"]\nprotect = [\"./tests/\", \"missing\"]\nrequired_checks = [\"cargo test\"]\n",
        );
        let p = Policies::load(tmp.path()).expect("load");
        let ws = Workspace::new(tmp.path()).expect("ws");
        let mut goal = GoalContract::from_objective(
            "x",
            vec![AcceptanceCriterion::deterministic("t", "cargo test")],
        );
        let warnings = p.apply(&mut goal, &ws);
        assert_eq!(goal.constraints, ["Use cents."]);
        assert_eq!(
            goal.acceptance_criteria.len(),
            1,
            "an existing check is not added twice"
        );
        assert_eq!(goal.protected_paths, ["tests", ".director/policies"]);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("missing"));
    }

    #[test]
    fn no_directory_is_no_policy_but_a_typo_is_an_error() {
        let tmp = tempfile::tempdir().expect("tmp");
        assert!(Policies::load(tmp.path()).expect("load").is_empty());
        write(tmp.path(), "a.toml", "deny_comands = [\"git push\"]\n");
        let err = Policies::load(tmp.path()).expect_err("typo");
        assert!(err.to_string().contains("deny_comands"), "{err}");
        write(tmp.path(), "a.toml", "constraints = \"not a list\"\n");
        assert!(Policies::load(tmp.path()).is_err());
    }
}
