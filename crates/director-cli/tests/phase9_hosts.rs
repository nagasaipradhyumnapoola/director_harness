//! §155 remote environments, and the parts of §149 that do not need a
//! provider: connect a machine, install Director on it, run the project's
//! work there, and look at its files, terminal, changes and previews, all
//! through the real binary.
//!
//! - On Linux the machine is this one through a stand-in for `ssh` that
//!   does what sshd does with a command: hand it to the login shell, with
//!   another home folder.
//! - On Linux with OpenSSH's server installed, the same runs again through
//!   the real `ssh` and `sshd`, with real keys and host-key checks.
//! - On Windows, `DIRECTOR_TEST_WSL=<distribution>` and
//!   `DIRECTOR_TEST_LINUX_BIN=<director built for Linux>` run it in that
//!   distribution. It writes under `~/.director` there and cleans up.

// The machine tests run on Linux (an ssh stand-in) and Windows (WSL);
// macOS has neither, so their helpers are unused there.
#![cfg_attr(target_os = "macos", allow(dead_code, unused_imports))]

use std::path::{Path, PathBuf};

use serde_json::Value;

/// The binary under test. `DIRECTOR_TEST_BIN` names it when the tests were
/// built on another machine than they run on.
fn director_bin() -> PathBuf {
    std::env::var_os("DIRECTOR_TEST_BIN")
        .map_or_else(|| env!("CARGO_BIN_EXE_director").into(), PathBuf::from)
}

/// The laptop: its own Director home and project, and the environment its
/// commands run with.
struct Laptop {
    home: PathBuf,
    repo: PathBuf,
    env: Vec<(String, String)>,
}

impl Laptop {
    fn new(root: &Path) -> Self {
        let l = Self {
            home: root.join("laptop").join("home"),
            repo: root.join("laptop").join("my app"),
            env: Vec::new(),
        };
        std::fs::create_dir_all(&l.repo).expect("repo");
        l
    }

    fn command(&self, args: &[&str]) -> tokio::process::Command {
        let mut c = tokio::process::Command::new(director_bin());
        c.args(args)
            .current_dir(&self.repo)
            .env("DIRECTOR_HOME", &self.home)
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            // Not the test's own: on Windows, while one program waits to
            // read a pipe, others that only ask about it wait too, and the
            // relay below reads for as long as the test runs.
            .stdin(std::process::Stdio::null());
        c
    }

    async fn run(&self, args: &[&str]) -> (bool, String, String) {
        // A command whose output never ends is a failure, not a long wait.
        let limit = std::time::Duration::from_secs(240);
        let out = tokio::time::timeout(limit, self.command(args).kill_on_drop(true).output())
            .await
            .unwrap_or_else(|_| panic!("director {args:?} did not end"))
            .expect("director");
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    async fn ok(&self, args: &[&str]) -> String {
        let (ok, out, err) = self.run(args).await;
        assert!(ok, "director {args:?} failed\nstdout: {out}\nstderr: {err}");
        out
    }

    async fn json(&self, args: &[&str]) -> Value {
        let mut a = args.to_vec();
        a.push("--json");
        let out = self.ok(&a).await;
        serde_json::from_str(out.trim()).unwrap_or_else(|e| panic!("{args:?}: {e}: {out}"))
    }
}

/// What differs between the ways to reach a machine.
struct Machine {
    /// Arguments after `director host add box`; none when it is already
    /// connected.
    add: Vec<String>,
    /// `--binary`, when this program cannot run there.
    binary: Option<String>,
    /// The project's folder there.
    dir: String,
}

/// The machine answers; Director is installed; the project's runtime runs a
/// job there; its files, commands and changes can be seen; and everything
/// but the project's files can be removed again.
async fn a_machine_does_the_work(laptop: &mut Laptop, m: &Machine, relay: &str, admin: &str) {
    if !m.add.is_empty() {
        let mut add = vec!["host", "add", "box"];
        add.extend(m.add.iter().map(String::as_str));
        laptop.ok(&add).await;
    }
    let p = laptop.json(&["host", "probe", "box"]).await;
    assert_eq!(p["os"], "Linux", "{p}");
    assert!(p["cpus"].as_u64() > Some(0), "{p}");

    std::fs::write(laptop.repo.join("notes.md"), "# Notes\n").expect("write");
    laptop.ok(&["versions", "init"]).await;

    // The laptop gets its own token on the relay, then pushes.
    laptop
        .env
        .push(("DIRECTOR_RELAY_ADMIN".into(), admin.into()));
    let state = laptop.json(&["versions", "log"]).await;
    assert!(!state.to_string().is_empty());
    let project = project_id(&laptop.home);
    let token = director_cloud::relay::add_device_remote(relay, admin, "laptop", &project)
        .await
        .expect("token");
    laptop.env.push(("DIRECTOR_RELAY_TOKEN".into(), token));
    laptop
        .ok(&["cloud", "connect", "--device", "laptop", "relay", relay])
        .await;

    // Nothing to start from yet: deploying says so and installs nothing.
    let mut deploy = vec![
        "host".to_owned(),
        "deploy".into(),
        "box".into(),
        "--dir".into(),
        m.dir.clone(),
        "--env".into(),
        "DIRECTOR_TEST_SECRET".into(),
        "--allow-check=cat notes.md".into(),
        "--poll-seconds=1".into(),
        "--max-jobs-per-day=3".into(),
    ];
    if let Some(b) = &m.binary {
        deploy.extend(["--binary".into(), b.clone()]);
    }
    let deploy: Vec<&str> = deploy.iter().map(String::as_str).collect();
    laptop.env.push((
        "DIRECTOR_TEST_SECRET".into(),
        "it's $HOME `id` \"x\"".into(),
    ));
    let (ok, _, err) = laptop.run(&deploy).await;
    assert!(!ok && err.contains("cloud push"), "{err}");

    laptop.ok(&["cloud", "push"]).await;
    // Two secrets for the checks; one may leave this computer. The other
    // has no value, so looking for it would be an error.
    let secret = "first line\nit's $HOME `id` \"x\"";
    laptop
        .env
        .push(("DIRECTOR_SECRET_PROBE_KEY".into(), secret.into()));
    let state = std::fs::read_dir(laptop.home.join("projects"))
        .expect("projects")
        .flatten()
        .next()
        .expect("state")
        .path();
    std::fs::write(
        state.join("secrets.json"),
        r#"[{"name":"PROBE_KEY","checks":true,"machines":true},
            {"name":"STAYS_9F2","checks":true}]"#,
    )
    .expect("write");
    let d = laptop.json(&deploy).await;
    assert!(d["sent"].to_string().contains("\"PROBE_KEY\""), "{d}");
    assert_eq!(d["kept"], serde_json::json!(["STAYS_9F2"]), "{d}");
    secrets_reach_the_machine(laptop, m, secret).await;
    // Work that starts here would need the other one's value as well.
    std::fs::write(
        state.join("secrets.json"),
        r#"[{"name":"PROBE_KEY","checks":true,"machines":true}]"#,
    )
    .expect("write");
    assert_eq!(d["runtime"]["running"], true, "{d}");
    assert!(d["cloud_version"].is_string(), "{d}");
    // Names of what was sent are shown, never values.
    assert!(
        d["sent"].to_string().contains("DIRECTOR_TEST_SECRET"),
        "{d}"
    );
    assert!(!d.to_string().contains("`id`"), "{d}");

