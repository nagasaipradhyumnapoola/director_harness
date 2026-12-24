//! Agents inside a Linux of this computer's WSL (row O-A07, ADR-075), on the
//! same folders as those outside.
//!
//! They work in `/mnt/…`, so a workspace made by Git of Windows is theirs
//! too. Three things stand in the way, and a script on each side of the
//! agent takes care of them: a command line changes on its way through
//! `wsl.exe`, so what the agent is started with goes in a variable; a program
//! of Windows is on the PATH there and must not be taken for the agent; and
//! Git there cannot read where Git of Windows says a workspace belongs.

use std::time::Duration;

use director_agents::registry::{AGENTS, AgentSpec};
use director_contracts::managed::Managed;
use director_core::home::Project;
use director_terminal::Spec;

use super::terminal::{Shell, distribution, in_wsl, plain, put, start};
use super::*;

const START: &str = include_str!("wsl_start.sh");
const GIT: &str = include_str!("wsl_git.sh");
/// Director in there: a program of Windows, which Linux starts by itself
/// only while WSL is registered for them. Where that got lost (a service
/// that clears the list is enough), WSL's own `/init` still starts one.
const DIRECTOR: &str = "#!/bin/sh
for f in WSLInterop WSLInterop-late; do
  [ -e \"${DIRECTOR_BINFMT:-/proc/sys/fs/binfmt_misc}/$f\" ] && exec @EXE@ \"$@\"
done
exec \"${DIRECTOR_INIT:-/init}\" @EXE@ \"$@\"
";
/// A variable of Windows holds 32,767 characters; of this, quotes add some.
const LONGEST_PROMPT: usize = 16_000;
/// It may have to start first.
const PATIENCE: Duration = Duration::from_secs(60);
/// What the script says before the name of a program that is there.
const HAS: &str = "director-has:";

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/wsl/{distribution}/agents", get(agents))
}

fn program(a: &AgentSpec) -> Option<&'static str> {
    let own = a.tui?.binary;
    own.or(a.binaries.first().copied())
}

/// How Director is called from in there.
fn director(s: &AppState) -> Result<String, ApiError> {
    let exe = plain(&s.0.exe);
    exe.to_str().and_then(in_wsl).ok_or_else(|| {
        ApiError::bad("WSL cannot call Director from where it is: it must be on a drive")
    })
}

/// The agents that are installed in there.
async fn agents(State(s): State<AppState>, UrlPath(name): UrlPath<String>) -> ApiResult {
    let allowed = Managed::now().map_err(ApiError::refused)?;
    let sh = distribution(&name)?;
    let bin = scripts(&s, &director(&s)?)?;
    let all: Vec<_> = AGENTS
        .iter()
        .filter(|a| allowed.allows_agent(a.id))
        .filter_map(|a| Some((a.id, program(a)?)))
        .collect();
    let names: Vec<&str> = all.iter().map(|(_, p)| *p).collect();
    let mut c = tokio::process::Command::new(&sh.program);
    c.args(&sh.args)
        .args(["--exec", "/bin/sh", &format!("{bin}/start")])
        .env("DIRECTOR_LOOK", names.join(" "))
        .env("WSLENV", "DIRECTOR_LOOK")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    hide_window(&mut c);
    let out = tokio::time::timeout(PATIENCE, c.output()).await;
    let out = out
        .map_err(|_| ApiError::bad(format!("{name} does not answer")))?
        .map_err(ApiError::internal)?;
    if !out.status.success() {
        return Err(ApiError::bad(format!("{name} cannot be started")));
    }
    let text = String::from_utf8_lossy(&out.stdout);
    let has: Vec<&str> = text
        .lines()
        .filter_map(|l| l.trim().strip_prefix(HAS))
        .collect();
    let there: Vec<&str> = all
        .iter()
        .filter(|(_, p)| has.contains(p))
        .map(|(id, _)| *id)
        .collect();
    Ok(Json(json!(there)))
}

pub(super) struct Given<'a> {
    /// Its model and what it may do.
    pub(super) how: Vec<String>,
    pub(super) resume: Option<&'a str>,
    pub(super) prompt: Option<&'a str>,
}

fn quoted(word: &str) -> String {
    format!("'{}'", word.replace('\'', r"'\''"))
}

/// A word for a program in there: what names a file of Windows, alone or
/// after `--flag=` or `@`, names the same file.
fn there(word: String) -> String {
    let at = word.find(['=', '@']).map_or(0, |i| i + 1);
    for at in [0, at] {
        let (before, path) = word.split_at(at);
        if !path.contains([' ', '"'])
            && let Some(p) = in_wsl(path)
        {
            return format!("{before}{p}");
        }
    }
    word
}

