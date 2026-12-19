//! O-G01 on this computer: `director ports` lists a port that listens.

use std::process::{Command, Stdio};

#[test]
fn ports_here_lists_one_that_listens() {
    let tmp = tempfile::tempdir().expect("tmp");
    let l = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = l.local_addr().expect("addr").port();
    let out = Command::new(env!("CARGO_BIN_EXE_director"))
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
    let out = Command::new(env!("CARGO_BIN_EXE_director"))
        .args(["ports", "forward", "80"])
        .current_dir(tmp.path())
        .env("DIRECTOR_HOME", tmp.path().join("home"))
        .stdin(Stdio::null())
        .output()
        .expect("director");
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("--host"));
}