    // Files: the project is there, and copies go both ways unchanged.
    let ls = laptop.json(&["host", "ls", "box", &m.dir]).await;
    assert!(
        ls.as_array()
            .expect("files")
            .iter()
            .any(|f| f["name"] == "notes.md" && f["kind"] == "file" && f["size"] == 8),
        "{ls}"
    );
    let odd = laptop.home.join("odd.bin");
    let bytes: Vec<u8> = (0..=255u8).cycle().take(70_000).collect();
    std::fs::write(&odd, &bytes).expect("write");
    let there = format!("{}/with 'odd' name $x.bin", m.dir);
    let here = laptop.home.join("back.bin");
    let put = laptop
        .json(&["host", "put", "box", odd.to_str().expect("path"), &there])
        .await;
    assert_eq!(put["path"], there.as_str(), "{put}");
    // From the user's home, in folders that are made: the whole path is said.
    let kept = laptop
        .json(&[
            "host",
            "put",
            "box",
            odd.to_str().expect("path"),
            ".director/dropped/t1/a.bin",
        ])
        .await;
    let kept = kept["path"].as_str().expect("path").to_owned();
    assert!(
        kept.starts_with('/') && kept.ends_with("/.director/dropped/t1/a.bin"),
        "{kept}"
    );
    laptop
        .ok(&["host", "shell", "box", "--", "rm", "--", &kept])
        .await;
    laptop
        .ok(&["host", "get", "box", &there, here.to_str().expect("path")])
        .await;
    assert_eq!(std::fs::read(&here).expect("read"), bytes);
    stays_inside(laptop, m).await;
    the_same_commands_here_and_there(laptop).await;
    git_says_what_changed(laptop).await;
    a_terminal_there_is_measured(laptop).await;
    memory_is_limited_or_refused(laptop).await;
    a_recipe_is_checked_and_set_up(laptop, m).await;
    the_orchestrator_uses_the_machine(laptop, m).await;

    // Terminal: a command runs in the project's folder, with its arguments
    // as given.
    let out = laptop
        .ok(&[
            "host",
            "shell",
            "box",
            "--dir",
            &m.dir,
            "--",
            "sh",
            "-c",
            "pwd; printf '[%s]' \"$1\"",
            "sh",
            "a 'b' $c",
        ])
        .await;
    assert!(
        out.contains(&m.dir) && out.contains("[a 'b' $c]"),
        "{out:?}"
    );

    // Diffs: what changed there since its last version.
    let diff = laptop.ok(&["host", "diff", "box", "--json"]).await;
    assert!(diff.contains("odd"), "{diff}");
    laptop
        .ok(&["host", "shell", "box", "--", "rm", "--", &there])
        .await;