/// What of the user's Git settings the agent's commits need, as Git of
/// Windows has them in that folder: without them every line would look
/// changed, and nobody would have made the commits.
fn git_settings(folder: &Path) -> Vec<(String, String)> {
    let mut c = std::process::Command::new("git");
    c.arg("-C").arg(folder).args([
        "config",
        "--get-regexp",
        r"^(core\.autocrlf|user\.(name|email))$",
    ]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let out = c.output().map(|o| o.stdout).unwrap_or_default();
    let text = String::from_utf8_lossy(&out);
    let mut all = std::collections::BTreeMap::new();
    for (k, v) in text.lines().filter_map(|l| l.split_once(' ')) {
        let name = match k {
            "core.autocrlf" => "DIRECTOR_GIT_CRLF",
            "user.name" => "DIRECTOR_GIT_NAME",
            _ => "DIRECTOR_GIT_EMAIL",
        };
        // The last one counts.
        all.insert(name.to_owned(), v.to_owned());
    }
    all.into_iter().collect()
}

/// The folder with the scripts, as it is called in there.
fn scripts(s: &AppState, exe: &str) -> Result<String, ApiError> {
    let dir = plain(&s.0.home.join("wsl-bin"));
    // Written on Windows, they could have got its line ends.
    let write = |name: &str, text: &str| put(&dir.join(name), &text.replace("\r\n", "\n"));
    write("start", START)?;
    write("git", GIT)?;
    write("director", &DIRECTOR.replace("@EXE@", &quoted(exe)))?;
    write(
        said::NAME,
        "#!/bin/sh\nexec \"${0%/*}/director\" agent-said \"$@\"\n",
    )?;
    let at = dir.to_str().and_then(in_wsl);
    at.ok_or_else(|| {
        ApiError::bad(format!(
            "WSL has no way to {}: Director's folder must be on a drive",
            dir.display()
        ))
    })
}

/// Fills `spec` with what starts the agent in there.
pub(super) fn agent(
    s: &AppState,
    p: &Project,
    a: &AgentSpec,
    shell: &Shell,
    g: Given<'_>,
    spec: &mut Spec,
) -> Result<(), ApiError> {
    let name = program(a).ok_or_else(|| ApiError::bad("that agent has no interface"))?;
    let bin = scripts(s, &director(s)?)?;
    let exe = format!("{bin}/director");
    let tells = said::tells_inside(s, p, a.id);
    let servers = mcp::given_by(
        s,
        Path::new(&exe),
        &project_id(p),
        a.id,
        &tells.settings,
        false,
    )?;
    let goes_on = match g.resume {
        Some(id) => director_agents::sessions::resume_args(a.id, id)
            .ok_or_else(|| ApiError::bad(format!("{} cannot go on with it", a.name)))?,
        None => Vec::new(),
    };
    let short = g.prompt.is_none_or(|t| t.len() < LONGEST_PROMPT);
    let (args, prefill) = start(a, g.prompt, short);

    let words = |all: Vec<String>| all.into_iter().map(|w| quoted(&there(w)));
    let mut run: Vec<String> = Vec::new();
    let mut set = |k: &str, v: String| spec.env.push((k.to_owned(), v.into()));
    if a.id == "codex" {
        // Unless the user has one there, which only the script can see.
        run.push(r#"${tell:+-c "$tell"}"#.into());
        let tell = format!("notify=[{}, \"agent-said\"]", json!(exe));
        set("DIRECTOR_TELL", tell);
    }
    if let Some(f) = director_agents::choices::alone(&s.0.home, a) {
        set("DIRECTOR_ALONE", f.to_owned());
    }
    run.extend(words(servers.args));
    run.extend(words(tells.args));
    run.extend(words(g.how));
    run.extend(words(goes_on));
    run.push("$alone".into());
    // The user's words are theirs.
    run.extend(args.iter().map(|w| quoted(w)));
    set("DIRECTOR_RUN", run.join(" "));
    set("DIRECTOR_AGENT", name.to_owned());
    for (k, v) in servers.env {
        set(&k, there(v));
    }
    for (k, v) in git_settings(spec.cwd.as_deref().unwrap_or(&p.repo)) {
        set(&k, v);
    }
    spec.program.clone_from(&shell.program);
    spec.args = shell.args.iter().map(Into::into).collect();
    let script = format!("{bin}/start");
    let rest = ["--exec", "/bin/sh", script.as_str()];
    spec.args.extend(rest.map(Into::into));
    spec.prefill = prefill;
    spec.title = a.name.to_owned();
    spec.kind = "agent".into();
    spec.agent = Some(a.id.to_owned());
    spec.session = g.resume.map(str::to_owned);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_of_windows_are_named_as_wsl_has_them() {
        let t = |w: &str| there(w.to_owned());
        assert_eq!(t(r"C:\d\claude.json"), "/mnt/c/d/claude.json");
        assert_eq!(
            t(r"--mcp-config=D:\d\x.json"),
            "--mcp-config=/mnt/d/d/x.json"
        );
        assert_eq!(
            t(r"--additional-mcp-config=@D:\x"),
            "--additional-mcp-config=@D:\\x".replace("\\\\", "\\")
        );
        for same in ["--model", "opus", "openai/gpt-5:high", r#"a="C:\x y""#] {
            assert_eq!(t(same), same);
        }
        assert_eq!(quoted("it's $x"), r"'it'\''s $x'");
    }

    /// The scripts as they run, with stand-ins for the agent, Git and what
    /// WSL brings.
    #[cfg(unix)]
    #[test]
    fn an_agent_starts_in_there_with_its_words_and_its_workspace() {
        use std::os::unix::fs::PermissionsExt;
        let t = tempfile::tempdir().expect("tmp");
        let at = |n: &str| t.path().join(n);
        let write = |n: &str, text: &str| {
            std::fs::create_dir_all(at(n).parent().expect("in")).expect("mkdir");
            std::fs::write(at(n), text).expect("write");
            std::fs::set_permissions(at(n), std::fs::Permissions::from_mode(0o755)).expect("mode");
        };
        write("wsl-bin/start", START);
        write("wsl-bin/git", GIT);
        write(
            "wsl-bin/director",
            &DIRECTOR.replace("@EXE@", &quoted(&at("bin/d.exe").display().to_string())),
        );
        write("bin/d.exe", "#!/bin/sh\necho \"exe:$*\"\n");
        write("bin/init", "#!/bin/sh\nshift\necho \"init:$*\"\n");
        // Registered or not, Director is reached.
        for (list, by) in [("none", "init:a b\n"), ("binfmt", "exe:a b\n")] {
            write("binfmt/WSLInterop", "");
            let o = std::process::Command::new(at("wsl-bin/director"))
                .args(["a b"])
                .env("DIRECTOR_BINFMT", at(list))
                .env("DIRECTOR_INIT", at("bin/init"))
                .output()
                .expect("director");
            assert_eq!(String::from_utf8_lossy(&o.stdout), by);
        }
        write("bin/wslpath", "#!/bin/sh\necho \"/from/$2\"\n");
        write(
            "bin/git",
            "#!/bin/sh\necho \"real:$GIT_DIR:$GIT_WORK_TREE:$GIT_CONFIG_VALUE_0:$*\"\n",
        );
        write(
            "bin/codex",
            "#!/bin/sh\nif [ \"$1\" = --help ]; then echo '  --no-daemon'; exit; fi\n\
             for a; do echo \"[$a]\"; done\ngit status\ngit worktree prune\necho \"left $?\"\n",
        );
        write("work/.git", "gitdir: C:/r/.git/worktrees/w\n");
        let start = |agent: &str, look: Option<&str>| {
            let path = std::env::var("PATH").expect("path");
            let o = std::process::Command::new("/bin/sh")
                .arg(at("wsl-bin/start"))
                .current_dir(at("work"))
                .env_clear()
                .env("HOME", t.path())
                .env("SHELL", "/bin/none")
                .env("DIRECTOR_LOGIN", "1")
                .env("PATH", format!("{}:{path}", at("bin").display()))
                .env("DIRECTOR_AGENT", agent)
                .envs(look.map(|l| ("DIRECTOR_LOOK", l)))
                .env("DIRECTOR_ALONE", "--no-daemon")
                .env("DIRECTOR_TELL", "notify=[\"/mnt/c/d.exe\", \"agent-said\"]")
                .env("DIRECTOR_GIT_CRLF", "true")
                .env(
                    "DIRECTOR_RUN",
                    r#"${tell:+-c "$tell"} '-m' 'x' $alone '--' 'it'\''s $HOME'"#,
                )
                .output()
                .expect("sh");
            String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).into_owned()
        };
        let run = |agent: &str| start(agent, None);
        let out = start("", Some("claude-nowhere codex"));
        assert_eq!(out, format!("{HAS}codex\n"));
        let out = run("codex");
        let want = "[-c]\n[notify=[\"/mnt/c/d.exe\", \"agent-said\"]]\n[-m]\n[x]\n[--no-daemon]\n[--]\n[it's $HOME]\n";
        assert!(out.contains(want), "{out}");
        let work = at("work").canonicalize().expect("work");
        let of = format!("real:/from/C:/r/.git/worktrees/w:{}:", work.display());
        assert!(out.contains(&of) && out.contains(":true:status"), "{out}");
        assert!(out.contains("left 1") && !out.contains("prune\n"), "{out}");
        // One of the user's own stays.
        write(".codex/config.toml", "notify = [\"mine\"]\n");
        assert!(!run("codex").contains("agent-said"));
        let out = run("nothing-like-it");
        assert!(out.contains("nothing-like-it is not installed"), "{out}");
    }
}
