//! Environment recipes (spec §70): what a project needs from a machine, in
//! `.octopus/environment.toml`. Checked before work moves to another
//! machine, and exported for containers and new machines.
//!
//! The file comes with the repository, so it is not trusted: reading or
//! checking it runs nothing it names, and its commands run only after the
//! user has seen them.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::Path;

use octopus_contracts::before;
use serde::{Deserialize, Serialize};
use serde_json::json;

/// Where a project's recipe is, relative to the repository root.
pub const FILE: &str = ".octopus/environment.toml";
const MAX_FILE: u64 = 64 * 1024;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Recipe {
    /// `linux`, `macos` or `windows`; any when empty.
    pub os: Vec<String>,
    /// `x86_64` or `aarch64`; any when empty.
    pub arch: Vec<String>,
    pub cpus: u32,
    pub memory_mb: u64,
    pub disk_mb: u64,
    /// An NVIDIA GPU.
    pub gpu: bool,
    /// Ports the project listens on.
    pub ports: Vec<u16>,
    /// Names of the project's secrets it needs. Never values.
    pub secrets: Vec<String>,
    /// Commands that prepare a fresh copy, in order.
    pub setup: Vec<String>,
    /// The command that starts the project.
    pub start: Option<String>,
    /// The container image to build on.
    pub image: Option<String>,
    /// Programs on PATH, each with `*`, a version such as `20` or `3.12`, or
    /// a least version such as `>=1.89`.
    pub tools: BTreeMap<String, String>,
    pub env: BTreeMap<String, String>,
}

/// Tools that are asked for their version, and how. Any other is only looked
/// up: the recipe does not choose what runs.
pub const ASKED: &[(&str, &str)] = &[
    ("bun", "--version"),
    ("cargo", "--version"),
    ("clang", "--version"),
    ("claude", "--version"),
    ("cmake", "--version"),
    ("codex", "--version"),
    ("deno", "--version"),
    ("docker", "--version"),
    ("dotnet", "--version"),
    ("gcc", "--version"),
    ("git", "--version"),
    ("go", "version"),
    ("java", "-version"),
    ("make", "--version"),
    ("node", "--version"),
    ("npm", "--version"),
    ("php", "--version"),
    ("pnpm", "--version"),
    ("python", "--version"),
    ("python3", "--version"),
    ("ruby", "--version"),
    ("rustc", "--version"),
    ("uv", "--version"),
    ("yarn", "--version"),
];

/// A machine, as far as it is known. What is not known is not judged.
#[derive(Debug, Clone, Default)]
pub struct Machine {
    pub os: String,
    pub arch: String,
    pub cpus: Option<u32>,
    pub memory_mb: Option<u64>,
    pub disk_free_mb: Option<u64>,
    pub gpu: Option<bool>,
    /// The tools that are there, with what they said about their version.
    pub tools: BTreeMap<String, String>,
}

/// Something the recipe asks for that a machine does not have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Lack {
    pub what: String,
    pub needs: String,
    pub has: String,
    /// Setup may install a tool. It cannot change the machine.
    pub fixable: bool,
}

impl std::fmt::Display for Lack {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: needs {}, has {}", self.what, self.needs, self.has)
    }
}

fn tool_name(n: &str) -> bool {
    (1..=64).contains(&n.len())
        && n.starts_with(|c: char| c.is_ascii_alphanumeric())
        && n.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'+' | b'-'))
}

fn variable(n: &str) -> bool {
    (1..=128).contains(&n.len())
        && !n.starts_with(|c: char| c.is_ascii_digit())
        && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// The least version asked for, or the version itself.
fn wanted(v: &str) -> Option<(bool, Vec<u64>)> {
    let (least, v) = match v.strip_prefix(">=") {
        Some(r) => (true, r.trim()),
        None => (false, v.trim()),
    };
    let parts: Option<Vec<u64>> = v.split('.').map(|p| p.parse().ok()).collect();
    parts.map(|p| (least, p))
}

/// The first thing that looks like a version in what a tool printed.
pub fn version_in(text: &str) -> Option<Vec<u64>> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.'))
        .filter(|w| w.contains('.') && w.starts_with(|c: char| c.is_ascii_digit()))
        .find_map(|w| {
            w.trim_end_matches('.')
                .split('.')
                .map(|p| p.parse().ok())
                .collect()
        })
}

