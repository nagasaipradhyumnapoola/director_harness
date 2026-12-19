//! O-I03: Director's API at login, apart from the desktop app, so terminals
//! and work go on after the app is closed. The entry goes to a folder of the
//! test's (`DIRECTOR_AUTOSTART_DIR`), never the user's own.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

struct Service {
    home: PathBuf,
    place: PathBuf,
}

impl Service {
    fn director(&self, args: &[&str]) -> (bool, String, String) {
        // Tests run on Linux from a copy, with the program beside them.
        let exe = std::env::var_os("DIRECTOR_TEST_BIN")
            .map_or_else(|| env!("CARGO_BIN_EXE_director").into(), PathBuf::from);
        let out = Command::new(exe)
            .args(args)
            .env("DIRECTOR_HOME", &self.home)
            .env("DIRECTOR_AUTOSTART_DIR", &self.place)
            .stdin(Stdio::null())
            .output();
        // Drop runs this too: a second panic there would abort the run.
        let Ok(out) = out else {
            return (false, String::new(), "director did not start".into());
        };
        (
            out.status.success(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
            String::from_utf8_lossy(&out.stderr).into_owned(),
        )
    }

    fn json(&self, args: &[&str]) -> Value {
        let mut a = args.to_vec();
        a.push("--json");
        let (ok, out, err) = self.director(&a);
        assert!(ok, "{args:?}: {out} {err}");
        serde_json::from_str(&out).unwrap_or_else(|e| panic!("{e}: {out}"))
    }

    fn record(&self) -> Option<Value> {
        let b = std::fs::read(self.home.join("server").join("server.json")).ok()?;
        serde_json::from_slice(&b).ok()
    }
}

/// A server left running by a failed test would outlive it.
impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.director(&["service", "uninstall"]);
    }
}

fn entry(place: &Path) -> PathBuf {
    place.join(if cfg!(windows) {
        "Director server.vbs"
    } else {
        "director-serve.desktop"
    })
}

#[test]
fn the_api_runs_at_login_apart_from_the_app() {
    let tmp = tempfile::tempdir().expect("tmp");
    let s = Service {
        home: tmp.path().join("home dir"),
        place: tmp.path().join("startup"),
    };
    let st = s.json(&["service", "status"]);
    assert_eq!(
        (st["installed"].as_bool(), st["running"].as_bool()),
        (Some(false), Some(false))
    );

    let st = s.json(&["service", "install"]);
    assert_eq!(st["installed"], true, "{st}");
    assert_eq!(st["running"], true, "{st}");
    let port = st["port"].as_u64().expect("port");
    let text = std::fs::read_to_string(entry(&s.place)).expect("entry");
    assert!(text.contains("serve --port 0"), "{text}");
    assert!(text.contains("home dir"), "it runs for this home: {text}");

    // It proves it holds the token for a nonce, without telling it; an
    // answer for one nonce is no answer for another.
    let token = std::fs::read_to_string(s.home.join("server").join("token")).expect("token");
    let n1 = "1".repeat(64);
    let a1 = http(port, &format!("/api/v1/health?nonce={n1}"));
    let a2 = http(port, &format!("/api/v1/health?nonce={}", "2".repeat(64)));
    let proof = |r: &str| r.split("\"proof\":\"").nth(1).map(|p| p[..64].to_owned());
    assert!(
        proof(&a1).is_some() && proof(&a1) != proof(&a2),
        "{a1} {a2}"
    );
    assert_eq!(
        proof(&http(port, &format!("/api/v1/health?nonce={n1}"))),
        proof(&a1)
    );
    assert!(!a1.contains(token.trim()), "{a1}");
    assert!(!http(port, "/api/v1/health").contains("proof"));

    // A second one for the same home is refused, and the record stays.
    let (ok, _, err) = s.director(&["serve", "--port", "0"]);
    assert!(!ok && err.contains("already runs"), "{err}");
    assert_eq!(s.record().expect("record")["port"], port);

    // Installing again keeps the one that runs.
    let pid = s.record().expect("record")["pid"].clone();
    let again = s.json(&["service", "install"]);
    assert_eq!(again["port"], port, "{again}");
    assert_eq!(s.record().expect("record")["pid"], pid);

    // A record whose server is gone, its port now someone else's, is not
    // taken for it.
    let mut fake = s.record().expect("record");
    let other = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    fake["port"] = other.local_addr().expect("addr").port().into();
    let real = std::fs::read(s.home.join("server").join("server.json")).expect("read");
    std::fs::write(
        s.home.join("server").join("server.json"),
        serde_json::to_vec(&fake).expect("json"),
    )
    .expect("write");
    let replay = a1.split_once("\r\n\r\n").expect("body").1.to_owned();
    std::thread::spawn(move || {
        use std::io::Write;
        for c in other.incoming().flatten() {
            let mut c = c;
            let _ = c.write_all(format!("HTTP/1.1 200 OK\r\n\r\n{replay}").as_bytes());
        }
    });
    let st = s.json(&["service", "status"]);
    assert_eq!(st["running"], false, "{st}");
    std::fs::write(s.home.join("server").join("server.json"), real).expect("restore");

    // Uninstalling stops it and removes the entry.
    let st = s.json(&["service", "uninstall"]);
    assert_eq!(
        (st["installed"].as_bool(), st["running"].as_bool()),
        (Some(false), Some(false))
    );
    assert!(!entry(&s.place).exists());
    assert!(s.record().is_none(), "its record goes with it");
}

/// A request without a client library: the health route needs no token.
fn http(port: u64, path: &str) -> String {
    use std::io::{Read, Write};
    let mut c = std::net::TcpStream::connect(("127.0.0.1", u16::try_from(port).expect("port")))
        .expect("connect");
    write!(
        c,
        "GET {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    )
    .expect("send");
    let mut s = String::new();
    c.read_to_string(&mut s).expect("read");
    s
}
