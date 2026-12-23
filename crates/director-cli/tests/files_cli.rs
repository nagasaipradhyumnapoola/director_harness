//! O-G01 on this computer: `director ports` lists a port that listens.

use std::process::{Command, Stdio};

/// The program under test. `DIRECTOR_TEST_BIN` names it when the tests were
/// built on another system than they run on.
fn program() -> std::path::PathBuf {
    std::env::var_os("DIRECTOR_TEST_BIN")
        .map_or_else(|| env!("CARGO_BIN_EXE_director").into(), Into::into)
}

#[test]
fn ports_here_lists_one_that_listens() {
    let tmp = tempfile::tempdir().expect("tmp");
    let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = l.local_addr().expect("addr").port();
    let out = Command::new(program())
        .args(["ports", "--json"])
        .current_dir(tmp.path())
        .env("DIRECTOR_HOME", tmp.path().join("home"))
        .stdin(Stdio::null())
        .output()
        .expect("director");
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "{text} {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_str(&text).expect("json");
    assert!(
        v.as_array()
            .expect("ports")
            .iter()
            .any(|p| p["port"] == port),
        "{port} in {v}"
    );
    // Forwarding needs a machine.
    let out = Command::new(program())
        .args(["ports", "forward", "80"])
        .current_dir(tmp.path())
        .env("DIRECTOR_HOME", tmp.path().join("home"))
        .stdin(Stdio::null())
        .output()
        .expect("director");
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--host"));
}