fn meets(has: &[u64], (least, want): &(bool, Vec<u64>)) -> bool {
    if *least {
        // `20` and `20.0` are the same version.
        let n = has.len().max(want.len());
        let at = |v: &[u64], i: usize| v.get(i).copied().unwrap_or(0);
        (0..n)
            .map(|i| at(has, i).cmp(&at(want, i)))
            .find(|o| o.is_ne())
            .is_none_or(std::cmp::Ordering::is_gt)
    } else {
        has.starts_with(want)
    }
}

/// The recipe's path. An error when a link leads it out of the repository.
pub fn place(repo: &Path) -> Result<std::path::PathBuf, String> {
    octopus_tools::Workspace::new(repo)
        .and_then(|w| w.resolve(&before::in_project(repo, "environment.toml")))
        .map_err(|e| e.to_string())
}

/// The recipe as it is written, when the project has one.
pub fn text(repo: &Path) -> Result<Option<String>, String> {
    let p = place(repo)?;
    match std::fs::metadata(&p) {
        Ok(m) if m.len() > MAX_FILE => Err(format!("{FILE} is too large")),
        Ok(_) => std::fs::read_to_string(&p)
            .map(Some)
            .map_err(|e| format!("{FILE}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{FILE}: {e}")),
    }
}

/// The project's recipe, when it has one.
pub fn load(repo: &Path) -> Result<Option<Recipe>, String> {
    text(repo)?.map(|t| parse(&t)).transpose()
}

/// Names one text of the recipe. Setup from the app runs only the recipe
/// the user was shown: the repository can change in between.
pub fn digest(text: &str) -> String {
    octopus_tools::sha256_hex(text)
}

pub fn parse(text: &str) -> Result<Recipe, String> {
    let r: Recipe = toml::from_str(text).map_err(|e| format!("{FILE}: {e}"))?;
    let bad = |what: &str, v: &str| Err(format!("{FILE}: {what} {v:?}"));
    for (known, what, list) in [
        (&["linux", "macos", "windows"][..], "unknown os", &r.os),
        (&["x86_64", "aarch64"][..], "unknown arch", &r.arch),
    ] {
        if let Some(v) = list.iter().find(|v| !known.contains(&v.as_str())) {
            return bad(what, v);
        }
    }
    for (name, v) in &r.tools {
        if !tool_name(name) {
            return bad("not a tool's name:", name);
        }
        if v != "*" && wanted(v).is_none() {
            return bad(&format!("not a version of {name}:"), v);
        }
    }
    if let Some(n) = r.env.keys().chain(&r.secrets).find(|n| !variable(n)) {
        return bad("not a variable's name:", n);
    }
    let lines = r.setup.iter().chain(&r.start).chain(&r.image);
    if let Some(c) = lines
        .chain(r.env.values())
        .find(|c| c.contains(['\n', '\r', '\0']))
    {
        return bad("more than one line:", c);
    }
    if let Some(i) = r.image.as_ref().filter(|i| i.is_empty() || i.contains(' ')) {
        return bad("not an image:", i);
    }
    Ok(r)
}

impl Recipe {
    /// What `m` lacks for this project.
    pub fn check(&self, m: &Machine) -> Vec<Lack> {
        let mut out = Vec::new();
        let mut lack = |what: &str, needs: String, has: String, fixable| {
            out.push(Lack {
                what: what.to_owned(),
                needs,
                has,
                fixable,
            });
        };
        if !self.os.is_empty() && !self.os.contains(&m.os) {
            lack("system", self.os.join(" or "), m.os.clone(), false);
        }
        if !self.arch.is_empty() && !self.arch.contains(&m.arch) {
            lack("processor", self.arch.join(" or "), m.arch.clone(), false);
        }
        if let Some(n) = m.cpus.filter(|n| *n < self.cpus) {
            lack("processors", self.cpus.to_string(), n.to_string(), false);
        }
        if let Some(n) = m.memory_mb.filter(|n| *n < self.memory_mb) {
            let needs = format!("{} MB", self.memory_mb);
            lack("memory", needs, format!("{n} MB"), false);
        }
        if let Some(n) = m.disk_free_mb.filter(|n| *n < self.disk_mb) {
            let needs = format!("{} MB", self.disk_mb);
            lack("free disk", needs, format!("{n} MB"), false);
        }
        if self.gpu && m.gpu == Some(false) {
            lack("GPU", "an NVIDIA GPU".into(), "none".into(), false);
        }
        for (name, want) in &self.tools {
            let Some(said) = m.tools.get(name) else {
                lack(name, want.clone(), "none".into(), true);
                continue;
            };
            let Some(w) = wanted(want) else { continue };
            match version_in(said) {
                Some(v) if meets(&v, &w) => {}
                Some(v) => {
                    let v: Vec<String> = v.iter().map(u64::to_string).collect();
                    lack(name, want.clone(), v.join("."), true);
                }
                None => lack(name, want.clone(), "an unknown version".into(), true),
            }
        }
        out
    }

