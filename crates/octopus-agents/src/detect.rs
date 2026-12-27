//! Finding agent executables on PATH.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::registry::{AGENTS, AgentSpec};

#[derive(Debug, Clone, Serialize)]
pub struct Detected {
    pub id: &'static str,
    pub name: &'static str,
    pub tier: &'static str,
    pub verified: bool,
    /// Full path of the executable, if found.
    pub path: Option<PathBuf>,
}

/// Looks up `name` on PATH (with PATHEXT on Windows).
pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    let exts: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
            .split(';')
            .filter(|e| !e.is_empty())
            .map(str::to_ascii_lowercase)
            .collect()
    } else {
        vec![String::new()]
    };
    std::env::split_paths(&path).find_map(|dir| {
        exts.iter()
            .map(|ext| dir.join(format!("{name}{ext}")))
            .find(|p| is_executable(p))
    })
}

fn is_executable(p: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        p.metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        p.is_file()
    }
}

pub fn locate(spec: &AgentSpec) -> Option<PathBuf> {
    spec.binaries.iter().find_map(|b| which(b))
}

/// Every registry entry with where (and whether) it is installed.
pub fn detect_all() -> Vec<Detected> {
    AGENTS
        .iter()
        .map(|a| Detected {
            id: a.id,
            name: a.name,
            tier: a.tier(),
            verified: a.verified,
            path: locate(a),
        })
        .collect()
}
