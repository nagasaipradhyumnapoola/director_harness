//! The helpers with a real window, and phones that are real emulators.
//!
//! These use the screen of the computer they run on, so they do nothing
//! unless told to. The workflow `other-apps` runs them on GitHub's machines:
//!
//! - `DIRECTOR_TEST_SCREEN=1`: opens a till of its own and uses it.
//! - `DIRECTOR_TEST_ANDROID=1`: uses the emulator that is on.
//! - `DIRECTOR_TEST_IPHONE=1`: starts a simulator of Xcode's.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use director_computer::phone::{self, Phones};
use director_computer::{App, Desktop, Do, Way, Window, pick};

fn wanted(switch: &str) -> bool {
    let on = std::env::var_os(switch).is_some();
    if !on {
        eprintln!("skipped: {switch} is not set");
    }
    on
}

/// Ends the till however the test ends.
struct Till(Child);

impl Drop for Till {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn open_till(tmp: &Path) -> Till {
    let source = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("till");
    let mut c = if cfg!(windows) {
        let mut c = Command::new("powershell.exe");
        c.args(["-NoProfile", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(source.join("till.ps1"));
        c
    } else if cfg!(target_os = "macos") {
        let program = tmp.join("till");
        let made = Command::new("swiftc")
            .arg(source.join("till.swift"))
            .arg("-o")
            .arg(&program)
            .status()
            .expect("swiftc");
        assert!(made.success());
        Command::new(program)
    } else {
        let mut c = Command::new("/usr/bin/python3");
        c.arg(source.join("till.py"));
        c
    };
    Till(c.stdin(Stdio::null()).spawn().expect("the till"))
}

/// The till once its window is there.
async fn find_till(d: &Desktop) -> (App, Window) {
    let until = Instant::now() + Duration::from_secs(60);
    loop {
        let all = d.apps().await.expect("apps");
        let its = |a: &&App| a.windows.iter().any(|w| w.title == "Shop till");
        if let Some(a) = all.iter().find(its) {
            let w = a.window(Some("Shop till")).expect("its window").clone();
            assert_eq!(pick(&all, &format!("pid:{}", a.pid)).expect("pid"), a);
            return (a.clone(), w);
        }
        assert!(Instant::now() < until, "no till: {all:#?}");
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// The name the reading gave to the line with this in it, or to what that
/// line is in: a row of a list has the name, and its texts are below it.
fn named(lines: &[String], what: &str) -> String {
    let at = lines
        .iter()
        .position(|l| l.contains(what))
        .unwrap_or_else(|| panic!("no {what} in {lines:#?}"));
    let l = lines[..=at].iter().rev().find(|l| l.contains(" [e"));
    let (_, name) = l.expect("a name").rsplit_once('[').expect("a name");
    name.split([']', ' ', ','])
        .next()
        .expect("a name")
        .to_owned()
}

fn act(name: &str, what: &str, text: Option<&str>) -> Do {
    let v = serde_json::json!({"do": "act", "name": name, "what": what, "text": text});
    serde_json::from_value(v).expect("an action")
}

async fn until_it_says(d: &Desktop, a: &App, w: &Window, what: &str) {
    let mut last = Vec::new();
    for _ in 0..25 {
        last = d.read(a, w, &Way::default()).await.expect("read");
        if last.iter().any(|l| l.contains(what)) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    panic!("never {what}: {last:#?}");
}

#[tokio::test]
async fn a_real_window_is_read_and_used() {
    if !wanted("DIRECTOR_TEST_SCREEN") {
        return;
    }
    let tmp = tempfile::tempdir().expect("tmp");
    let d = Desktop::new(&tmp.path().join("helper"));
    let able = d.check().await.expect("it works here");
    println!("{able}");
    let till = open_till(tmp.path());
    let (a, w) = find_till(&d).await;

    // By name, whether it is in front or not.
    let lines = d.read(&a, &w, &Way::default()).await.expect("read");
    println!("{}", lines.join("\n"));
    assert!(lines.iter().any(|l| l.contains("Total 0")), "{lines:#?}");
    let (price, add) = (named(&lines, "\"Price\""), named(&lines, "\"Add\""));
    d.act(&a, &w, &act(&price, "set", Some("12")), false)
        .await
        .expect("set");
    d.act(&a, &w, &act(&add, "click", None), false)
        .await
        .expect("click");
    until_it_says(&d, &a, &w, "Total 12").await;

    // Nothing is typed for the user without their leave.
    let typed = Do::Type { text: "5".into() };
    if let Ok(front) = d.act(&a, &w, &typed, false).await {
        assert!(!front, "it came to the front");
    }

    // The pointer and the keyboard.
    d.act(&a, &w, &act(&price, "set", Some("")), true)
        .await
        .expect("empty");
    // Into the field, whose place is the same in all three tills.
    let y = match std::env::consts::OS {
        "macos" => 67.0,
        "windows" => 62.0,
        _ => 40.0,
    };
    let field = serde_json::json!({"do": "point", "x": 120.0, "y": y, "how": "left"});
    d.act(&a, &w, &serde_json::from_value(field).expect("point"), true)
        .await
        .expect("point");
    let front = d
        .act(&a, &w, &Do::Type { text: "30".into() }, true)
        .await
        .expect("type");
    assert!(front, "the till is in front to be typed in");
    let lines = d.read(&a, &w, &Way::default()).await.expect("read");
    assert!(lines.iter().any(|l| l.contains("\"30\"")), "{lines:#?}");
    d.act(&a, &w, &act(&add, "click", None), false)
        .await
        .expect("click");
    until_it_says(&d, &a, &w, "Total 42").await;

    let png = d.picture(&a, &w).await.expect("picture");
    assert!(
        png.starts_with("iVBORw0KGgo") && png.len() > 1000,
        "{}",
        png.len()
    );

    // One that is gone is said to be, and is not looked for elsewhere.
    drop(till);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let e = d.read(&a, &w, &Way::default()).await.expect_err("closed");
    println!("{e}");
}

async fn shows(p: &Phones, x: &phone::Phone, what: &[&str]) -> Vec<String> {
    let mut last = Err(String::new());
    for _ in 0..40 {
        last = p.read(x, &Way::default()).await;
        if let Ok(l) = &last
            && l.iter().any(|l| what.iter().any(|w| l.contains(w)))
        {
            return l.clone();
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    panic!("never {what:?}: {last:#?}");
}

fn size(png: &[u8]) -> (u32, u32) {
    let n = |i: usize| u32::from_be_bytes(png[i..i + 4].try_into().expect("four"));
    (n(16), n(20))
}

#[tokio::test]
async fn a_real_emulator_is_read_and_used() {
    if !wanted("DIRECTOR_TEST_ANDROID") {
        return;
    }
    let p = Phones::default();
    let all = p.list().await;
    println!("{all:#?}");
    let x = p.find(None).await.expect("the one that is on");
    assert!(x.on && !x.real && x.system == "android");
    let up = p.picture(&x).await.expect("picture");
    assert!(size(&up).1 > size(&up).0, "upright");

    let app = "com.android.settings".to_owned();
    p.act(&x, &phone::Do::Launch { app }).await.expect("launch");
    let lines = shows(&p, &x, &["Network", "Connected devices"]).await;
    println!("{}", lines.join("\n"));
    let entry = named(&lines, "Network");
    p.act(&x, &phone::Do::Press { name: entry })
        .await
        .expect("press");
    shows(&p, &x, &["Internet", "Airplane", "SIM"]).await;
    let back = || phone::Do::Button {
        button: "back".into(),
    };
    p.act(&x, &back()).await.expect("back");
    shows(&p, &x, &["Connected devices"]).await;

    // Turned, its picture is as wide as it was high.
    let to = "landscape".to_owned();
    p.act(&x, &phone::Do::Rotate { to }).await.expect("turn");
    let mut wide = up.clone();
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(500)).await;
        wide = p.picture(&x).await.expect("picture");
        if size(&wide) != size(&up) {
            break;
        }
    }
    assert_eq!(size(&wide), (size(&up).1, size(&up).0));
    let to = "portrait".to_owned();
    p.act(&x, &phone::Do::Rotate { to }).await.expect("back");
    let home = phone::Do::Button {
        button: "home".into(),
    };
    p.act(&x, &home).await.expect("home");
    assert!(!p.log(&x, 20).await.expect("log").is_empty());
    let bad = phone::Do::Launch {
        app: "not.there".into(),
    };
    println!("{}", p.act(&x, &bad).await.expect_err("no such app"));
}

#[tokio::test]
async fn a_real_simulator_is_shown() {
    if !wanted("DIRECTOR_TEST_IPHONE") {
        return;
    }
    let p = Phones::default();
    let all = p.list().await;
    let x = all
        .iter()
        .find(|x| x.system == "ios" && x.name.starts_with("iPhone"))
        .unwrap_or_else(|| panic!("no simulator: {all:#?}"));
    println!("{x:?}");
    let x = p.start(x, false).await.expect("start");
    assert!(x.on);
    // One that was just switched on is slow to draw, and to open its first
    // page, above all on a Mac without a graphics card.
    let mut png = p.picture(&x).await;
    for _ in 0..5 {
        if let Err(e) = &png {
            println!("no picture yet: {e}");
            png = p.picture(&x).await;
        }
    }
    let png = png.expect("picture");
    assert!(size(&png).1 > size(&png).0);
    let mut opened = Err(String::new());
    for _ in 0..4 {
        let url = "https://example.com/".to_owned();
        opened = p.act(&x, &phone::Do::Open { url }).await.map(drop);
        if opened.is_ok() {
            break;
        }
    }
    opened.expect("open");
    let tap = phone::Do::Tap { x: 0.5, y: 0.5 };
    println!("{}", p.act(&x, &tap).await.expect_err("Apple's tools"));
    p.stop(&x).await.expect("stop");
}
