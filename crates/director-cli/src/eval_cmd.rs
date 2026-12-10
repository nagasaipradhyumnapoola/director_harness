//! `director eval`: run a suite of fixture tasks under several profiles and
//! tabulate which configuration verified which task at what cost (spec
//! §122: strategy evaluation).
//!
//! Every case is a real `director run` in a fresh copy of its fixture with
//! its own state folder, so no case sees another's memory, journal or edits.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context, Result, bail};
use clap::Args;
use director_core::profile::{Element, Profile};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Args)]
pub struct EvalArgs {
    /// The suite: a TOML file of `[[task]]` entries (name, repo, task,
    /// checks, and optionally regressions).
    pub suite: PathBuf,
    /// A configuration to run every task under: a profile name, or
    /// `profile:element+element` to switch elements off (for example
    /// `standard:review+baseline`). Repeat or comma-separate.
    #[arg(
        long = "config",
        value_delimiter = ',',
        default_value = "auto,direct,standard"
    )]
    pub configs: Vec<String>,
    #[arg(long, conflicts_with = "agent", required_unless_present = "agent")]
    pub model: Option<String>,
    #[arg(long)]
    pub agent: Option<String>,
    #[arg(long, default_value_t = 40)]
    pub max_calls: u32,
    #[arg(long, default_value_t = 20)]
    pub max_minutes: u64,
    #[arg(long)]
    pub max_cost_usd: Option<f64>,
    /// Also write every row as JSON here.
    #[arg(long)]
    pub out: Option<PathBuf>,
    #[arg(long)]
    pub json: bool,
}

#[derive(Debug, Deserialize)]
struct Suite {
    #[serde(rename = "task")]
    tasks: Vec<SuiteTask>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SuiteTask {
    name: String,
    /// The fixture folder, relative to the suite file.
    repo: PathBuf,
    task: String,
    #[serde(default)]
    checks: Vec<String>,
    #[serde(default)]
    regressions: Vec<String>,
}

/// A configuration: `--profile` and `--without` for `director run`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Config {
    label: String,
    /// `None` is `auto`.
    profile: Option<Profile>,
    without: Vec<Element>,
}

fn parse_config(s: &str) -> Result<Config> {
    let s = s.trim();
    let (name, off) = s.split_once(':').unwrap_or((s, ""));
    let profile = match name {
        "auto" => None,
        n => Some(Profile::parse(n).with_context(|| {
            let all: Vec<_> = Profile::ALL.iter().map(|p| p.as_str()).collect();
            format!("no profile `{n}`; auto or one of: {}", all.join(", "))
        })?),
    };
    let without = off
        .split('+')
        .filter(|e| !e.is_empty())
        .map(|e| {
            Element::parse(e).with_context(|| {
                let all: Vec<_> = Element::ALL.iter().map(|e| e.as_str()).collect();
                format!("no element `{e}` in `{s}`; one of: {}", all.join(", "))
            })
        })
        .collect::<Result<Vec<_>>>()?;
    if profile == Some(Profile::Bare) && !without.is_empty() {
        bail!("`{s}`: the bare baseline has nothing to switch off");
    }
    Ok(Config {
        label: s.to_owned(),
        profile,
        without,
    })
}

fn load_suite(path: &Path) -> Result<(Suite, PathBuf)> {
    let text =
        std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let suite: Suite =
        toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    if suite.tasks.is_empty() {
        bail!("{} has no [[task]] entries", path.display());
    }
    let mut names = std::collections::BTreeSet::new();
    for t in &suite.tasks {
        if !names.insert(t.name.as_str()) {
            bail!("task `{}` appears twice in {}", t.name, path.display());
        }
        if t.checks.is_empty() && t.regressions.is_empty() {
            bail!("task `{}` has no checks: nothing could verify it", t.name);
        }
    }
    let base = path
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    Ok((suite, base))
}

/// Copies a fixture, files and folders only: a symlink could reach outside
/// it, so links are left behind.
fn copy_fixture(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from).with_context(|| format!("reading {}", from.display()))? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let dest = to.join(entry.file_name());
        if kind.is_dir() {
            copy_fixture(&entry.path(), &dest)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &dest)?;
        }
    }
    Ok(())
}

