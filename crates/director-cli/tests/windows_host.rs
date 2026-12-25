//! A Windows machine reached over SSH does the work (O-I02).
//!
//! With `DIRECTOR_TEST_WINDOWS_SSH` (`user@host`) and
//! `DIRECTOR_TEST_WINDOWS_KEY` it is a real SSH server, whose host key the
//! user's `known_hosts` has. Otherwise this program itself stands in for
//! `ssh`, which is why it has a `main` of its own: it hands the line to the
//! shell as the server of Windows does, with another folder as the home.

#[cfg(not(windows))]
fn main() {
    if std::env::args().any(|a| a == "--list") {
        println!("0 tests, 0 benchmarks");
    } else {
        println!("\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out");
    }
}

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "-oStrictHostKeyChecking=yes") {
        windows::ssh(&args);
    }
    if args.iter().any(|a| a == "--list") {
        println!("windows_host: test\n\n1 test, 0 benchmarks");
        return;
    }
    tokio::runtime::Runtime::new()
        .expect("runtime")
        .block_on(windows::a_windows_machine_does_the_work());
    println!("\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out");
}

#[cfg(windows)]
mod windows {
    use std::os::windows::process::CommandExt as _;
    use std::path::{Path, PathBuf};
    use std::process::Stdio;
    use std::time::Duration;

    use serde_json::{Value, json};

    /// Where the stand-in keeps the machine's home, and its shell.
    const HOME: &str = "STAND_IN_HOME";
    const SHELL: &str = "STAND_IN_SHELL";

