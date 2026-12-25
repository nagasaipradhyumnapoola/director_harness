//! What `ssh` asks is asked in the app (row O-I02, ADR-087).
//!
//! On Linux and macOS with an SSH server of this user, whose host key
//! nobody knows yet, and a key that has a passphrase. It needs `sshd`; CI's
//! machines have it. On Windows with Windows' own `ssh` and the server
//! that `DIRECTOR_TEST_SSH` (`user@host`), `DIRECTOR_TEST_SSH_PORT` and
//! `DIRECTOR_TEST_SSH_KEY` name, the key having the passphrase below.
//! `DIRECTOR_TEST_SSH_KNOWN`, a file with its host key, keeps the test out
//! of the user's own; without it the test expects to be asked about the key.

use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use serde_json::{Value, json};

const PASSPHRASE: &str = "open sesame";

/// The app.
#[derive(Clone)]
struct App {
    base: String,
    token: String,
}

impl App {
    /// The one whose server was just started with this home.
    async fn of(home: &Path) -> Self {
        let dir = home.join("server");
        for _ in 0..200 {
            if let Ok(b) = std::fs::read(dir.join("server.json")) {
                let info: Value = serde_json::from_slice(&b).expect("json");
                return Self {
                    base: format!("http://127.0.0.1:{}/api/v1", info["port"]),
                    token: std::fs::read_to_string(dir.join("token"))
                        .expect("token")
                        .trim()
                        .to_owned(),
                };
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("the server did not start");
    }

    async fn call(&self, method: &str, path: &str, body: Value) -> (u16, String) {
        let r = reqwest::Client::new()
            .request(method.parse().expect("method"), self.base.clone() + path)
            .bearer_auth(&self.token)
            .json(&body)
            .send()
            .await
            .expect("answer");
        (r.status().as_u16(), r.text().await.expect("text"))
    }

    async fn asks(&self) -> Vec<Value> {
        let (_, v) = self.call("GET", "/ssh", json!(null)).await;
        let v: Value = serde_json::from_str(&v).expect("json");
        v["asks"].as_array().expect("asks").clone()
    }

    async fn asked(&self) -> Value {
        for _ in 0..200 {
            if let Some(a) = self.asks().await.first() {
                return a.clone();
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("ssh asked nothing");
    }

    async fn answer(&self, ask: &Value, answer: Value) {
        let b = json!({ "id": ask["id"], "answer": answer });
        let (code, why) = self.call("POST", "/ssh/answer", b).await;
        assert_eq!(code, 200, "{why}");
    }

    fn sign_in(&self) -> tokio::task::JoinHandle<(u16, String)> {
        let a = self.clone();
        tokio::spawn(async move { a.call("POST", "/hosts/box/sign-in", json!({})).await })
    }
}

#[cfg(unix)]
mod unix {
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::PathBuf;
    use std::process::Command;

    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _};

    use super::*;

    struct Setup {
        dir: tempfile::TempDir,
        ssh: PathBuf,
        port: u16,
    }

    impl Setup {
        fn at(&self, n: &str) -> PathBuf {
            self.dir.path().join(n)
        }

        fn director(&self, args: &[&str]) -> tokio::process::Command {
            let bin = std::env::var_os("DIRECTOR_TEST_BIN")
                .unwrap_or_else(|| env!("CARGO_BIN_EXE_director").into());
            let mut c = tokio::process::Command::new(bin);
            c.args(args)
                .current_dir(self.dir.path())
                .env("DIRECTOR_HOME", self.at("home"))
                .env("HOME", self.at("user"))
                .env("DIRECTOR_SSH", &self.ssh)
                .env_remove("SSH_AUTH_SOCK")
                .stdin(Stdio::null())
                .kill_on_drop(true);
            c
        }

        async fn ok(&self, args: &[&str]) -> String {
            let o = self.director(args).output().await.expect("start");
            let err = String::from_utf8_lossy(&o.stderr);
            assert!(o.status.success(), "{args:?}: {err}");
            String::from_utf8_lossy(&o.stdout).into_owned()
        }

        async fn signed_in(&self) -> Value {
            let v = self.ok(&["host", "--json", "list"]).await;
            serde_json::from_str::<Value>(&v).expect("json")["signed_in"].clone()
        }

        fn keygen(&self, name: &str, passphrase: &str) {
            let o = Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", passphrase, "-f"])
                .arg(self.at(name))
                .output()
                .expect("ssh-keygen");
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        }

        /// The server, which lets in whoever has the key `key`.
        async fn sshd(&self, program: &Path, host_key: &str) -> tokio::process::Child {
            let config = format!(
                "Port {}\nListenAddress 127.0.0.1\nHostKey {}\nAuthorizedKeysFile {}\n\
             PasswordAuthentication no\nKbdInteractiveAuthentication no\nStrictModes no\n\
             PidFile none\n",
                self.port,
                self.at(host_key).display(),
                self.at("key.pub").display()
            );
            std::fs::write(self.at("sshd_config"), config).expect("config");
            let log = std::fs::File::create(self.at("sshd.log")).expect("log");
            let child = tokio::process::Command::new(program)
                .args(["-D", "-e", "-f"])
                .arg(self.at("sshd_config"))
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(log)
                .kill_on_drop(true)
                .spawn()
                .expect("sshd");
            for _ in 0..100 {
                if tokio::net::TcpStream::connect(("127.0.0.1", self.port))
                    .await
                    .is_ok()
                {
                    return child;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            panic!(
                "sshd: {}",
                std::fs::read_to_string(self.at("sshd.log")).unwrap_or_default()
            );
        }
    }

    fn free_port() -> u16 {
        let l = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        l.local_addr().expect("addr").port()
    }

    /// Something that listens on the machine and says who it is.
    async fn a_page() -> u16 {
        let l = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .expect("bind");
        let port = l.local_addr().expect("addr").port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                tokio::spawn(async move {
                    let mut line = [0u8; 5];
                    if s.read_exact(&mut line).await.is_ok() {
                        let _ = s.write_all(b"the page heard ").await;
                        let _ = s.write_all(&line).await;
                    }
                });
            }
        });
        port
    }

    async fn say_hello(s: &mut tokio::net::TcpStream) -> String {
        s.write_all(b"hello").await.expect("write");
        let mut said = String::new();
        let read = s.read_to_string(&mut said);
        let read = tokio::time::timeout(Duration::from_secs(20), read).await;
        read.expect("it said nothing").expect("read");
        said
    }

    fn sshd_program() -> Option<PathBuf> {
        ["/usr/sbin/sshd", "/usr/local/sbin/sshd", "/usr/bin/sshd"]
            .map(PathBuf::from)
            .into_iter()
            .find(|p| p.exists())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_sign_in_asks_in_the_app_and_later_connections_do_not() {
        let Some(sshd) = sshd_program() else {
            eprintln!("sshd not found; skipped");
            return;
        };
        let dir = tempfile::tempdir().expect("tmp");
        // The user's own `known_hosts` and settings stay out of it.
        let ssh = dir.path().join("ssh");
        let known = dir.path().join("known");
        std::fs::write(
            &ssh,
            format!(
                "#!/bin/sh\nexec ssh -F /dev/null -oUserKnownHostsFile='{}' \
             -oGlobalKnownHostsFile=/dev/null \"$@\"\n",
                known.display()
            ),
        )
        .expect("ssh");
        std::fs::set_permissions(&ssh, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        let s = Setup {
            dir,
            ssh,
            port: free_port(),
        };
        std::fs::create_dir_all(s.at("user")).expect("dir");
        s.keygen("key", PASSPHRASE);
        s.keygen("machine", "");
        s.keygen("other", "");
        let mut server = s.sshd(&sshd, "machine").await;

        let me = Command::new("id").arg("-un").output().expect("id").stdout;
        let me = format!("{}@127.0.0.1", String::from_utf8_lossy(&me).trim());
        let (port, key) = (s.port.to_string(), s.at("key").display().to_string());
        s.ok(&[
            "host",
            "add",
            "box",
            "ssh",
            &me,
            "--port",
            &port,
            "--identity",
            &key,
        ])
        .await;

        let mut serve = s
            .director(&["serve", "--port", "0"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("serve");
        let app = App::of(&s.at("home")).await;

        // A check asks nothing, and says what to do.
        let (code, why) = app.call("POST", "/hosts/box/probe", json!({})).await;
        assert!(code == 422 && why.contains("fingerprint"), "{why}");
        assert!(why.contains("director host sign-in box"), "{why}");
        assert!(app.asks().await.is_empty());

        // An unknown machine is not trusted by itself.
        let job = app.sign_in();
        let a = app.asked().await;
        assert_eq!(
            (&a["question"], &a["host"]),
            (&json!("trust"), &json!("box"))
        );
        let print = Command::new("ssh-keygen")
            .arg("-lf")
            .arg(s.at("machine.pub"))
            .output()
            .expect("ssh-keygen")
            .stdout;
        let print = String::from_utf8_lossy(&print).into_owned();
        let print = print.split(' ').nth(1).expect("fingerprint");
        assert!(a["prompt"].as_str().expect("prompt").contains(print), "{a}");
        app.answer(&a, json!(null)).await;
        let (code, why) = job.await.expect("sign-in");
        assert!(code == 400 && why.contains("cancelled"), "{why}");
        assert!(app.asks().await.is_empty());
        assert_eq!(s.signed_in().await, json!([]));

        // Trusted, and then the passphrase, wrong at first.
        let job = app.sign_in();
        app.answer(&app.asked().await, json!("yes")).await;
        let a = app.asked().await;
        assert_eq!(
            (&a["question"], &a["again"]),
            (&json!("password"), &json!(false))
        );
        assert!(a["prompt"].as_str().expect("prompt").contains("key"), "{a}");
        // Nobody but what the server started may ask for it.
        let b = json!({ "token": "x", "host": "box", "run": "1", "question": "password",
        "prompt": a["prompt"], "quietly": true });
        assert_eq!(app.call("POST", "/ssh/ask", b).await.0, 403);
        app.answer(&a, json!("open pepper")).await;
        let a = app.asked().await;
        assert_eq!(a["again"], json!(true), "{a}");
        app.answer(&a, json!(PASSPHRASE)).await;
        let (code, found) = job.await.expect("sign-in");
        assert_eq!(code, 200, "{found}");
        assert!(found.contains("\"os\""), "{found}");
        assert_eq!(s.signed_in().await, json!(["box"]));

        // Whoever could open the connection would be signed in.
        let sockets = s.at("home").join("ssh");
        let mode = |p: &Path| std::fs::metadata(p).expect("socket").permissions().mode() & 0o777;
        assert_eq!(mode(&sockets), 0o700);
        let socket = std::fs::read_dir(&sockets).expect("dir").next();
        assert_eq!(mode(&socket.expect("one").expect("one").path()), 0o600);

        // From then on nothing is asked, in the app and in a terminal.
        let (code, why) = app.call("POST", "/hosts/box/probe", json!({})).await;
        assert_eq!(code, 200, "{why}");
        let said = s.ok(&["host", "shell", "box", "--", "echo", "there"]).await;
        assert_eq!(said.trim(), "there");

        // A port of the machine, as long as the command that wants it runs.
        let page = a_page().await;
        let local = free_port();
        let mut forward = s
            .director(&["host", "forward", "box", &page.to_string(), "--local"])
            .arg(local.to_string())
            .stdout(Stdio::null())
            .spawn()
            .expect("forward");
        let mut c = None;
        for _ in 0..200 {
            c = tokio::net::TcpStream::connect(("127.0.0.1", local))
                .await
                .ok();
            if c.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let said = say_hello(&mut c.expect("the port")).await;
        assert_eq!(said, "the page heard hello");
        forward.kill().await.expect("kill");
        let gone = tokio::net::TcpStream::connect(("127.0.0.1", local)).await;
        assert!(gone.is_err(), "the port stayed open");

        // And the way of the built-in browser.
        let mut proxy = s
            .director(&["host", "proxy", "box"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("proxy");
        let out = proxy.stdout.take().expect("out");
        let mut line = String::new();
        tokio::io::BufReader::new(out)
            .read_line(&mut line)
            .await
            .expect("line");
        let v: Value = serde_json::from_str(&line).expect("json");
        let at = u16::try_from(v["port"].as_u64().expect("port")).expect("port");
        let mut c = tokio::net::TcpStream::connect(("127.0.0.1", at))
            .await
            .expect("proxy");
        c.write_all(&[5, 1, 0, 5, 1, 0, 3, 9]).await.expect("write");
        c.write_all(b"localhost").await.expect("write");
        c.write_u16(page).await.expect("write");
        let mut ok = [0u8; 12];
        c.read_exact(&mut ok).await.expect("read");
        assert_eq!(ok[..4], [5, 0, 5, 0]);
        // The name may stand for ::1 first, where nothing listens; ssh tries on.
        assert_eq!(say_hello(&mut c).await, "the page heard hello");
        drop(proxy.stdin.take());
        let end = tokio::time::timeout(Duration::from_secs(20), proxy.wait()).await;
        assert!(end.expect("it goes on").expect("wait").success());

        // Signed out, it asks again. A machine with another key is refused.
        let (code, why) = app.call("POST", "/hosts/box/sign-out", json!({})).await;
        assert_eq!(code, 200, "{why}");
        assert_eq!(s.signed_in().await, json!([]));
        let (code, why) = app.call("POST", "/hosts/box/probe", json!({})).await;
        assert!(code == 422 && why.contains("sign-in box"), "{why}");
        server.kill().await.expect("kill");
        let mut other = s.sshd(&sshd, "other").await;
        let (code, why) = app.sign_in().await.expect("sign-in");
        assert!(code == 422 && why.contains("has changed"), "{why}");
        assert!(app.asks().await.is_empty());
        other.kill().await.expect("kill");

        // The connection ends with the app's server.
        let _server = s.sshd(&sshd, "machine").await;
        let job = app.sign_in();
        app.answer(&app.asked().await, json!(PASSPHRASE)).await;
        assert_eq!(job.await.expect("sign-in").0, 200);
        assert_eq!(s.signed_in().await, json!(["box"]));
        let pid = serve.id().expect("pid").to_string();
        let _ = Command::new("kill").arg(&pid).status();
        let end = tokio::time::timeout(Duration::from_secs(30), serve.wait()).await;
        end.expect("the server goes on").expect("wait");
        assert_eq!(s.signed_in().await, json!([]));
    }
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn windows_asks_once_and_the_app_remembers() {
    let var = |n: &str| std::env::var(n).ok().filter(|v| !v.is_empty());
    let (Some(target), Some(key)) = (var("DIRECTOR_TEST_SSH"), var("DIRECTOR_TEST_SSH_KEY")) else {
        eprintln!("no SSH server named; skipped");
        return;
    };
    let port = var("DIRECTOR_TEST_SSH_PORT").unwrap_or_else(|| "22".into());
    let dir = tempfile::tempdir().expect("tmp");
    let home = dir.path().join("home");
    let director = |args: &[&str]| {
        let bin = std::env::var_os("DIRECTOR_TEST_BIN")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_director").into());
        let mut c = tokio::process::Command::new(bin);
        c.args(args)
            .current_dir(dir.path())
            .env("DIRECTOR_HOME", &home)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        c
    };
    let mut add = vec!["host", "add", "box", "ssh", &target, "--port", &port];
    add.extend(["--identity", &key]);
    if var("DIRECTOR_TEST_SSH_WINDOWS").is_some() {
        add.push("--windows");
    }
    let o = director(&add).output().await.expect("add");
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let known = var("DIRECTOR_TEST_SSH_KNOWN");
    if let Some(k) = &known {
        let file = home.join("hosts.json");
        let b = std::fs::read(&file).expect("hosts");
        let mut v: Value = serde_json::from_slice(&b).expect("json");
        v["hosts"][0]["known_hosts"] = json!(k);
        std::fs::write(&file, v.to_string()).expect("hosts");
    }
    let mut serve = director(&["serve", "--port", "0"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("serve");
    let app = App::of(&home).await;
    let signed_in = async || {
        let (_, v) = app.call("GET", "/hosts", json!(null)).await;
        serde_json::from_str::<Value>(&v).expect("json")["signed_in"].clone()
    };

    let (code, why) = app.call("POST", "/hosts/box/probe", json!({})).await;
    assert!(
        code == 422 && why.contains("director host sign-in box"),
        "{why}"
    );
    assert!(app.asks().await.is_empty());

    let job = app.sign_in();
    let mut a = app.asked().await;
    if known.is_none() {
        assert_eq!(a["question"], "trust", "{a}");
        assert!(
            a["prompt"].as_str().expect("prompt").contains("SHA256:"),
            "{a}"
        );
        app.answer(&a, json!("yes")).await;
        a = app.asked().await;
    }
    assert_eq!(
        (&a["question"], &a["again"]),
        (&json!("password"), &json!(false))
    );
    app.answer(&a, json!("open pepper")).await;
    let a = app.asked().await;
    assert_eq!(a["again"], json!(true), "{a}");
    app.answer(&a, json!(PASSPHRASE)).await;
    let (code, found) = job.await.expect("sign-in");
    assert!(code == 200 && found.contains("\"os\""), "{found}");
    assert_eq!(signed_in().await, json!(["box"]));

    // Each connection is one of its own and is let in, without a question.
    for _ in 0..2 {
        let (code, why) = app.call("POST", "/hosts/box/probe", json!({})).await;
        assert_eq!(code, 200, "{why}");
    }
    // A command that this server did not start gets nothing.
    let o = director(&["host", "probe", "box"]).output().await;
    assert!(!o.expect("probe").status.success());
    // Nothing of it is on the disk.
    let mut dirs = vec![home.clone()];
    while let Some(d) = dirs.pop() {
        for e in std::fs::read_dir(d).expect("dir").flatten() {
            if e.path().is_dir() {
                dirs.push(e.path());
            } else if let Ok(b) = std::fs::read(e.path()) {
                let kept = b
                    .windows(PASSPHRASE.len())
                    .any(|w| w == PASSPHRASE.as_bytes());
                assert!(!kept, "{}", e.path().display());
            }
        }
    }

    let (code, why) = app.call("POST", "/hosts/box/sign-out", json!({})).await;
    assert_eq!(code, 200, "{why}");
    assert_eq!(signed_in().await, json!([]));
    let (code, _) = app.call("POST", "/hosts/box/probe", json!({})).await;
    assert_eq!(code, 422);
    assert!(app.asks().await.is_empty());
    let _ = serve.kill().await;
}
