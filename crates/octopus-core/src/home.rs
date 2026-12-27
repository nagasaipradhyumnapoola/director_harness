//! Octopus's per-user directory (`~/.octopus`), for what belongs to the
//! user rather than to one project: global skills, trusted policies.

use std::path::PathBuf;

pub use octopus_contracts::{before::move_home, octopus_home};

/// Where one repository's private state lives (journal, memory, the
/// project description): in the user's home, never in the repository.
/// A repository can only ship files, and the agent's edit tools are
/// confined to the workspace, so neither can plant or rewrite what the
/// agent is later told the project "remembers".
pub fn project_state_dir(home: &std::path::Path, repo: &std::path::Path) -> PathBuf {
    let canonical = repo.canonicalize().unwrap_or_else(|_| repo.to_path_buf());
    let key = octopus_tools::sha256_bytes(canonical.to_string_lossy().as_bytes());
    let name: String = canonical
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
        .take(32)
        .collect();
    home.join("projects").join(format!("{name}-{}", &key[..16]))
}

/// Whether `line` (a repository and a fingerprint) is recorded in the trust
/// file `file` under `home`. Trust is per repository and per exact content:
/// any change to the files needs confirming again.
pub fn is_trusted(home: Option<&std::path::Path>, file: &str, line: &str) -> bool {
    let Some(home) = home else { return false };
    std::fs::read_to_string(home.join(file)).is_ok_and(|t| t.lines().any(|l| l.trim_end() == line))
}

/// Records `line` in the trust file `file` under `home`.
pub fn add_trusted(home: &std::path::Path, file: &str, line: &str) -> std::io::Result<()> {
    if is_trusted(Some(home), file, line) {
        return Ok(());
    }
    std::fs::create_dir_all(home)?;
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(home.join(file))?;
    std::io::Write::write_all(&mut f, format!("{line}\n").as_bytes())
}

/// A repository Octopus keeps state for.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Project {
    pub name: String,
    pub repo: PathBuf,
    pub state_dir: PathBuf,
}

impl Project {
    /// The name of its state folder, which the API and rooms call it by.
    pub fn id(&self) -> String {
        self.state_dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    }
}

/// The file in a project's state folder that names its repository.
const REPO_FILE: &str = "repo.txt";

/// Records which repository `state_dir` belongs to, so the project can be
/// listed (the folder name is only a hash).
pub fn record_repo(state_dir: &std::path::Path, repo: &std::path::Path) -> std::io::Result<()> {
    let canonical = plain(&repo.canonicalize()?);
    let line = canonical.to_string_lossy();
    let p = state_dir.join(REPO_FILE);
    if std::fs::read_to_string(&p).is_ok_and(|t| t.trim_end() == line) {
        return Ok(());
    }
    std::fs::create_dir_all(state_dir)?;
    std::fs::write(p, format!("{line}\n"))
}

/// `path` without Windows' `\\?\` verbatim prefix when it is a plain
/// drive path, which is how people write it; other paths are unchanged.
pub fn plain(path: &std::path::Path) -> PathBuf {
    let s = path.to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") && rest.as_bytes().get(1) == Some(&b':') => {
            PathBuf::from(rest)
        }
        _ => path.to_path_buf(),
    }
}

/// Every project with recorded state whose repository still exists, by
/// name.
pub fn projects(home: &std::path::Path) -> Vec<Project> {
    let Ok(rd) = std::fs::read_dir(home.join("projects")) else {
        return Vec::new();
    };
    let mut out: Vec<Project> = rd
        .flatten()
        .filter_map(|e| {
            let state_dir = e.path();
            let repo = PathBuf::from(
                std::fs::read_to_string(state_dir.join(REPO_FILE))
                    .ok()?
                    .trim(),
            );
            // The state folder must be the one this repository maps to, so
            // a planted repo.txt cannot claim another folder's state.
            (repo.is_dir() && project_state_dir(home, &repo) == state_dir).then(|| Project {
                name: repo.file_name().map_or_else(
                    || repo.display().to_string(),
                    |n| n.to_string_lossy().into_owned(),
                ),
                repo,
                state_dir,
            })
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name).then_with(|| a.repo.cmp(&b.repo)));
    out
}

#[cfg(test)]
mod project_tests {
    use super::*;

    #[test]
    fn recorded_projects_are_listed_and_planted_ones_are_not() {
        let tmp = tempfile::tempdir().expect("tmp");
        let home = tmp.path().join("home");
        let repo = tmp.path().join("app");
        std::fs::create_dir_all(&repo).expect("mkdir");
        let dir = project_state_dir(&home, &repo);
        record_repo(&dir, &repo).expect("record");
        record_repo(&dir, &repo).expect("idempotent");
        // A folder that claims a repository it does not hash from.
        let fake = home.join("projects").join("evil-0000");
        std::fs::create_dir_all(&fake).expect("mkdir");
        std::fs::write(fake.join(REPO_FILE), repo.display().to_string()).expect("write");
        let ps = projects(&home);
        assert_eq!(ps.len(), 1);
        assert_eq!(ps[0].name, "app");
        assert_eq!(ps[0].state_dir, dir);
        assert!(!ps[0].repo.to_string_lossy().starts_with(r"\\?\"));
        assert_eq!(
            plain(std::path::Path::new(r"\\?\C:\x")),
            PathBuf::from(r"C:\x")
        );
        assert_eq!(
            plain(std::path::Path::new(r"\\?\UNC\srv\share")),
            PathBuf::from(r"\\?\UNC\srv\share")
        );
    }
}
