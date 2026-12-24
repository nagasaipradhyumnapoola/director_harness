//! `director dictation` with a stand-in for the places it fetches from, and
//! for whisper.cpp: what was fetched is kept only when it is the file that
//! was meant, and what was said comes back as text, through the API as well.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use axum::Router;
use axum::routing::get;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

fn director_bin() -> PathBuf {
    std::env::var_os("DIRECTOR_TEST_BIN")
        .map_or_else(|| env!("CARGO_BIN_EXE_director").into(), PathBuf::from)
}

fn sum(b: &[u8]) -> String {
    Sha256::digest(b)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// A folder in an archive with a file called whisper-cli in it.
fn archive(tmp: &Path) -> Vec<u8> {
    let dir = tmp.join("Release");
    std::fs::create_dir_all(&dir).expect("dir");
    let name = format!("whisper-cli{}", std::env::consts::EXE_SUFFIX);
    std::fs::write(dir.join(name), "not run").expect("write");
    let tar = if cfg!(windows) {
        let root = std::env::var_os("SystemRoot").expect("SystemRoot");
        Path::new(&root).join("System32").join("tar.exe")
    } else {
        "tar".into()
    };
    let ok = std::process::Command::new(tar)
        .current_dir(tmp)
        .args(["-cf", "a.tar", "Release"])
        .status()
        .expect("tar");
    assert!(ok.success());
    std::fs::read(tmp.join("a.tar")).expect("read")
}

/// Serves the program, a model `tiny` and a model `small` that is not what
/// the list says.
async fn serve(program: Vec<u8>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let of = |file: &str, b: &[u8]| json!({"url": format!("{base}/{file}"), "sha256": sum(b), "size": b.len()});
    let list = json!({
        "program": of("program", &program),
        "models": {"tiny": of("model", b"a model"), "small": of("model", b"another")},
    });
    let app = Router::new()
        .route("/list", get(move || async move { axum::Json(list) }))
        .route("/program", get(move || async move { program }))
        .route("/model", get(|| async { "a model" }));
    tokio::spawn(async move { axum::serve(listener, app).await });
    format!("{base}/list")
}

/// Stands in for whisper-cli: writes what it "heard" where it is told to.
fn whisper(dir: &Path) -> PathBuf {
    if cfg!(windows) {
        let p = dir.join("hear.cmd");
        let text = "@echo off\r\n:next\r\nif \"%~1\"==\"\" exit /b 1\r\n\
             if \"%~1\"==\"-of\" goto found\r\nshift\r\ngoto next\r\n:found\r\n\
             >\"%~2.txt\" echo  Fix the price.\r\n>>\"%~2.txt\" echo [BLANK_AUDIO]\r\n";
        std::fs::write(&p, text).expect("write");
        return p;
    }
    let p = dir.join("hear");
    let text = "#!/bin/sh\nwhile [ \"$1\" != -of ]; do shift || exit 1; done\n\
         printf ' Fix the price.\\n[BLANK_AUDIO]\\n' > \"$2.txt\"\n";
    std::fs::write(&p, text).expect("write");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("mode");
    }
    p
}

fn command(home: &Path, source: &str) -> std::process::Command {
    let mut c = std::process::Command::new(director_bin());
    // Without a whisper-cli of the user's.
    let path = std::env::var_os("SystemRoot").map_or_else(
        || "/usr/bin:/bin".into(),
        |r| Path::new(&r).join("System32").into_os_string(),
    );
    c.env("DIRECTOR_HOME", home)
        .env("PATH", path)
        .env("DIRECTOR_DICTATION_SOURCE", source)
        .env_remove("DIRECTOR_WHISPER");
    c
}

fn run(c: &mut std::process::Command, args: &[&str]) -> Result<Value, String> {
    let o = c
        .args(["dictation", "--json"])
        .args(args)
        .output()
        .expect("director");
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr).into_owned());
    }
    Ok(serde_json::from_slice(&o.stdout).expect("json"))
}