    /// A Dockerfile. Commands are given as lists, so nothing in them is an
    /// instruction to Docker.
    pub fn dockerfile(&self) -> Result<String, String> {
        let run = |c: &str| json!(["sh", "-c", c]).to_string();
        let mut s = format!("FROM {}\nWORKDIR /workspace\n", self.need_image()?);
        for (k, v) in &self.env {
            // Docker replaces `$NAME` here too.
            let v = json!(v).to_string().replace('$', "\\$");
            let _ = writeln!(s, "ENV {k}={v}");
        }
        for n in &self.secrets {
            let _ = writeln!(s, "# Needs {n}: pass it with `docker run -e {n}`.");
        }
        s.push_str("COPY . .\n");
        for c in &self.setup {
            let _ = writeln!(s, "RUN {}", run(c));
        }
        for p in &self.ports {
            let _ = writeln!(s, "EXPOSE {p}");
        }
        if let Some(c) = &self.start {
            let _ = writeln!(s, "CMD {}", run(c));
        }
        Ok(s)
    }

    /// A `devcontainer.json`. Secrets are taken from the environment of who
    /// opens it.
    pub fn devcontainer(&self) -> Result<String, String> {
        let mut v = json!({ "image": self.need_image()? });
        let mut put = |k: &str, value: serde_json::Value, there: bool| {
            if there {
                v[k] = value;
            }
        };
        put("containerEnv", json!(self.env), !self.env.is_empty());
        let secrets: BTreeMap<&str, String> = self
            .secrets
            .iter()
            .map(|n| (n.as_str(), format!("${{localEnv:{n}}}")))
            .collect();
        put("remoteEnv", json!(secrets), !secrets.is_empty());
        put("forwardPorts", json!(self.ports), !self.ports.is_empty());
        let setup = self.setup.join(" && ");
        put("postCreateCommand", json!(setup), !self.setup.is_empty());
        put("postStartCommand", json!(self.start), self.start.is_some());
        let mut host = serde_json::Map::new();
        if self.cpus > 0 {
            host.insert("cpus".into(), json!(self.cpus));
        }
        if self.memory_mb > 0 {
            host.insert("memory".into(), json!(format!("{}mb", self.memory_mb)));
        }
        if self.disk_mb > 0 {
            host.insert("storage".into(), json!(format!("{}mb", self.disk_mb)));
        }
        if self.gpu {
            host.insert("gpu".into(), json!(true));
        }
        put("hostRequirements", json!(host), !host.is_empty());
        serde_json::to_string_pretty(&v)
            .map(|s| s + "\n")
            .map_err(|e| e.to_string())
    }

    /// User data for a new Debian or Ubuntu machine: its packages. The
    /// project is not there yet, so setup is not part of it.
    pub fn cloud_init(&self) -> String {
        let mut packages = std::collections::BTreeSet::new();
        let mut other = Vec::new();
        for t in self.tools.keys() {
            match package(t) {
                Some(p) => drop(packages.insert(p)),
                None => other.push(t.as_str()),
            }
        }
        let mut s = String::from("#cloud-config\npackage_update: true\n");
        if !packages.is_empty() {
            s.push_str("packages:\n");
            for p in packages {
                let _ = writeln!(s, "  - {p}");
            }
        }
        if !other.is_empty() {
            let _ = writeln!(s, "# Not a package of the system: {}", other.join(", "));
        }
        s
    }

    fn need_image(&self) -> Result<&str, String> {
        self.image.as_deref().ok_or_else(|| {
            format!("{FILE} names no image to build on; add one, such as image = \"node:22\"")
        })
    }
}