/// Makes the copy a repository with one commit, so the review has a base to
/// diff against. Best effort: without git the run reviews nothing.
async fn commit_fixture(dir: &Path) {
    for args in [
        &["init", "-q"][..],
        &["add", "-A"],
        &[
            "-c",
            "user.name=director-eval",
            "-c",
            "user.email=eval@localhost",
            "commit",
            "-q",
            "-m",
            "fixture",
        ],
    ] {
        let ok = tokio::process::Command::new("git")
            .args(args)
            .current_dir(dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
            .is_ok_and(|s| s.success());
        if !ok {
            return;
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, PartialEq)]
struct Row {
    task: String,
    config: String,
    /// Profile and version the run started with, then where it ended.
    profile: String,
    final_profile: String,
    escalations: u32,
    state: String,
    attempts: u32,
    model_calls: u64,
    tokens: u64,
    cost_usd: f64,
    wall_ms: u64,
    error: Option<String>,
}

/// Reads `director run --json` output: the result line and the profile
/// events before it.
fn parse_run(stdout: &str) -> Row {
    let mut row = Row::default();
    let mut found = false;
    for line in stdout.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match v["type"].as_str() {
            Some("event") => {
                let data = &v["event"]["data"];
                match v["event"]["kind"].as_str() {
                    Some("profile_selected") => {
                        row.profile = format!(
                            "{} v{}",
                            data["profile"].as_str().unwrap_or("?"),
                            data["version"].as_u64().unwrap_or(0)
                        );
                        row.final_profile = data["profile"].as_str().unwrap_or("?").to_owned();
                    }
                    Some("profile_escalated") => {
                        row.escalations += 1;
                        row.final_profile = data["to"].as_str().unwrap_or("?").to_owned();
                    }
                    _ => {}
                }
            }
            Some("result") => {
                found = true;
                let r = &v["result"];
                row.state = r["state"].as_str().unwrap_or("?").to_owned();
                row.attempts = u32::try_from(r["attempts"].as_u64().unwrap_or(0)).unwrap_or(0);
                let u = &r["usage"];
                row.model_calls = u["model_calls"].as_u64().unwrap_or(0);
                row.tokens =
                    u["tokens_in"].as_u64().unwrap_or(0) + u["tokens_out"].as_u64().unwrap_or(0);
                row.cost_usd = u["cost_usd_estimate"].as_f64().unwrap_or(0.0);
                row.wall_ms = u["wall_ms"].as_u64().unwrap_or(0);
            }
            _ => {}
        }
    }
    if !found {
        row.state = "ERROR".into();
        row.error = Some("no result line".into());
    }
    row
}

fn run_args(
    args: &EvalArgs,
    cfg: &Config,
    t: &SuiteTask,
    repo: &Path,
    state: &Path,
) -> Vec<String> {
    let mut a: Vec<String> = vec!["run".into(), "--json".into(), "--repo".into()];
    a.push(repo.display().to_string());
    a.extend(["--state-dir".into(), state.display().to_string()]);
    a.extend(["--task".into(), t.task.clone()]);
    for c in &t.checks {
        a.extend(["--check".into(), c.clone()]);
    }
    for c in &t.regressions {
        a.extend(["--regression".into(), c.clone()]);
    }
    match (&args.model, &args.agent) {
        (Some(m), _) => a.extend(["--model".into(), m.clone()]),
        (None, Some(ag)) => a.extend([
            "--agent".into(),
            ag.clone(),
            "--agent-permissions".into(),
            "full".into(),
        ]),
        (None, None) => {}
    }
    a.extend([
        "--profile".into(),
        cfg.profile.map_or("auto", Profile::as_str).into(),
    ]);
    if !cfg.without.is_empty() {
        let w: Vec<_> = cfg.without.iter().map(|e| e.as_str()).collect();
        a.extend(["--without".into(), w.join(",")]);
    }
    a.extend(["--max-calls".into(), args.max_calls.to_string()]);
    a.extend(["--max-minutes".into(), args.max_minutes.to_string()]);
    if let Some(c) = args.max_cost_usd {
        a.extend(["--max-cost-usd".into(), c.to_string()]);
    }
    a
}

async fn run_case(args: &EvalArgs, cfg: &Config, t: &SuiteTask, base: &Path) -> Row {
    let failed = |e: String| Row {
        task: t.name.clone(),
        config: cfg.label.clone(),
        state: "ERROR".into(),
        error: Some(e),
        ..Row::default()
    };
    let Ok(tmp) = tempfile::tempdir() else {
        return failed("no temporary folder".into());
    };
    let repo = tmp.path().join("repo");
    if let Err(e) = copy_fixture(&base.join(&t.repo), &repo) {
        return failed(format!("copying the fixture: {e:#}"));
    }
    commit_fixture(&repo).await;
    let state = tmp.path().join("state");
    let Ok(exe) = std::env::current_exe() else {
        return failed("cannot find the director binary".into());
    };
    let out = tokio::process::Command::new(exe)
        .args(run_args(args, cfg, t, &repo, &state))
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .await;
    match out {
        Ok(o) => Row {
            task: t.name.clone(),
            config: cfg.label.clone(),
            ..parse_run(&String::from_utf8_lossy(&o.stdout))
        },
        Err(e) => failed(format!("starting director run: {e}")),
    }
}

pub async fn run(args: EvalArgs) -> Result<()> {
    let configs = args
        .configs
        .iter()
        .map(|c| parse_config(c))
        .collect::<Result<Vec<_>>>()?;
    if configs.iter().any(|c| c.profile == Some(Profile::Bare)) && args.model.is_none() {
        bail!("the bare baseline is a native run; it needs --model");
    }
    let (suite, base) = load_suite(&args.suite)?;
    let total = suite.tasks.len() * configs.len();
    let mut rows = Vec::with_capacity(total);
    for t in &suite.tasks {
        for c in &configs {
            if !args.json {
                eprintln!("[{}/{total}] {} under {}", rows.len() + 1, t.name, c.label);
            }
            rows.push(run_case(&args, c, t, &base).await);
        }
    }
    if let Some(out) = &args.out {
        std::fs::write(out, serde_json::to_string_pretty(&rows)?)
            .with_context(|| format!("writing {}", out.display()))?;
    }
    if args.json {
        println!("{}", serde_json::to_string_pretty(&rows)?);
        return Ok(());
    }
    print!("{}", table(&rows, &configs));
    Ok(())
}

fn table(rows: &[Row], configs: &[Config]) -> String {
    use std::fmt::Write as _;
    let mut s = String::new();
    let _ = writeln!(
        s,
        "\n{:<24} {:<26} {:<20} {:<18} {:>5} {:>8} {:>9}",
        "task", "config", "profile", "state", "calls", "tokens", "cost"
    );
    for r in rows {
        let profile = if r.escalations > 0 {
            format!("{} -> {}", r.profile, r.final_profile)
        } else {
            r.profile.clone()
        };
        let _ = writeln!(
            s,
            "{:<24} {:<26} {:<20} {:<18} {:>5} {:>8} {:>9}",
            r.task,
            r.config,
            profile,
            r.state,
            r.model_calls,
            r.tokens,
            format!("${:.3}", r.cost_usd)
        );
        if let Some(e) = &r.error {
            let _ = writeln!(s, "    error: {e}");
        }
    }
    let _ = writeln!(
        s,
        "\n{:<26} {:>9} {:>10} {:>12}",
        "config", "verified", "avg calls", "total cost"
    );
    for c in configs {
        let mine: Vec<_> = rows.iter().filter(|r| r.config == c.label).collect();
        let n = mine.len().max(1);
        let verified = mine.iter().filter(|r| r.state == "VERIFIED").count();
        let calls: u64 = mine.iter().map(|r| r.model_calls).sum();
        let cost: f64 = mine.iter().map(|r| r.cost_usd).sum();
        let _ = writeln!(
            s,
            "{:<26} {:>9} {:>10.1} {:>12}",
            c.label,
            format!("{verified}/{}", mine.len()),
            calls as f64 / n as f64,
            format!("${cost:.3}")
        );
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn configs_name_a_profile_and_the_elements_switched_off() {
        assert_eq!(parse_config("auto").expect("auto").profile, None);
        let c = parse_config("standard:review+baseline").expect("cfg");
        assert_eq!(c.profile, Some(Profile::Standard));
        assert_eq!(c.without, [Element::Review, Element::Baseline]);
        assert_eq!(
            parse_config("full").expect("alias").profile,
            Some(Profile::Standard)
        );
        assert!(parse_config("fast").is_err());
        assert!(parse_config("standard:speed").is_err());
        assert!(parse_config("bare:review").is_err());
    }

    #[test]
    fn a_suite_needs_unique_names_and_a_check_per_task() {
        let dir = tempfile::tempdir().expect("tmp");
        let p = dir.path().join("suite.toml");
        let write = |s: &str| std::fs::write(&p, s).expect("write");
        write("[[task]]\nname = \"a\"\nrepo = \"a\"\ntask = \"x\"\nchecks = [\"true\"]\n");
        assert_eq!(load_suite(&p).expect("ok").0.tasks.len(), 1);
        write("[[task]]\nname = \"a\"\nrepo = \"a\"\ntask = \"x\"\n");
        assert!(load_suite(&p).is_err(), "no checks");
        write(
            "[[task]]\nname = \"a\"\nrepo = \"a\"\ntask = \"x\"\nchecks = [\"t\"]\n\
             [[task]]\nname = \"a\"\nrepo = \"b\"\ntask = \"y\"\nchecks = [\"t\"]\n",
        );
        assert!(load_suite(&p).is_err(), "duplicate name");
        write("[[task]]\nname = \"a\"\nrepo = \"a\"\ntask = \"x\"\nchecks = [\"t\"]\nhidden = 1\n");
        assert!(load_suite(&p).is_err(), "unknown field");
    }

    #[test]
    fn a_run_is_read_from_its_json_lines() {
        let out = r#"{"type":"event","event":{"kind":"profile_selected","data":{"profile":"direct","version":1,"elements":[]}}}
{"type":"event","event":{"kind":"profile_escalated","data":{"from":"direct","to":"standard","version":1,"elements":[],"evidence":"x"}}}
not json
{"type":"result","result":{"state":"VERIFIED","attempts":2,"usage":{"model_calls":5,"tokens_in":900,"tokens_out":100,"cost_usd_estimate":0.25,"wall_ms":3000}}}"#;
        let r = parse_run(out);
        assert_eq!(
            (
                r.profile.as_str(),
                r.final_profile.as_str(),
                r.escalations,
                r.state.as_str()
            ),
            ("direct v1", "standard", 1, "VERIFIED")
        );
        assert_eq!((r.attempts, r.model_calls, r.tokens), (2, 5, 1000));
        assert_eq!(parse_run("garbage").state, "ERROR");
    }

    #[test]
    fn the_shipped_smoke_suite_covers_three_kinds_of_task() {
        use director_core::profile::{ModelTier, Signals, select};
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../evals/smoke/suite.toml");
        let (suite, base) = load_suite(&path).expect("suite");
        let mut picked = Vec::new();
        for t in &suite.tasks {
            assert!(base.join(&t.repo).is_dir(), "{}", t.name);
            let s = select(&Signals {
                objective: &t.task,
                criteria: t.checks.len() + t.regressions.len(),
                checks: t.checks.len() + t.regressions.len(),
                protected: 0,
                open_failures: 0,
                tier: ModelTier::Strong,
            });
            picked.push(s.profile);
        }
        assert_eq!(
            picked,
            [Profile::Direct, Profile::Diagnostic, Profile::Standard]
        );
    }

    #[test]
    fn the_fixture_is_copied_without_links() {
        let dir = tempfile::tempdir().expect("tmp");
        let src = dir.path().join("src");
        std::fs::create_dir_all(src.join("pkg")).expect("mkdir");
        std::fs::write(src.join("pkg/a.py"), "x = 1\n").expect("write");
        let dst = dir.path().join("dst");
        copy_fixture(&src, &dst).expect("copy");
        assert_eq!(
            std::fs::read_to_string(dst.join("pkg/a.py")).expect("read"),
            "x = 1\n"
        );
    }
}