    // Execution: a job is taken by the runtime there. It was started with
    // one check, so anything else is refused on that machine.
    let q = laptop
        .json(&[
            "cloud", "queue", "--task", "Anything", "--check", "rm -rf /",
        ])
        .await;
    let id = q["id"].as_str().expect("id").to_owned();
    let mut done = Value::Null;
    for _ in 0..120 {
        done = laptop.json(&["cloud", "job", &id]).await;
        if done["result"]["state"].is_string() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    assert_eq!(done["result"]["state"], "REFUSED", "{done}");
    assert_eq!(done["result"]["holder"], "box", "{done}");

    // A machine of the user's cloud account is not deleted while the
    // project runs there.
    if m.add.is_empty() {
        let (ok, _, err) = laptop.run(&["machine", "delete", "box", "--yes"]).await;
        assert!(!ok && err.contains("still runs"), "{err}");
    }

    // Deploying again replaces the runtime rather than adding one.
    let again = laptop.json(&deploy).await;
    assert_eq!(again["runtime"]["running"], true, "{again}");
    laptop.ok(&["host", "stop", "box"]).await;
    let s = laptop.json(&["host", "status", "box"]).await;
    assert_eq!(s["runtime"]["running"], false, "{s}");

    // Undeploying also revokes the machine's token, and only that one.
    let u = laptop.json(&["host", "undeploy", "box"]).await;
    assert_eq!(u["token_revoked"], true, "{u}");
    let (ok, _, _) = laptop.run(&["host", "status", "box"]).await;
    assert!(!ok, "nothing is deployed any more");
    let kept = laptop.json(&["host", "ls", "box", &m.dir]).await;
    assert!(kept.to_string().contains("notes.md"), "{kept}");
    let left = laptop
        .json(&["host", "ls", "box", ".director/runtimes"])
        .await;
    assert_eq!(left.as_array().map(Vec::len), Some(0), "{left}");

    let r = laptop.json(&["cloud", "unpair", "box"]).await;
    assert_eq!(r["revoked"], false, "already revoked");
    laptop.ok(&["cloud", "status"]).await;

    // What a machine says in an error cannot steer this terminal.
    let (ok, _, err) = laptop
        .run(&["host", "ls", "box", "/none\u{1b}]0;title\u{7}"])
        .await;
    assert!(!ok && err.contains("title"), "{err:?}");
    assert!(!err.contains(['\u{1b}', '\u{7}']), "{err:?}");
}

/// The runtime's secrets are in its file, a terminal gets them when asked,
/// and nothing of them is left behind or in anybody's arguments.
async fn secrets_reach_the_machine(laptop: &Laptop, m: &Machine, secret: &str) {
    let shell = async |more: &[&str], script: &str| {
        let mut a = vec!["host", "shell", "box", "--dir", &m.dir];
        a.extend(more);
        a.extend(["--", "sh", "-c", script]);
        laptop.ok(&a).await
    };
    let kept = shell(
        &[],
        "set -a; for e in \"$HOME\"/.director/runtimes/*/env; do . \"$e\"; done; \
         printf '<%s>' \"$DIRECTOR_SECRET_PROBE_KEY\"",
    )
    .await;
    assert_eq!(kept.replace('\r', ""), format!("<{secret}>"));

    let show = "printf '<%s>' \"$PROBE_KEY\"; ls -A \"$HOME/.director/lent\" 2>/dev/null; :";
    let lent = shell(&["--secrets"], show).await;
    assert_eq!(lent.replace('\r', ""), format!("<{secret}>"));
    for without in [&[][..], &["--secrets=agents"]] {
        assert_eq!(shell(without, show).await.trim(), "<>");
    }
}

/// The Files view's colours: what git says about files on the machine, and
/// nothing from a repository whose own config names a program to run.
/// O-G01: `director files`, `terminal` and `ports` do the same on this
/// computer and, with `--host`, in the project's copy on the machine.
async fn the_same_commands_here_and_there(laptop: &Laptop) {
    for host in [None, Some("box")] {
        fn with<'a>(host: Option<&'a str>, args: &[&'a str]) -> Vec<&'a str> {
            let mut a = args.to_vec();
            if let Some(h) = host {
                a.extend(["--host", h]);
            }
            a
        }
        let on = |args: &[&'static str]| with(host, args);
        let what = host.unwrap_or("here");
        let note = laptop.home.join("o-g01.txt");
        std::fs::write(&note, format!("made {what}\n")).expect("write");
        let local = note.to_str().expect("path").to_owned();
        let put = on(&["files", "put", "", "o-g01.txt"]);
        let put: Vec<&str> = put
            .iter()
            .map(|a| if a.is_empty() { local.as_str() } else { a })
            .collect();
        laptop.ok(&put).await;
        let ls = laptop.json(&on(&["files", "ls"])).await;
        let mine = ls
            .as_array()
            .expect("files")
            .iter()
            .find(|f| f["name"] == "o-g01.txt")
            .unwrap_or_else(|| panic!("{what}: {ls}"))
            .clone();
        assert_eq!(mine["kind"], "file", "{what}: {mine}");
        let made = format!("made {what}");
        let found = laptop
            .json(&with(host, &["files", "find", &made, "--text"]))
            .await;
        assert_eq!(found[0]["path"], "o-g01.txt", "{what}: {found}");
        let got = laptop.ok(&on(&["files", "get", "o-g01.txt", "-"])).await;
        assert_eq!(got, format!("made {what}\n"));
        laptop
            .ok(&on(&["files", "mv", "o-g01.txt", "o-g01 moved.txt"]))
            .await;
        // Nothing outside the project, wherever it is.
        let (ok, _, err) = laptop.run(&on(&["files", "get", "../x", "-"])).await;
        assert!(!ok, "{what}: {err}");
        let (ok, _, err) = laptop.run(&on(&["files", "rm", ".git"])).await;
        assert!(!ok && err.contains("can be changed"), "{what}: {err}");

        // The terminal starts in the project's folder.
        let pwd: &[&str] = if host.is_none() && cfg!(windows) {
            &["cmd", "/d", "/c", "type", "o-g01 moved.txt"]
        } else {
            &["cat", "o-g01 moved.txt"]
        };
        let mut t = on(&["terminal"]);
        t.push("--");
        t.extend(pwd);
        let out = laptop.ok(&t).await;
        assert!(out.contains(&format!("made {what}")), "{what}: {out:?}");
        let mut fail = on(&["terminal"]);
        fail.extend(["--", "sh", "-c", "exit 3"]);
        if host.is_none() && cfg!(windows) {
            fail.truncate(fail.len() - 3);
            fail.extend(["cmd", "/d", "/c", "exit 3"]);
        }
        let (ok, _, _) = laptop.run(&fail).await;
        assert!(!ok, "{what}: how it ended is passed on");
        laptop.ok(&on(&["files", "rm", "o-g01 moved.txt"])).await;

        // Ports: one listening there is listed.
        let ports = laptop.json(&on(&["ports"])).await;
        assert!(ports.is_array(), "{what}: {ports}");
    }
    let (ok, _, err) = laptop.run(&["files", "ls", "--host", "nowhere"]).await;
    assert!(!ok && err.contains("not on nowhere"), "{err}");
}

async fn git_says_what_changed(laptop: &Laptop) {
    let made = laptop
        .ok(&[
            "host",
            "shell",
            "box",
            "--",
            "sh",
            "-c",
            "set -e; d=\"$HOME/director-git-probe\"; rm -rf \"$d\"; mkdir -p \"$d/src\" \"$d/build\"; \
             cd \"$d\"; git init -q; printf 'build/\\n' > .gitignore; echo a > src/kept.rs; \
             echo b > src/changed.rs; git add -A; \
             git -c user.name=t -c user.email=t@example.invalid commit -qm one; \
             echo c >> src/changed.rs; echo d > src/new.rs; echo e > build/out.o; printf '%s' \"$d\"",
        ])
        .await;
    let dir = made.trim().to_owned();
    let inside = format!("--inside={dir}");
    let git_of = |v: &Value, name: &str| {
        v.as_array()
            .and_then(|a| a.iter().find(|e| e["name"] == name))
            .map(|e| e["git"].clone())
            .unwrap_or_else(|| panic!("{name} in {v}"))
    };
    let src = laptop
        .json(&["host", "ls", "--git", &inside, "box", "src"])
        .await;
    assert_eq!(git_of(&src, "kept.rs"), Value::Null, "{src}");
    assert_eq!(git_of(&src, "changed.rs"), "modified", "{src}");
    assert_eq!(git_of(&src, "new.rs"), "untracked", "{src}");
    let top = laptop
        .json(&["host", "ls", "--git", &inside, "box", "."])
        .await;
    assert_eq!(git_of(&top, "src"), "modified", "{top}");
    assert_eq!(git_of(&top, "build"), "ignored", "{top}");

    laptop
        .ok(&[
            "host",
            "shell",
            "box",
            "--dir",
            &dir,
            "--",
            "git",
            "config",
            "filter.x.clean",
            "cat",
        ])
        .await;
    let top = laptop
        .json(&["host", "ls", "--git", &inside, "box", "."])
        .await;
    assert_eq!(git_of(&top, "src"), Value::Null, "{top}");
    laptop
        .ok(&["host", "shell", "box", "--", "rm", "-rf", &dir])
        .await;
}

/// What a terminal's programs use there is known here, by its id.
async fn a_terminal_there_is_measured(laptop: &Laptop) {
    // Each test has a mark of its own: they run at once on one computer, and
    // each ends all that has its mark.
    static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mark = format!("beef{:x}{n:02x}", std::process::id());
    let mut c = laptop.command(&[
        "host",
        "shell",
        "box",
        "--",
        "sh",
        "-c",
        "echo up; while :; do :; done",
    ]);
    c.env("DIRECTOR_TERMINAL", &mark)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true);
    let mut busy = c.spawn().expect("shell");
    let mut seen = Value::Null;
    // It is there once its shell is, which a busy machine takes a while for.
    let until = std::time::Instant::now() + std::time::Duration::from_secs(40);
    while std::time::Instant::now() < until {
        let (ok, out, err) = laptop.run(&["host", "--json", "load", "box"]).await;
        assert!(ok, "{out} {err}");
        seen = serde_json::from_str(&out).expect("json");
        if seen["terminals"][&mark]["cpu"]
            .as_f64()
            .is_some_and(|c| c > 0.0)
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    let u = &seen["terminals"][&mark];
    assert!(u["memory"].as_u64().is_some_and(|m| m > 0), "{seen}");
    assert!(u["cpu"].as_f64().is_some_and(|c| c > 0.0), "{seen}");
    let c = &seen["computer"];
    assert!(
        c["memory_total"].as_u64() > c["memory_used"].as_u64(),
        "{seen}"
    );
    let end = "for f in $(grep -l DIRECTOR_TERMINAL=MARK /proc/[0-9]*/environ 2>/dev/null); do \
               d=${f%/environ}; kill \"${d#/proc/}\"; done"
        .replace("MARK", &mark);
    let _ = laptop
        .run(&["host", "shell", "box", "--", "sh", "-c", &end])
        .await;
    let _ = busy.kill().await;
}

/// A terminal on the machine with a memory limit: held to it by a systemd
/// scope, or refused where there is none, never run without it.
async fn memory_is_limited_or_refused(laptop: &Laptop) {
    let (ok, out, err) = laptop
        .run(&["host", "shell", "box", "--memory=10", "--", "true"])
        .await;
    assert!(!ok && err.contains("32"), "too small: {out} {err}");
    // At most 300 MB, so it ends even where nothing holds it.
    let (ok, out, err) = laptop
        .run(&[
            "host",
            "shell",
            "box",
            "--memory=64",
            "--",
            "sh",
            "-c",
            "head -c 300000000 /dev/zero | tail >/dev/null && echo all-of-it",
        ])
        .await;
    assert!(
        !out.contains("all-of-it"),
        "the limit did not hold: {out} {err}"
    );
    if err.contains("cannot limit a terminal's memory") {
        assert!(!ok, "{err}");
        eprintln!("no memory limit on this machine: {err}");
    } else {
        let (ok, out, err) = laptop
            .run(&["host", "shell", "box", "--memory=64", "--", "echo", "small"])
            .await;
        assert!(ok && out.contains("small"), "{out} {err}");
    }
}

/// What the app's Files view asks for: files of the project's folder on the
/// machine, and nothing else there, whatever the path or a link says.
async fn stays_inside(laptop: &Laptop, m: &Machine) {
    let inside = format!("--inside={}", m.dir);
    let host = |rest: &[&str]| -> Vec<String> {
        let (what, rest) = rest.split_first().expect("a command");
        ["host", what, &inside]
            .iter()
            .chain(rest)
            .map(|s| (*s).to_owned())
            .collect()
    };
    let run = async |rest: &[&str]| {
        let args = host(rest);
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        laptop.run(&args).await
    };
    let here = laptop.home.join("inside.txt");
    let file = here.to_str().expect("path");
    std::fs::write(&here, "new text").expect("write");

    // Folders and links made on the machine itself.
    laptop
        .ok(&[
            "host",
            "shell",
            "box",
            "--dir",
            &m.dir,
            "--",
            "sh",
            "-c",
            "mkdir -p 'sub dir' && printf old > 'sub dir/run.sh' && chmod 755 'sub dir/run.sh' \
             && ln -s / away && ln -s /etc/passwd leak && ln -s 'sub dir' near",
        ])
        .await;

    let (ok, out, err) = run(&["get", "box", "sub dir/run.sh", "-"]).await;
    assert!(ok && out == "old", "{out} {err}");
    // A link that stays in the project is followed.
    let (ok, out, err) = run(&["get", "box", "near/run.sh", "-"]).await;
    assert!(ok && out == "old", "{out} {err}");

    let (ok, _, err) = run(&["put", "--new", "box", file, "sub dir/run.sh"]).await;
    assert!(!ok && err.contains("already exists"), "{err}");
    let (ok, _, err) = run(&["put", "box", file, "sub dir/run.sh"]).await;
    assert!(ok, "{err}");
    let (ok, out, err) = run(&["get", "box", "sub dir/run.sh", "-"]).await;
    assert!(ok && out == "new text", "{out} {err}");
    let mode = laptop
        .ok(&[
            "host",
            "shell",
            "box",
            "--dir",
            &m.dir,
            "--",
            "sh",
            "-c",
            "test -x 'sub dir/run.sh' && echo runs",
        ])
        .await;
    assert!(mode.contains("runs"), "{mode}");
    // A new one is as readable as any other new file there.
    let (ok, _, err) = run(&["put", "--new", "box", file, "sub dir/new.txt"]).await;
    assert!(ok, "{err}");
    let modes = laptop
        .ok(&[
            "host",
            "shell",
            "box",
            "--dir",
            &m.dir,
            "--",
            "sh",
            "-c",
            "cd 'sub dir' && touch other && ls -l new.txt other | cut -c1-10 | sort -u | wc -l; ls -A | wc -l",
        ])
        .await;
    let modes: Vec<&str> = modes.split_whitespace().collect();
    assert_eq!(modes, ["1", "3"], "the same mode, and nothing left over");

    let (ok, _, err) = run(&["ls", "box", "no such"]).await;
    assert!(!ok && err.contains("there is no folder no such"), "{err}");

    for bad in [
        &["ls", "box", ".."][..],
        &["ls", "box", "sub dir/../.."],
        &["ls", "box", "away"],
        &["ls", "box", "away/etc"],
        &["get", "box", "away/etc/passwd", "-"],
        &["get", "box", "leak", "-"],
        &["get", "box", "../../../../../../etc/passwd", "-"],
        &["put", "box", file, "../outside.txt"],
        &["put", "box", file, "away/tmp/outside.txt"],
        &["put", "box", file, "leak"],
    ] {
        let (ok, out, err) = run(bad).await;
        assert!(!ok && out.is_empty(), "{bad:?}: {out}");
        assert!(
            err.contains("outside the project") || err.contains("is a link"),
            "{bad:?}: {err}"
        );
    }
    // Found, renamed and deleted there, and nothing outside.
    let (ok, out, err) = run(&["find", "box", "RUN.sh"]).await;
    assert!(ok && out.contains("sub dir/run.sh"), "{out} {err}");
    let (ok, out, err) = run(&["find", "--text", "box", "NEW TEXT"]).await;
    assert!(
        ok && out.contains("sub dir/run.sh:1: new text"),
        "{out} {err}"
    );
    let (ok, _, err) = run(&["mv", "box", "sub dir/run.sh", "sub dir/moved.sh"]).await;
    assert!(ok, "{err}");
    let (ok, out, _) = run(&["get", "box", "sub dir/moved.sh", "-"]).await;
    assert!(ok && out == "new text", "{out}");
    for (bad, why) in [
        (
            &["mv", "box", "sub dir/moved.sh", "near"][..],
            "already exists",
        ),
        (
            &["mv", "box", "sub dir/moved.sh", "../moved.sh"],
            "outside the project",
        ),
        (&["mv", "box", "../etc", "x"], "outside the project"),
        (&["rm", "box", "sub dir"], "is a folder"),
        (&["rm", "box", "../x"], "outside the project"),
        (&["rm", "box", "."], "outside the project"),
    ] {
        let (ok, _, err) = run(bad).await;
        assert!(!ok && err.contains(why), "{bad:?}: {err}");
    }
    // A link goes, and what it leads to stays.
    let (ok, _, err) = run(&["rm", "box", "leak"]).await;
    assert!(ok, "{err}");
    let (ok, out, _) = run(&["ls", "box", "."]).await;
    assert!(ok && !out.contains("leak"), "{out}");
    laptop
        .ok(&["host", "shell", "box", "--", "test", "-e", "/etc/passwd"])
        .await;
    let (ok, _, err) = run(&["rm", "--recursive", "box", "sub dir"]).await;
    assert!(ok, "{err}");
    laptop
        .ok(&[
            "host", "shell", "box", "--dir", &m.dir, "--", "rm", "-rf", "away", "leak", "near",
            "sub dir",
        ])
        .await;
}

/// Spec §70: what the project needs is compared with the machine before work
/// moves there, and its setup runs only when the user said so.
async fn a_recipe_is_checked_and_set_up(laptop: &Laptop, m: &Machine) {
    let file = laptop.repo.join(".director").join("environment.toml");
    std::fs::create_dir_all(file.parent().expect("parent")).expect("mkdir");
    let recipe = |text: &str| std::fs::write(&file, text).expect("write");

    recipe("os = [\"linux\"]\n[tools]\nsh = \"*\"\nno-such-tool-x = \"*\"\n");
    let (ok, out, err) = laptop
        .run(&["environment", "check", "--host", "box", "--json"])
        .await;
    assert!(!ok, "{err}");
    let v: Value = serde_json::from_str(&out).expect("json");
    assert_eq!(v["lacks"].as_array().map(Vec::len), Some(1), "{v}");
    assert_eq!(v["lacks"][0]["what"], "no-such-tool-x");

    // Refused before anything is sent.
    recipe("os = [\"windows\"]\nmemory_mb = 900000000\n");
    let (ok, _, err) = laptop.run(&["host", "deploy", "box"]).await;
    assert!(!ok && err.contains("does not fit"), "{err}");
    assert!(err.contains("system") && err.contains("memory"), "{err}");

    recipe(
        "setup = [\"printf '%s' \\\"$GREETING $(pwd)\\\" > made.txt\", \"exit 7\", \"touch never\"]\n\
         [env]\nGREETING = \"it's $HOME\"\n",
    );
    let there = async |f: &str| {
        let inside = format!("--inside={}", m.dir);
        laptop.run(&["host", "get", &inside, "box", f, "-"]).await
    };
    let (ok, out, _) = laptop.run(&["environment", "setup", "--host", "box"]).await;
    assert!(!ok && out.contains("GREETING="), "shown, not run: {out}");
    assert!(!there("made.txt").await.0);
    let (ok, _, err) = laptop
        .run(&["environment", "setup", "--host", "box", "--yes"])
        .await;
    assert!(!ok && err.contains("exit code 7"), "{err}");
    let (_, made, _) = there("made.txt").await;
    assert!(made.starts_with("it's $HOME /"), "{made}");
    assert!(!there("never").await.0, "stops at the first failure");
    laptop
        .ok(&[
            "host", "shell", "box", "--dir", &m.dir, "--", "rm", "made.txt",
        ])
        .await;
    std::fs::remove_file(&file).expect("remove");
}

/// A worker model that only this computer can reach. Its worker writes down
/// the home folder of the machine its commands run on.
async fn worker_model() -> String {
    use axum::{Json, routing::post};
    use serde_json::json;
    async fn answer(Json(req): Json<Value>) -> Json<Value> {
        let text = req.to_string();
        if text.contains("TAKE YOUR TIME") {
            tokio::time::sleep(std::time::Duration::from_secs(300)).await;
        }
        let ran = req["messages"]
            .as_array()
            .is_some_and(|m| m.iter().any(|m| m["role"] == "tool"));
        let message = if ran {
            json!({"role": "assistant", "content": "far.txt is written."})
        } else {
            json!({"role": "assistant", "content": null, "tool_calls": [{
                "id": "call_1", "type": "function",
                "function": {"name": "run_command",
                             "arguments": "{\"command\":\"echo $HOME > far.txt\"}"}}]})
        };
        let finish = if ran { "stop" } else { "tool_calls" };
        Json(json!({
            "choices": [{"message": message, "finish_reason": finish}],
            "usage": {"prompt_tokens": 40, "completion_tokens": 8}
        }))
    }
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}/v1", l.local_addr().expect("addr"));
    tokio::spawn(async move {
        let app = axum::Router::new().route("/v1/chat/completions", post(answer));
        axum::serve(l, app).await.expect("model");
    });
    url
}

/// Spec §52 on another machine: the worker runs there, its model is called
/// from here, its verified files arrive here, and nothing stays there, also
/// when this side is killed while it works.
async fn the_orchestrator_uses_the_machine(laptop: &Laptop, m: &Machine) {
    let url = worker_model().await;
    let left = async || {
        let (ok, out, _) = laptop
            .run(&["host", "ls", "box", ".director/workers", "--json"])
            .await;
        if !ok {
            return 0;
        }
        let v: Value = serde_json::from_str(&out).expect("json");
        v.as_array().map_or(0, Vec::len)
    };
    let (ok, _, err) = laptop
        .run(&["orchestrate", "enable", "--machine", "nowhere"])
        .await;
    assert!(!ok && err.contains("nowhere"), "{err}");
    laptop
        .ok(&[
            "orchestrate",
            "enable",
            "--worker-model",
            "ollama/scripted",
            "--base-url",
            &url,
            "--machine",
            "box",
            "--work-here",
            "false",
        ])
        .await;
    // `sort` is on every system, and fails without the file.
    let plan = async |what: &str| {
        laptop
            .ok(&[
                "orchestrate",
                "plan",
                "--title",
                "far",
                "--objective",
                what,
                "--check",
                "sort far.txt",
            ])
            .await;
    };
    plan("Write far.txt").await;
    let report = laptop.json(&["orchestrate", "run"]).await;
    let st = laptop.json(&["orchestrate", "status"]).await;
    assert_eq!(st["items"][0]["status"], "integrated", "{report} {st}");
    assert_eq!(st["workers"][0]["machine"], "box", "{st}");
    let far = std::fs::read_to_string(laptop.repo.join("far.txt")).expect("far.txt");
    assert!(
        far.starts_with('/') && m.dir.starts_with(far.trim()),
        "{far}"
    );
    assert_eq!(left().await, 0);

    // Killed while its worker waits for the model.
    plan("TAKE YOUR TIME").await;
    let mut run = laptop
        .command(&["orchestrate", "run"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("run");
    let wait = async |n: usize| {
        for _ in 0..120 {
            if left().await == n {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        }
        panic!("there are not {n} workers' folders");
    };
    wait(1).await;
    run.kill().await.expect("kill");
    wait(0).await;
    laptop.ok(&["orchestrate", "cancel", "t2"]).await;
    std::fs::remove_file(laptop.repo.join("far.txt")).expect("remove");
}

/// The project's id, from the version store of the only project in `home`.
fn project_id(home: &Path) -> String {
    let dir = std::fs::read_dir(home.join("projects"))
        .expect("projects")
        .flatten()
        .next()
        .expect("a project")
        .path();
    let f = std::fs::read(dir.join("vcs").join("project.json")).expect("project.json");
    let v: Value = serde_json::from_slice(&f).expect("json");
    v["project_id"].as_str().expect("id").to_owned()
}

#[cfg(target_os = "linux")]
async fn start_relay(dir: &Path) -> (String, String) {
    let (r, admin) = director_cloud::Relay::open(dir).expect("relay");
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}", l.local_addr().expect("addr"));
    tokio::spawn(director_cloud::relay::serve(r, l));
    (url, admin.expect("admin token"))
}

#[cfg(target_os = "linux")]
mod linux {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// The host key a new machine reports after its first one is replaced.
    const NEW_KEY: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAINEWKEY";

    /// A program that stands in for `ssh`, with `there` as the machine's
    /// home. Root logins, which only the setup of a new machine makes, get
    /// the answer its script would give: the script itself would change
    /// this machine.
    fn fake_ssh(root: &Path, there: &Path) -> String {
        std::fs::create_dir_all(there).expect("home");
        let fake = root.join("fake-ssh");
        // The last argument is the command; sshd gives it to the login
        // shell. No systemd session is reachable from there.
        std::fs::write(
            &fake,
            format!(
                "#!/bin/sh\nfor last; do case \"$last\" in root@*) echo '{NEW_KEY}'; exit 0;; \
                 esac; done\ncd '{h}' || exit 255\nunset DIRECTOR_HOME \
                 DIRECTOR_RELAY_TOKEN DIRECTOR_RELAY_ADMIN DIRECTOR_TEST_SECRET \
                 DBUS_SESSION_BUS_ADDRESS XDG_RUNTIME_DIR\nHOME='{h}' exec sh -c \"$last\"\n",
                h = there.display()
            ),
        )
        .expect("write");
        std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        fake.display().to_string()
    }

    /// A stand-in for Hetzner's API, and the machines it has.
    async fn fake_hetzner() -> (std::sync::Arc<std::sync::Mutex<Vec<Value>>>, String) {
        use axum::{
            Json, Router,
            routing::{delete, get},
        };
        use serde_json::json;
        use std::sync::{Arc, Mutex};

        let servers: Arc<Mutex<Vec<Value>>> = Arc::default();
        let (s1, s2, s3) = (servers.clone(), servers.clone(), servers.clone());
        let price = |h: &str, m: &str| {
            json!([{"location": "fsn1", "price_hourly": {"gross": h},
                "price_monthly": {"gross": m}}])
        };
        let pricing = json!({"pricing": {"currency": "EUR",
            "primary_ips": [{"type": "ipv4", "prices": price("0.001", "0.60")}]}});
        let types = json!({"server_types": [{"name": "cx23", "cores": 2, "memory": 4,
            "disk": 40, "architecture": "x86", "prices": price("0.01", "5.00"),
            "locations": [{"name": "fsn1", "available": true, "deprecation": null}]}]});
        let app = Router::new()
            .route("/pricing", get(|| async { Json(pricing) }))
            .route("/server_types", get(|| async { Json(types) }))
            .route(
                "/servers",
                get(|| async move { Json(json!({"servers": *s1.lock().expect("lock")})) }).post(
                    |Json(b): Json<Value>| async move {
                        let s = json!({"id": 9, "status": "running", "sent": b,
                            "public_net": {"ipv4": {"ip": "127.0.0.1"}}});
                        s2.lock().expect("lock").push(s.clone());
                        Json(json!({ "server": s }))
                    },
                ),
            )
            .route(
                "/servers/{id}",
                delete(|| async move {
                    s3.lock().expect("lock").clear();
                    axum::http::StatusCode::NO_CONTENT
                }),
            );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let api = format!("http://{}", l.local_addr().expect("addr"));
        tokio::spawn(async move { axum::serve(l, app).await.expect("api") });
        (servers, api)
    }

    /// §149 on a stand-in for Hetzner's API: a price is shown and accepted,
    /// the machine is created and set up over a checked connection, the
    /// project is installed and works there, the cost is visible, and
    /// deleting the machine ends it.
    #[tokio::test(flavor = "multi_thread")]
    async fn s149_a_machine_is_created_used_paid_for_and_deleted() {
        let tmp = tempfile::tempdir().expect("tmp");
        let root = tmp.path().canonicalize().expect("root");
        let there = root.join("machine");
        let (servers, api) = fake_hetzner().await;
        let mut laptop = Laptop::new(&root);
        laptop.env.extend([
            ("DIRECTOR_SSH".to_owned(), fake_ssh(&root, &there)),
            ("DIRECTOR_COMPUTE_API".to_owned(), api),
            ("HCLOUD_TOKEN".to_owned(), "test-token".to_owned()),
        ]);
        let sizes = laptop.json(&["machine", "sizes", "hetzner"]).await;
        assert_eq!(sizes[0]["price"]["monthly"], 5.6, "{sizes}");

        // Without accepting the price, or for less than it, nothing happens.
        let create = [
            "machine",
            "create",
            "box",
            "--provider",
            "hetzner",
            "--size",
            "cx23",
            "--region",
            "fsn1",
        ];
        let (ok, _, err) = laptop.run(&create).await;
        assert!(!ok && err.contains("--accept-monthly 5.60"), "{err}");
        let with = |max: &'static str| {
            let mut a = create.to_vec();
            a.extend(["--accept-monthly", max]);
            a
        };
        let (ok, _, err) = laptop.run(&with("5.59")).await;
        assert!(!ok && err.contains("nothing was created"), "{err}");
        assert!(servers.lock().expect("lock").is_empty());

        let made = laptop.json(&with("5.60")).await;
        assert_eq!(made["address"], "127.0.0.1", "{made}");
        // The machine never gets the provider's token, and the key it was
        // started with is replaced and forgotten.
        let sent = servers.lock().expect("lock")[0]["sent"].to_string();
        assert!(sent.contains("#cloud-config") && !sent.contains("test-token"));
        let keys = laptop.home.join("machines").join("box");
        let known = std::fs::read_to_string(keys.join("known_hosts")).expect("known_hosts");
        assert_eq!(known, format!("127.0.0.1 {NEW_KEY}\n"));
        assert!(!keys.join("first_host_key").exists());

        let (relay, admin) = start_relay(&root.join("relay")).await;
        let m = Machine {
            add: Vec::new(),
            binary: None,
            dir: there.join("work").display().to_string(),
        };
        a_machine_does_the_work(&mut laptop, &m, &relay, &admin).await;

        let list = laptop.json(&["machine", "list"]).await;
        assert_eq!(list[0]["state"], "running", "{list}");
        assert!(
            list[0]["estimated_cost"].as_f64() >= Some(0.011),
            "a started hour counts: {list}"
        );
        let (ok, _, _) = laptop.run(&["machine", "delete", "box"]).await;
        assert!(!ok, "deleting asks first");
        assert_eq!(servers.lock().expect("lock").len(), 1);
        laptop.ok(&["machine", "delete", "box", "--yes"]).await;
        assert!(servers.lock().expect("lock").is_empty());
        assert!(!keys.exists(), "its keys go with it");
        let list = laptop.json(&["machine", "list"]).await;
        assert_eq!(list.as_array().map(Vec::len), Some(0), "{list}");
        // What it cost stays on record.
        let all = laptop.json(&["machine", "list", "--all"]).await;
        assert_eq!(all[0]["state"], "deleted", "{all}");
    }

    /// Moves the time `box` is to be deleted at into the past.
    fn its_time_comes(laptop: &Laptop) {
        let f = laptop.home.join("machines.json");
        let mut v: Value =
            serde_json::from_slice(&std::fs::read(&f).expect("machines")).expect("json");
        for m in v["machines"].as_array_mut().expect("list") {
            if m["deleted_at"].is_null() {
                m["ends"]["at"] = "2026-01-01T00:00:00Z".into();
            }
        }
        std::fs::write(&f, v.to_string()).expect("write");
    }

    /// Scheduled shutdown (§69): the machine is deleted at the time the
    /// user chose, but not while work there is unfinished, is only there,
    /// or cannot be checked, unless the user said so.
    #[tokio::test(flavor = "multi_thread")]
    async fn s69_a_machine_is_deleted_at_its_time_and_not_with_work_on_it() {
        let tmp = tempfile::tempdir().expect("tmp");
        let root = tmp.path().canonicalize().expect("root");
        let there = root.join("machine");
        let (servers, api) = fake_hetzner().await;
        let (relay, admin) = start_relay(&root.join("relay")).await;
        let mut laptop = Laptop::new(&root);
        laptop.env.extend([
            ("DIRECTOR_SSH".to_owned(), fake_ssh(&root, &there)),
            ("DIRECTOR_COMPUTE_API".to_owned(), api),
            ("HCLOUD_TOKEN".to_owned(), "test-token".to_owned()),
            ("DIRECTOR_RELAY_ADMIN".to_owned(), admin.clone()),
        ]);
        let create = |more: &[&'static str]| {
            let mut a = "machine create box --provider hetzner --size cx23 --region fsn1 \
                         --accept-monthly 5.60"
                .split_whitespace()
                .collect::<Vec<_>>();
            a.extend(more);
            a
        };
        let there_are = |n: usize| assert_eq!(servers.lock().expect("lock").len(), n);
        // One answer of `machine due`, about one machine.
        async fn due(laptop: &Laptop) -> (bool, String) {
            let v = laptop.json(&["machine", "due"]).await;
            assert_eq!(v.as_array().map(Vec::len), Some(1), "{v}");
            (
                v[0]["deleted"] == true,
                v[0]["note"].as_str().unwrap_or_default().to_owned(),
            )
        }

        let (ok, _, err) = laptop.run(&create(&["--delete-in", "soon"])).await;
        assert!(!ok && err.contains("8h"), "{err}");
        there_are(0);
        let made = laptop.json(&create(&["--delete-in", "8h"])).await;
        assert!(made["delete_at"].is_string(), "{made}");
        let v = laptop.json(&["machine", "due"]).await;
        assert_eq!(v, serde_json::json!([]), "its time has not come");

        // The project runs there.
        std::fs::write(laptop.repo.join("notes.md"), "# Notes\n").expect("write");
        laptop.ok(&["versions", "init"]).await;
        let project = project_id(&laptop.home);
        let token = director_cloud::relay::add_device_remote(&relay, &admin, "laptop", &project)
            .await
            .expect("token");
        laptop.env.push(("DIRECTOR_RELAY_TOKEN".into(), token));
        laptop
            .ok(&["cloud", "connect", "--device", "laptop", "relay", &relay])
            .await;
        laptop.ok(&["cloud", "push"]).await;
        let dir = there.join("work");
        let dir = dir.to_str().expect("path");
        laptop.ok(&["host", "deploy", "box", "--dir", dir]).await;

        // A file that is only there keeps it.
        its_time_comes(&laptop);
        std::fs::write(there.join("work/only-there.txt"), "x").expect("write");
        let (gone, why) = due(&laptop).await;
        assert!(
            !gone && why.contains("1 changed file(s) only there"),
            "{why}"
        );
        let list = laptop.json(&["machine", "list"]).await;
        assert_eq!(list[0]["note"], why.as_str(), "{list}");
        std::fs::remove_file(there.join("work/only-there.txt")).expect("remove");

        // So does a version that never reached the cloud.
        let far = |args: &'static str| {
            let mut a = vec!["host", "shell", "box", "--dir", dir, "--", "sh", "-c"];
            a.push(args);
            a
        };
        std::fs::write(there.join("work/notes.md"), "# Changed there\n").expect("write");
        laptop
            .ok(&far(
                "\"$HOME/.director/bin/director\" versions checkpoint --message there",
            ))
            .await;
        let (gone, why) = due(&laptop).await;
        assert!(!gone && why.contains("not in the cloud"), "{why}");
        laptop
            .ok(&far("set -a; . \"$HOME\"/.director/runtimes/*/env; \
                 \"$HOME/.director/bin/director\" cloud push"))
            .await;

        // So does a worker of an Orchestrator.
        let mut worker = laptop
            .command(&far("exec \"$HOME/.director/bin/director\" worker"))
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("worker");
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        let (gone, why) = due(&laptop).await;
        assert!(!gone && why.contains("worker"), "{why}");
        drop(worker.stdin.take());
        worker.wait().await.expect("worker ends");

        // So does a machine that does not answer.
        let ssh = laptop.env[0].1.clone();
        laptop.env[0].1 = "/bin/false".into();
        let (gone, why) = due(&laptop).await;
        assert!(!gone && why.contains("could not be checked"), "{why}");
        laptop.env[0].1 = ssh;

        // The list of hosts may name another machine by now. What is looked
        // at, and deleted, is the one that was created.
        laptop.ok(&["host", "stop", "box"]).await;
        laptop
            .ok(&["host", "add", "box", "ssh", "other@elsewhere"])
            .await;
        there_are(1);
        let (gone, why) = due(&laptop).await;
        assert!(gone && why.is_empty(), "{why}");
        there_are(0);
        assert!(!laptop.home.join("machines").join("box").exists());
        let r = laptop.json(&["cloud", "unpair", "box"]).await;
        assert_eq!(r["revoked"], false, "its relay token went with it");
        let (ok, _, err) = laptop.run(&["host", "status", "box"]).await;
        assert!(!ok, "the project is on it no longer: {err}");

        // The user may say that it goes whatever is there. Nothing is set
        // without a yes, or for a time that has passed, and it can be
        // called off.
        laptop.ok(&create(&[])).await;
        let set = [
            "machine",
            "schedule",
            "box",
            "--in",
            "1h",
            "--even-with-work",
        ];
        let (ok, _, err) = laptop.run(&set).await;
        assert!(!ok && err.contains("--yes"), "{err}");
        let (ok, _, err) = laptop
            .run(&[
                "machine",
                "schedule",
                "box",
                "--at",
                "2026-01-01 10:00",
                "--yes",
            ])
            .await;
        assert!(!ok && err.contains("has passed"), "{err}");
        let (ok, _, _) = laptop.run(&["machine", "schedule", "box", "--yes"]).await;
        assert!(!ok, "a time, or --off");
        let mut set = set.to_vec();
        set.push("--yes");
        laptop.ok(&set).await;
        laptop.ok(&["machine", "schedule", "box", "--off"]).await;
        let list = laptop.json(&["machine", "list"]).await;
        assert!(list[0]["delete_at"].is_null(), "{list}");
        laptop.ok(&set).await;
        its_time_comes(&laptop);
        laptop.env[0].1 = "/bin/false".into();
        let (gone, why) = due(&laptop).await;
        assert!(gone && why.is_empty(), "{why}");
        there_are(0);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn s155_a_machine_over_ssh_does_the_work() {
        let tmp = tempfile::tempdir().expect("tmp");
        let root = tmp.path().canonicalize().expect("root");
        let there = root.join("machine");
        let (relay, admin) = start_relay(&root.join("relay")).await;
        let mut laptop = Laptop::new(&root);
        laptop
            .env
            .push(("DIRECTOR_SSH".into(), fake_ssh(&root, &there)));
        let m = Machine {
            add: vec!["ssh".into(), "me@machine".into()],
            binary: None,
            dir: there.join("work/my app").display().to_string(),
        };
        a_machine_does_the_work(&mut laptop, &m, &relay, &admin).await;
        its_conversations_are_found(&laptop, &there).await;
    }

    /// What the agents on a machine talked about is searched from here
    /// (O-A15).
    async fn its_conversations_are_found(laptop: &Laptop, there: &Path) {
        let talks = there.join(".claude").join("projects").join("p");
        std::fs::create_dir_all(&talks).expect("mkdir");
        let one = |id: &str, text: &str| {
            let v = serde_json::json!({"type": "user", "sessionId": id, "cwd": "/w",
                "timestamp": "2026-12-24T10:00:00Z", "message": {"role": "user", "content": text}});
            std::fs::write(talks.join(format!("{id}.jsonl")), format!("{v}\n")).expect("write");
        };
        one("far-1", "Mend the -- quoted 'parser'");
        one("far-2", "Something else");
        let all = laptop
            .json(&["sessions", "--host", "box", "--json", "list"])
            .await;
        assert_eq!(all.as_array().map(Vec::len), Some(2), "{all}");
        // `json` would put its flag behind what is searched for.
        let found = laptop
            .ok(&[
                "sessions",
                "--host",
                "box",
                "--json",
                "search",
                "--",
                "-- quoted 'parser'",
            ])
            .await;
        let found: Value = serde_json::from_str(found.trim()).expect("json");
        assert_eq!(found[0]["reference"], "claude:far-1", "{found}");
        let s = laptop
            .json(&[
                "sessions",
                "--host",
                "box",
                "--json",
                "show",
                "claude:far-1",
            ])
            .await;
        assert_eq!(s["summary"]["native_id"], "far-1", "{s}");
        let (ok, _, why) = laptop
            .run(&["sessions", "--host", "box", "import", "claude:far-1"])
            .await;
        assert!(!ok && why.contains("--host is for"), "{why}");
    }

    /// Stops sshd when the test ends, however it ends.
    struct Sshd(std::process::Child);
    impl Drop for Sshd {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn keygen(path: &Path) {
        let ok = std::process::Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-f"])
            .arg(path)
            .status()
            .expect("ssh-keygen")
            .success();
        assert!(ok);
    }

    /// The built-in browser reaches what a machine reaches (O-E01): through
    /// a proxy that is there while somebody holds its input.
    async fn the_browsers_way(laptop: &Laptop, there: u16) {
        use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _};
        let mut child = laptop
            .command(&["host", "proxy", "box"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("proxy");
        let mut said = String::new();
        tokio::io::BufReader::new(child.stdout.take().expect("stdout"))
            .read_line(&mut said)
            .await
            .expect("a line");
        let port = serde_json::from_str::<Value>(&said).expect("json")["port"].clone();
        let port = u16::try_from(port.as_u64().expect("a port")).expect("a port");
        // As a browser asks: SOCKS 5, and the name is looked up over there.
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .expect("connect");
        s.write_all(&[5, 1, 0]).await.expect("hello");
        let mut r = [0u8; 2];
        s.read_exact(&mut r).await.expect("hello");
        assert_eq!(r, [5, 0]);
        let mut ask = vec![5, 1, 0, 3, 9];
        ask.extend(b"127.0.0.1");
        ask.extend(there.to_be_bytes());
        s.write_all(&ask).await.expect("ask");
        let mut r = [0u8; 10];
        s.read_exact(&mut r).await.expect("answer");
        assert_eq!(r[1], 0, "it is open: {r:?}");
        s.write_all(b"GET / HTTP/1.0\r\n\r\n").await.expect("get");
        let mut page = String::new();
        s.read_to_string(&mut page).await.expect("page");
        assert!(page.ends_with("preview"), "{page}");

        drop(child.stdin.take());
        let limit = std::time::Duration::from_secs(10);
        let end = tokio::time::timeout(limit, child.wait()).await;
        assert!(end.expect("it ends").expect("wait").success());
        let mut gone = false;
        for _ in 0..50 {
            gone = std::net::TcpStream::connect(("127.0.0.1", port)).is_err();
            if gone {
                break;
            }
            tokio::time::sleep(limit / 100).await;
        }
        assert!(gone, "ssh ends with it");
    }

    /// Through real OpenSSH: an unknown host key is refused until the user
    /// has accepted it, a changed one is refused, and a preview of a server
    /// on the machine's loopback opens here.
    #[tokio::test(flavor = "multi_thread")]
    async fn s155_real_openssh_with_host_keys_and_a_preview() {
        let sshd = Path::new("/usr/sbin/sshd");
        if !sshd.exists() {
            eprintln!("skipped: no /usr/sbin/sshd here");
            return;
        }
        let tmp = tempfile::tempdir().expect("tmp");
        let root = tmp.path().canonicalize().expect("root");
        let (host_key, user_key) = (root.join("host_key"), root.join("user_key"));
        keygen(&host_key);
        keygen(&user_key);
        std::fs::copy(root.join("user_key.pub"), root.join("authorized")).expect("copy");
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .expect("bind")
            .local_addr()
            .expect("addr")
            .port();
        let conf = root.join("sshd_config");
        std::fs::write(
            &conf,
            format!(
                "Port {port}\nListenAddress 127.0.0.1\nHostKey {}\nAuthorizedKeysFile {}\n\
                 PidFile none\nStrictModes no\nUsePAM no\nPasswordAuthentication no\n",
                host_key.display(),
                root.join("authorized").display()
            ),
        )
        .expect("write");
        let _sshd = Sshd(
            std::process::Command::new(sshd)
                .args(["-D", "-e", "-f"])
                .arg(&conf)
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("sshd"),
        );
        for _ in 0..50 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        let user = String::from_utf8(
            std::process::Command::new("id")
                .arg("-un")
                .output()
                .expect("id")
                .stdout,
        )
        .expect("utf8");
        let known = root.join("known hosts");
        std::fs::write(&known, "").expect("write");
        let laptop = Laptop::new(&root);
        // The record names its own known_hosts, so the user's is untouched.
        let record = |target: String| {
            serde_json::json!({"hosts": [{
                "name": "box", "kind": "ssh", "target": target, "port": port,
                "identity": user_key, "known_hosts": known,
            }]})
            .to_string()
        };
        std::fs::create_dir_all(&laptop.home).expect("home");
        let hosts = laptop.home.join("hosts.json");
        std::fs::write(&hosts, record(format!("{}@127.0.0.1", user.trim()))).expect("write");

        let (ok, _, err) = laptop.run(&["host", "probe", "box"]).await;
        assert!(!ok && err.contains("fingerprint"), "{err}");

        // The user accepts the key, as `ssh` would record it.
        let public = std::fs::read_to_string(root.join("host_key.pub")).expect("read");
        std::fs::write(&known, format!("[127.0.0.1]:{port} {public}")).expect("write");
        let p = laptop.json(&["host", "probe", "box"]).await;
        assert_eq!(p["user"], user.trim(), "{p}");
        let out = laptop
            .ok(&["host", "shell", "box", "--", "printf", "[%s]", "a 'b' $c"])
            .await;
        assert!(out.contains("[a 'b' $c]"), "{out:?}");

        // A preview of what serves on the machine's loopback.
        let web = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let there = web.local_addr().expect("addr").port();
        tokio::spawn(async move {
            let app = axum::Router::new().route("/", axum::routing::get(|| async { "preview" }));
            axum::serve(web, app).await.expect("web");
        });
        let here = std::net::TcpListener::bind("127.0.0.1:0")
            .expect("bind")
            .local_addr()
            .expect("addr")
            .port();
        let (t, l) = (there.to_string(), here.to_string());
        let mut child = laptop
            .command(&["host", "forward", "box", &t, "--local", &l])
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .expect("forward");
        let mut body = String::new();
        for _ in 0..50 {
            if let Ok(r) = reqwest::get(format!("http://127.0.0.1:{here}/")).await {
                body = r.text().await.expect("body");
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        // As a terminal that closes does: its `ssh` ends as well.
        director_tools::kill_tree(child.id().expect("it runs")).await;
        child.wait().await.expect("stop");
        assert_eq!(body, "preview");
        the_browsers_way(&laptop, there).await;

        // Another key for the same address is refused, not accepted.
        keygen(&root.join("other"));
        let other = std::fs::read_to_string(root.join("other.pub")).expect("read");
        std::fs::write(&known, format!("[127.0.0.1]:{port} {other}")).expect("write");
        let (ok, _, err) = laptop.run(&["host", "probe", "box"]).await;
        assert!(!ok && err.contains("changed"), "{err}");
    }
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn s155_a_wsl_distribution_does_the_work() {
    let (Ok(distro), Ok(bin)) = (
        std::env::var("DIRECTOR_TEST_WSL"),
        std::env::var("DIRECTOR_TEST_LINUX_BIN"),
    ) else {
        eprintln!("skipped: set DIRECTOR_TEST_WSL and DIRECTOR_TEST_LINUX_BIN");
        return;
    };
    let tmp = tempfile::tempdir().expect("tmp");
    let mut laptop = Laptop::new(tmp.path());
    laptop
        .ok(&["host", "add", "relaybox", "wsl", &distro])
        .await;
    laptop
        .ok(&["host", "install", "relaybox", "--binary", &bin])
        .await;
    let p = laptop.json(&["host", "probe", "relaybox"]).await;
    let home = p["home"].as_str().expect("home").to_owned();
    let dir = format!("{home}/director-test-{}", std::process::id());
    // The relay runs inside the distribution: its loopback is reachable
    // from Windows, while Windows' is not from there.
    let mut relay = laptop
        .command(&[
            "host",
            "shell",
            "relaybox",
            "--",
            &format!("{home}/.director/bin/director"),
            "relay",
            "serve",
            "--dir",
            &format!("{dir}/relay"),
            "--bind",
            "127.0.0.1:18787",
        ])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("relay");
    use tokio::io::{AsyncBufReadExt, BufReader};
    let mut err = BufReader::new(relay.stderr.take().expect("stderr")).lines();
    let line = tokio::time::timeout(std::time::Duration::from_secs(30), err.next_line())
        .await
        .expect("the relay starts")
        .expect("read")
        .expect("line");
    let admin = line.rsplit(' ').next().expect("token").trim().to_owned();
    let url = "http://127.0.0.1:18787";
    for _ in 0..50 {
        if tokio::net::TcpStream::connect("127.0.0.1:18787")
            .await
            .is_ok()
        {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
    let m = Machine {
        add: vec!["wsl".into(), distro],
        binary: Some(bin),
        dir: format!("{dir}/my app"),
    };
    a_machine_does_the_work(&mut laptop, &m, url, &admin).await;
    laptop
        .ok(&[
            "host",
            "shell",
            "relaybox",
            "--",
            "pkill",
            "-f",
            "relay serve --dir",
        ])
        .await;
    let _ = relay.wait().await;
    laptop
        .ok(&["host", "shell", "relaybox", "--", "rm", "-rf", "--", &dir])
        .await;
}

/// Hosts are kept by name, and nothing that could be read as an option of
/// `ssh` is accepted as one.
#[tokio::test(flavor = "multi_thread")]
async fn hosts_are_added_listed_and_removed() {
    let tmp = tempfile::tempdir().expect("tmp");
    let laptop = Laptop::new(tmp.path());
    laptop
        .ok(&["host", "add", "box", "ssh", "me@example.invalid"])
        .await;
    for bad in ["-oProxyCommand=calc", "me@host;id"] {
        let (ok, _, err) = laptop.run(&["host", "add", "bad", "ssh", "--", bad]).await;
        assert!(!ok && err.contains("not user@host"), "{err}");
    }
    let l = laptop.json(&["host", "list"]).await;
    assert_eq!(l["hosts"].as_array().map(Vec::len), Some(1), "{l}");
    assert_eq!(l["hosts"][0]["target"], "me@example.invalid");
    laptop.ok(&["host", "remove", "box"]).await;
    let l = laptop.json(&["host", "list"]).await;
    assert_eq!(l["hosts"].as_array().map(Vec::len), Some(0), "{l}");
}