/// The Debian package that has a tool.
fn package(tool: &str) -> Option<&'static str> {
    Some(match tool {
        "cargo" => "cargo",
        "clang" => "clang",
        "cmake" => "cmake",
        "docker" => "docker.io",
        "gcc" => "build-essential",
        "git" => "git",
        "go" => "golang",
        "java" => "default-jdk-headless",
        "make" => "make",
        "node" => "nodejs",
        "npm" => "npm",
        "php" => "php-cli",
        "python3" => "python3",
        "ruby" => "ruby",
        "rustc" => "rustc",
        _ => return None,
    })
}

/// A first recipe for a project, from the files at its root. `version` says
/// which version of a tool is here.
pub fn suggest(repo: &Path, version: impl Fn(&str) -> Option<Vec<u64>>) -> String {
    let has = |f: &str| repo.join(f).is_file();
    let mut tools: Vec<&str> = Vec::new();
    let mut setup: Vec<&str> = Vec::new();
    if has("package.json") {
        tools.push("node");
        let (tool, install) = if has("pnpm-lock.yaml") {
            ("pnpm", "pnpm install --frozen-lockfile")
        } else if has("yarn.lock") {
            ("yarn", "yarn install")
        } else if has("bun.lock") || has("bun.lockb") {
            ("bun", "bun install --frozen-lockfile")
        } else if has("package-lock.json") {
            ("npm", "npm ci")
        } else {
            ("npm", "npm install")
        };
        tools.push(tool);
        setup.push(install);
    }
    if has("Cargo.toml") {
        tools.push("cargo");
        setup.push("cargo fetch");
    }
    if has("go.mod") {
        tools.push("go");
        setup.push("go mod download");
    }
    if has("uv.lock") {
        tools.push("uv");
        setup.push("uv sync");
    } else if has("requirements.txt") {
        tools.push("python3");
        setup.push("python3 -m venv .venv && .venv/bin/pip install -r requirements.txt");
    } else if has("pyproject.toml") {
        tools.push("python3");
    }
    let mut s = String::from(
        "# What this project needs from a machine. `octopus environment check`\n\
         # compares it with this one, or with another: --host <name>.\n\
         # Also: os, arch, cpus, memory_mb, disk_mb, gpu, ports, start, image,\n\
         # secrets (names only) and a table [env].\n",
    );
    let _ = writeln!(s, "setup = {}\n\n[tools]", json!(setup));
    for t in tools {
        // The main version here; a newer one is taken to work.
        let v = version(t).and_then(|v| match v.as_slice() {
            [0, b, ..] => Some(format!(">=0.{b}")),
            [a, b, ..] if matches!(t, "cargo" | "go" | "python3") => Some(format!(">={a}.{b}")),
            [a, ..] => Some(format!(">={a}")),
            [] => None,
        });
        let _ = writeln!(s, "{t} = {}", json!(v.unwrap_or_else(|| "*".into())));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: &str = r#"
os = ["linux", "macos"]
arch = ["x86_64"]
cpus = 2
memory_mb = 2048
ports = [3000]
secrets = ["DATABASE_URL"]
setup = ["npm ci", "echo \"a b\" > $HOME/x"]
start = "npm start"
image = "node:22"

[tools]
node = ">=20"
python3 = "3.12"
odd-tool = "*"

[env]
NODE_ENV = "te$t"
"#;

    fn machine() -> Machine {
        Machine {
            os: "linux".into(),
            arch: "x86_64".into(),
            cpus: Some(4),
            memory_mb: Some(4096),
            tools: [
                ("node", "v22.4.1"),
                ("python3", "Python 3.12.3"),
                ("odd-tool", ""),
            ]
            .map(|(a, b)| (a.to_owned(), b.to_owned()))
            .into(),
            ..Machine::default()
        }
    }

    #[test]
    fn a_machine_is_compared_and_only_tools_can_be_added() {
        let r = parse(FULL).expect("parse");
        assert_eq!(r.check(&machine()), []);

        let mut m = machine();
        m.arch = "aarch64".into();
        m.memory_mb = Some(1024);
        m.tools.insert("node".into(), "v18.19.0".into());
        m.tools.insert("python3".into(), "Python 3.1.2".into());
        m.tools.remove("odd-tool");
        let lacks = r.check(&m);
        let what: Vec<(&str, bool)> = lacks.iter().map(|l| (&*l.what, l.fixable)).collect();
        assert_eq!(
            what,
            [
                ("processor", false),
                ("memory", false),
                ("node", true),
                ("odd-tool", true),
                ("python3", true)
            ]
        );
        assert_eq!(lacks[2].to_string(), "node: needs >=20, has 18.19.0");
    }

    #[test]
    fn versions_are_found_and_compared_by_number() {
        for (said, v) in [
            ("git version 2.54.0.windows.1", vec![2, 54, 0]),
            ("go version go1.24.1 linux/amd64", vec![1, 24, 1]),
            ("openjdk version \"21.0.1\" 2023-10-17", vec![21, 0, 1]),
        ] {
            assert_eq!(version_in(said), Some(v), "{said}");
        }
        assert_eq!(version_in("Python was not found"), None);
        let ok = |has: &[u64], want| meets(has, &wanted(want).expect("version"));
        assert!(ok(&[1, 100, 0], ">=1.89") && !ok(&[1, 9, 0], ">=1.89"));
        assert!(ok(&[20], ">=20.0") && ok(&[20, 1], "20") && !ok(&[21, 1], "20"));
    }

    #[test]
    fn what_is_not_a_recipe_is_refused() {
        for bad in [
            "os = [\"plan9\"]",
            "surprise = 1",
            "setup = [\"a\\nb\"]",
            "image = \"x\\nRUN evil\"",
            "image = \"x y\"",
            "secrets = [\"A=B\"]",
            "[tools]\n\"../evil\" = \"*\"",
            "[tools]\n\"-rf\" = \"*\"",
            "[tools]\nnode = \"latest\"",
            "[env]\n\"A B\" = \"x\"",
        ] {
            assert!(parse(bad).is_err(), "{bad}");
        }
        assert_eq!(parse(""), Ok(Recipe::default()));
    }

    #[test]
    fn exports_hold_names_of_secrets_and_quoted_commands() {
        let r = parse(FULL).expect("parse");
        let d = r.dockerfile().expect("dockerfile");
        assert!(d.starts_with("FROM node:22\n"), "{d}");
        assert!(
            d.contains(r#"RUN ["sh","-c","echo \"a b\" > $HOME/x"]"#),
            "{d}"
        );
        assert!(d.contains(r#"ENV NODE_ENV="te\$t""#), "{d}");
        let v: serde_json::Value =
            serde_json::from_str(&r.devcontainer().expect("json")).expect("parses");
        assert_eq!(v["remoteEnv"]["DATABASE_URL"], "${localEnv:DATABASE_URL}");
        assert_eq!(v["hostRequirements"]["memory"], "2048mb");
        let c = r.cloud_init();
        assert!(c.contains("  - nodejs\n  - python3\n"), "{c}");
        assert!(c.contains("odd-tool"), "{c}");
        assert!(Recipe::default().dockerfile().is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_repository_is_not_followed() {
        let d = tempfile::tempdir().expect("tmp");
        let (repo, out) = (d.path().join("repo"), d.path().join("out"));
        std::fs::create_dir_all(&out).expect("mkdir");
        std::fs::create_dir_all(&repo).expect("mkdir");
        assert_eq!(load(&repo), Ok(None));
        std::fs::write(out.join("environment.toml"), "cpus = 2").expect("write");
        std::os::unix::fs::symlink(&out, repo.join(".octopus")).expect("link");
        assert!(load(&repo).is_err() && place(&repo).is_err());
    }

    #[test]
    fn a_suggested_recipe_is_a_recipe() {
        let d = tempfile::tempdir().expect("tmp");
        for f in ["package.json", "package-lock.json", "Cargo.toml"] {
            std::fs::write(d.path().join(f), "").expect("write");
        }
        let text = suggest(d.path(), |t| (t != "npm").then(|| vec![1, 97, 0]));
        let r = parse(&text).expect("parse");
        assert_eq!(r.setup, ["npm ci", "cargo fetch"]);
        assert_eq!(r.tools["cargo"], ">=1.97");
        assert_eq!(r.tools["node"], ">=1");
        assert_eq!(r.tools["npm"], "*");
    }
}