    /// `ssh … -- target line`, as Windows' OpenSSH server runs the line.
    pub fn ssh(args: &[String]) -> ! {
        let line = args.last().expect("a line");
        let home = std::env::var_os(HOME).expect("home");
        let mut c = if std::env::var(SHELL).is_ok_and(|s| s == "powershell") {
            let mut c = std::process::Command::new("powershell.exe");
            // For a terminal, the real one does not quote it.
            c.raw_arg(format!("-c {line}"));
            c
        } else {
            let mut c = std::process::Command::new("cmd.exe");
            c.raw_arg(format!("/c \"{line}\""));
            c
        };
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().starts_with("DIRECTOR_") {
                c.env_remove(k);
            }
        }
        let end = c
            .env("HOME", &home)
            .env("USERPROFILE", &home)
            .current_dir(&home)
            .status()
            .expect("the shell");
        std::process::exit(end.code().unwrap_or(1))
    }

    fn director() -> PathBuf {
        std::env::var_os("DIRECTOR_TEST_BIN")
            .map_or_else(|| env!("CARGO_BIN_EXE_director").into(), PathBuf::from)
    }

    struct Laptop {
        home: PathBuf,
        repo: PathBuf,
        env: Vec<(String, String)>,
    }

    impl Laptop {
        async fn run(&self, args: &[&str]) -> (bool, String, String) {
            let mut c = tokio::process::Command::new(director());
            c.args(args)
                .current_dir(&self.repo)
                .env("DIRECTOR_HOME", &self.home)
                .envs(self.env.iter().map(|(k, v)| (k, v)))
                .stdin(Stdio::null())
                .kill_on_drop(true);
            let out = tokio::time::timeout(Duration::from_secs(240), c.output())
                .await
                .unwrap_or_else(|_| panic!("director {args:?} did not end"))
                .expect("director");
            let text = |b: &[u8]| String::from_utf8_lossy(b).replace('\r', "");
            (out.status.success(), text(&out.stdout), text(&out.stderr))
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

        async fn shell(&self, script: &str) -> String {
            self.ok(&["host", "shell", "box", "--", "sh", "-c", script])
                .await
        }
    }

    pub async fn a_windows_machine_does_the_work() {
        let real = std::env::var("DIRECTOR_TEST_WINDOWS_SSH").ok();
        let tmp = tempfile::tempdir().expect("tmp");
        // Its long name, which the machine tells: a runner's is `RUNNER~1`.
        let long = std::fs::canonicalize(tmp.path()).expect("long");
        let long = long.to_str().expect("path");
        let there = Path::new(long.trim_start_matches(r"\\?\")).join("there");
        std::fs::create_dir_all(&there).expect("there");
        // The owner of a machine can choose either as the shell of SSH.
        let shells: &[&str] = match &real {
            Some(_) => &["real"],
            None => &["cmd", "powershell"],
        };
        for shell in shells {
            let root = tmp.path().join(shell);
            let mut l = Laptop {
                home: root.join("home"),
                repo: root.join("my app"),
                env: Vec::new(),
            };
            std::fs::create_dir_all(&l.repo).expect("repo");
            let mut add = vec!["host", "add", "box", "ssh"];
            let key = std::env::var("DIRECTOR_TEST_WINDOWS_KEY").unwrap_or_default();
            match &real {
                Some(t) => add.extend([t.as_str(), "--identity", &key]),
                None => {
                    let me = std::env::current_exe().expect("me");
                    for (k, v) in [
                        ("DIRECTOR_SSH", me.as_path()),
                        (HOME, &there),
                        (SHELL, Path::new(shell)),
                    ] {
                        l.env.push((k.into(), v.display().to_string()));
                    }
                    add.push("me@there");
                }
            }
            // It says what is missing, and then it is known.
            l.ok(&add).await;
            let (ok, _, err) = l.run(&["host", "probe", "box"]).await;
            assert!(!ok && err.contains("--windows"), "{shell}: {err}");
            add.push("--windows");
            l.ok(&add).await;
            println!("{shell}: files and commands");
            files_and_commands(&l).await;
            if *shell != "powershell" {
                println!("{shell}: a runtime");
                a_runtime(&mut l).await;
                println!("{shell}: a worker");
                a_worker(&l).await;
            }
        }
    }

    async fn files_and_commands(l: &Laptop) {
        let p = l.json(&["host", "probe", "box"]).await;
        assert_eq!(p["os"], "Windows", "{p}");
        let home = p["home"].as_str().expect("home").to_owned();
        assert_eq!(home.as_bytes()[1], b':', "as Windows' programs say it: {p}");
        for n in ["cpus", "memory_mb", "disk_free_mb"] {
            assert!(p[n].as_u64() > Some(0), "{n}: {p}");
        }
        assert!(p["tools"].to_string().contains("\"git\""), "{p}");

        l.ok(&["host", "install", "box"]).await;
        let again = l.json(&["host", "install", "box"]).await;
        assert_eq!(again["installed"], false, "it is there: {again}");
        let bin = format!("{home}/.director/bin/director.exe");
        let v = l
            .ok(&["host", "shell", "box", "--", &bin, "--version"])
            .await;
        assert!(v.contains(env!("CARGO_PKG_VERSION")), "{v}");

        // Files go both ways unchanged, and nothing leaves the folder.
        let dir = format!("{home}/some work");
        let inside = format!("--inside={dir}");
        l.shell("mkdir -p \"$HOME/some work/sub\"").await;
        let bytes: Vec<u8> = (0..=255u8).cycle().take(70_000).collect();
        let (odd, back) = (l.home.join("odd.bin"), l.home.join("back.bin"));
        std::fs::write(&odd, &bytes).expect("write");
        let (odd, back_s) = (
            odd.to_str().expect("path"),
            back.to_str().expect("path").to_owned(),
        );
        let name = "sub/with 'odd' name $x.bin";
        let put = l.json(&["host", "put", &inside, "box", odd, name]).await;
        assert_eq!(put["path"], format!("{dir}/{name}"), "{put}");
        l.ok(&["host", "get", &inside, "box", name, &back_s]).await;
        assert_eq!(std::fs::read(&back).expect("back"), bytes);
        for bad in [
            &["get", &inside, "box", "../.director/bin/director.exe", "-"][..],
            &["put", &inside, "box", odd, "../x"],
            &["put", &inside, "box", odd, "..\\x"],
            &["put", &inside, "box", odd, "new.txt:hidden"],
            &["mv", &inside, "box", name, "..\\x"],
            &["rm", &inside, "box", "../some work"],
        ] {
            let mut a = vec!["host"];
            a.extend(bad);
            let (ok, _, err) = l.run(&a).await;
            assert!(!ok && err.contains("outside the project"), "{bad:?}: {err}");
        }
        l.ok(&["host", "mv", &inside, "box", name, "sub/b.bin"])
            .await;
        l.shell(
            "cd \"$HOME/some work\" && git init -q && echo hello > new.txt && \
             git add sub && git -c user.name=t -c user.email=t@example.invalid commit -qm one",
        )
        .await;
        let ls = l.json(&["host", "ls", "--git", &inside, "box", "."]).await;
        let of = |n: &str| {
            let all = ls.as_array().expect("files");
            all.iter().find(|f| f["name"] == n).cloned()
        };
        assert_eq!(of("new.txt").expect("new")["git"], "untracked", "{ls}");
        assert_eq!(of("sub").expect("sub")["kind"], "dir", "{ls}");
        let found = l
            .json(&["host", "find", &inside, "--text", "box", "HELLO"])
            .await;
        assert_eq!(found[0]["path"], "new.txt", "{found}");
        l.ok(&["host", "rm", "--recursive", &inside, "box", "sub"])
            .await;

        // Arguments arrive as they are, also at a program of Windows: what
        // begins with a slash is no path to translate.
        let odd = "/a 'b' $c \"d\" %PATH% & e";
        let out = l
            .ok(&[
                "host",
                "shell",
                "box",
                "--dir",
                &dir,
                "--",
                "sh",
                "-c",
                "pwd -W; printf '[%s]' \"$1\"",
                "sh",
                odd,
            ])
            .await;
        assert!(
            out.contains(&dir) && out.contains(&format!("[{odd}]")),
            "{out}"
        );
        let out = l
            .ok(&[
                "host",
                "shell",
                "box",
                "--",
                "powershell.exe",
                "-NoProfile",
                "-Command",
                "Write-Output",
                "/review",
            ])
            .await;
        assert_eq!(out.trim(), "/review");
        let (ok, _, _) = l
            .run(&["host", "shell", "box", "--", "sh", "-c", "exit 3"])
            .await;
        assert!(!ok, "that it failed is passed on");
        let long = "x".repeat(9000);
        let (ok, _, err) = l.run(&["host", "shell", "box", "--", "echo", &long]).await;
        assert!(!ok && err.contains("longer than"), "{err}");

        let load = l.json(&["host", "load", "box"]).await;
        let c = &load["computer"];
        assert!(
            c["memory_total"].as_u64() > c["memory_used"].as_u64()
                && c["memory_used"].as_u64() > Some(0),
            "{load}"
        );
        l.shell("rm -rf \"$HOME/some work\"").await;
        a_terminal_is_measured(l).await;
    }

    /// What a terminal's programs use there is known here, by its mark.
    async fn a_terminal_is_measured(l: &Laptop) {
        let mark = "beef01";
        let mut c = tokio::process::Command::new(director());
        c.args(["host", "shell", "box", "--", "sh", "-c"])
            // It ends with its mark, and by itself when this test fails.
            .arg(format!(
                "while [ -e \"$HOME/.director/terminals/{mark}\" ] && [ $SECONDS -lt 60 ]; do :; done"
            ))
            .current_dir(&l.repo)
            .env("DIRECTOR_HOME", &l.home)
            .envs(l.env.iter().map(|(k, v)| (k, v)))
            .env("DIRECTOR_TERMINAL", mark)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut busy = c.spawn().expect("shell");
        let mut seen = Value::Null;
        for _ in 0..20 {
            seen = l.json(&["host", "load", "box"]).await;
            if seen["terminals"][mark]["cpu"].as_f64() > Some(0.0) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        l.shell(&format!("rm -f \"$HOME/.director/terminals/{mark}\""))
            .await;
        let ended = tokio::time::timeout(Duration::from_secs(20), busy.wait()).await;
        assert!(ended.is_ok(), "the terminal did not end");
        let u = &seen["terminals"][mark];
        assert!(u["cpu"].as_f64() > Some(0.0), "{seen}");
        assert!(u["memory"].as_u64() > Some(0), "{seen}");
    }

    /// The project's runtime there takes a job, is replaced while it runs,
    /// and ends when it is told to.
    async fn a_runtime(l: &mut Laptop) {
        let relay_dir = l.home.join("relay");
        let (r, admin) = director_cloud::Relay::open(&relay_dir).expect("relay");
        let admin = admin.expect("admin");
        let at = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let url = format!("http://{}", at.local_addr().expect("addr"));
        tokio::spawn(director_cloud::relay::serve(r, at));

        shared(l, &url, &admin).await;
        // The machine keeps a project's files, so each run has its own folder.
        let dir = format!("director-test-{}", std::process::id());
        let to = format!("--dir={dir}");
        let deploy = [
            "host",
            "deploy",
            "box",
            &to,
            "--env",
            "DIRECTOR_TEST_SECRET",
            "--allow-check=type notes.md",
            "--poll-seconds=1",
            "--max-jobs-per-day=3",
        ];
        let d = l.json(&deploy).await;
        assert_eq!(d["runtime"]["running"], true, "{d}");
        let kept = l
            .shell(
                "for e in \"$HOME\"/.director/runtimes/*/env; do . \"$e\"; done; \
                 printf '<%s>' \"$DIRECTOR_TEST_SECRET\"",
            )
            .await;
        assert_eq!(kept, "</it's $HOME `id` \"x\">");
        let ports = l.json(&["ports", "--host", "box"]).await;
        let port = url.rsplit(':').next().expect("port").to_owned();
        let port: u64 = port.parse().expect("port");
        assert!(
            ports
                .as_array()
                .expect("ports")
                .iter()
                .any(|p| p["port"] == port),
            "{ports}"
        );

        let q = l
            .json(&[
                "cloud", "queue", "--task", "Anything", "--check", "del /s x",
            ])
            .await;
        let job = q["id"].as_str().expect("id").to_owned();
        let mut done = Value::Null;
        for _ in 0..120 {
            done = l.json(&["cloud", "job", &job]).await;
            if done["result"]["state"].is_string() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        assert_eq!(done["result"]["state"], "REFUSED", "{done}");
        assert_eq!(done["result"]["holder"], "box", "{done}");

        // Another version of the program takes the place of one that runs.
        let mut other = std::fs::read(director()).expect("program");
        other.extend(b"another");
        let path = l.home.join("other.exe");
        std::fs::write(&path, other).expect("write");
        let path = path.to_str().expect("path").to_owned();
        let v = l.json(&["host", "install", "box", "--binary", &path]).await;
        assert_eq!(v["installed"], true, "{v}");
        let again = l.json(&deploy).await;
        assert_eq!(again["runtime"]["running"], true, "{again}");

        l.ok(&["host", "stop", "box"]).await;
        let s = l.json(&["host", "status", "box"]).await;
        assert_eq!(s["runtime"]["running"], false, "{s}");
        let u = l.json(&["host", "undeploy", "box"]).await;
        assert_eq!(u["token_revoked"], true, "{u}");
        let left = l.json(&["host", "ls", "box", ".director/runtimes"]).await;
        assert_eq!(left, json!([]), "nothing is left of it");

        // Its files are, and no other project is put on top of them.
        let mut other = Laptop {
            home: l.home.join("second"),
            repo: l.home.join("second app"),
            env: l.env.clone(),
        };
        for d in [&other.home, &other.repo] {
            std::fs::create_dir_all(d).expect("second");
        }
        std::fs::copy(l.home.join("hosts.json"), other.home.join("hosts.json")).expect("hosts");
        shared(&mut other, &url, &admin).await;
        let (ok, _, err) = other.run(&deploy).await;
        assert!(!ok && err.contains("holds another project"), "{err}");
        other.ok(&["host", "undeploy", "box"]).await;
        let notes = l
            .shell(&format!(
                "cat \"$HOME/{dir}/notes.md\" && rm -rf \"$HOME/{dir}\""
            ))
            .await;
        assert_eq!(notes, "# Notes\n");
    }

    /// A project of one file, with its versions on the relay.
    async fn shared(l: &mut Laptop, url: &str, admin: &str) {
        std::fs::write(l.repo.join("notes.md"), "# Notes\n").expect("write");
        l.ok(&["versions", "init"]).await;
        let project = std::fs::read_dir(l.home.join("projects"))
            .expect("projects")
            .flatten()
            .next()
            .expect("a project")
            .path();
        let id = std::fs::read(project.join("vcs").join("project.json")).expect("project.json");
        let id: Value = serde_json::from_slice(&id).expect("json");
        let id = id["project_id"].as_str().expect("id").to_owned();
        let token = director_cloud::relay::add_device_remote(url, admin, "laptop", &id)
            .await
            .expect("token");
        for (k, v) in [
            ("DIRECTOR_RELAY_ADMIN", admin),
            ("DIRECTOR_RELAY_TOKEN", &token),
            ("DIRECTOR_TEST_SECRET", "/it's $HOME `id` \"x\""),
        ] {
            l.env.push((k.into(), v.into()));
        }
        l.ok(&["cloud", "connect", "--device", "laptop", "relay", url])
            .await;
        l.ok(&["cloud", "push"]).await;
    }

    /// The Orchestrator's worker runs there; its model is called from here.
    async fn a_worker(l: &Laptop) {
        async fn answer(axum::Json(req): axum::Json<Value>) -> axum::Json<Value> {
            let ran = req["messages"]
                .as_array()
                .is_some_and(|m| m.iter().any(|m| m["role"] == "tool"));
            let message = if ran {
                json!({"role": "assistant", "content": "far.txt is written."})
            } else {
                json!({"role": "assistant", "content": null, "tool_calls": [{
                    "id": "call_1", "type": "function",
                    "function": {"name": "run_command",
                        "arguments": "{\"command\":\"echo %USERPROFILE%> far.txt\"}"}}]})
            };
            axum::Json(json!({
                "choices": [{"message": message,
                    "finish_reason": if ran { "stop" } else { "tool_calls" }}],
                "usage": {"prompt_tokens": 40, "completion_tokens": 8}
            }))
        }
        let at = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let url = format!("http://{}/v1", at.local_addr().expect("addr"));
        let app = axum::Router::new().route("/v1/chat/completions", axum::routing::post(answer));
        tokio::spawn(async move { axum::serve(at, app).await.expect("model") });

        l.ok(&[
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
        l.ok(&[
            "orchestrate",
            "plan",
            "--title",
            "far",
            "--objective",
            "Write far.txt",
            "--check",
            "sort far.txt",
        ])
        .await;
        let report = l.json(&["orchestrate", "run"]).await;
        let st = l.json(&["orchestrate", "status"]).await;
        assert_eq!(st["items"][0]["status"], "integrated", "{report} {st}");
        assert_eq!(st["workers"][0]["machine"], "box", "{st}");
        let far = std::fs::read_to_string(l.repo.join("far.txt")).expect("far.txt");
        let p = l.json(&["host", "probe", "box"]).await;
        assert_eq!(
            far.trim().replace('\\', "/").to_lowercase(),
            p["home"].as_str().expect("home").to_lowercase(),
        );
        let (ok, out, _) = l
            .run(&["host", "ls", "box", ".director/workers", "--json"])
            .await;
        assert!(!ok || out.trim() == "[]", "nothing stays there: {out}");
    }
}