#[tokio::test(flavor = "multi_thread")]
async fn fetches_only_what_was_meant_and_writes_down_what_is_said() {
    let t = tempfile::tempdir().expect("tmp");
    let home = t.path().join("home");
    let source = serve(archive(t.path())).await;
    let dictation = |args: &[&str]| run(&mut command(&home, &source), args);

    let v = dictation(&[]).expect("status");
    assert_eq!((&v["ready"], &v["install"]), (&json!(false), &Value::Null));
    let e = dictation(&["hear", "no.wav"]).expect_err("not set up");
    assert!(e.contains("director dictation get"), "{e}");

    // A model that is not the one that was meant is not kept.
    let e = dictation(&["get", "small"]).expect_err("another file");
    assert!(e.contains("it was not kept"), "{e}");
    let models = home.join("dictation").join("models");
    assert_eq!(std::fs::read_dir(&models).expect("dir").count(), 0);

    let v = dictation(&["get", "tiny"]).expect("get");
    assert_eq!((&v["ready"], &v["model"]), (&json!(true), &json!("tiny")));
    let program = v["program"].as_str().expect("program");
    assert!(program.contains("whisper-cli"), "{program}");
    assert_eq!(v["getting"], Value::Null);
    dictation(&["set", "--model", "large"]).expect_err("not there");
    dictation(&["set", "--language", "English"]).expect_err("no code");
    let v = dictation(&["set", "--language", "es", "--words", "Dagre, Tauri"]).expect("set");
    assert_eq!(v["words"], "Dagre, Tauri");

    let wav = t.path().join("said.wav");
    std::fs::write(&wav, b"RIFF\0\0\0\0WAVEfmt ").expect("write");
    let hear = whisper(t.path());
    let mut c = command(&home, &source);
    c.env("DIRECTOR_WHISPER", &hear);
    let v = run(&mut c, &["hear", wav.to_str().expect("utf-8")]).expect("hear");
    assert_eq!(v["text"], "Fix the price.");
    std::fs::write(&wav, "something else entirely").expect("write");
    let e = dictation(&["hear", wav.to_str().expect("utf-8")]).expect_err("no sound");
    assert!(e.contains("not a WAV file"), "{e}");

    // The same through the API.
    let mut server = tokio::process::Command::from({
        let mut c = command(&home, &source);
        c.env("DIRECTOR_WHISPER", &hear)
            .args(["serve", "--port", "0"])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        c
    })
    .kill_on_drop(true)
    .spawn()
    .expect("serve");
    let file = home.join("server").join("server.json");
    let mut base = String::new();
    for _ in 0..200 {
        if let Some(v) = std::fs::read(&file)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        {
            base = format!("http://127.0.0.1:{}/api/v1/dictation", v["port"]);
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let token = std::fs::read_to_string(home.join("server").join("token")).expect("token");
    let http = reqwest::Client::new();
    let post = |path: &str| http.post(format!("{base}{path}")).bearer_auth(token.trim());
    let r = post("/hear")
        .body(&b"RIFF\0\0\0\0WAVEfmt "[..])
        .send()
        .await
        .expect("send");
    assert_eq!(r.status(), 200);
    assert_eq!(
        r.json::<Value>().await.expect("json")["text"],
        "Fix the price."
    );
    let r = post("/hear").body("no sound").send().await.expect("send");
    assert_eq!(r.status(), 422);
    let r = post("/settings")
        .json(&json!({"language": "auto", "words": "--model"}))
        .send()
        .await
        .expect("send");
    assert_eq!(r.json::<Value>().await.expect("json")["words"], "--model");
    // What it fetches in the background says why it failed.
    let r = post("/get").json(&json!({"model": "small"})).send().await;
    assert_eq!(r.expect("send").status(), 200);
    let mut failed = Value::Null;
    for _ in 0..200 {
        let r = http.get(&base).bearer_auth(token.trim()).send().await;
        failed = r.expect("send").json::<Value>().await.expect("json")["failed"].clone();
        if !failed.is_null() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(failed.to_string().contains("it was not kept"), "{failed}");
    server.kill().await.expect("stop");
}
