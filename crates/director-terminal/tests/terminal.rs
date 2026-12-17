//! Real programs in real terminals: a PTY on Unix, ConPTY on Windows.

use std::ffi::OsString;
use std::time::Duration;

use director_terminal::{Attached, Event, Size, Spec, TerminalError, Terminals};

const SIZE: Size = Size {
    cols: 100,
    rows: 30,
};

fn spec(program: &str, args: &[&str]) -> Spec {
    Spec {
        owner: "p".into(),
        title: "test".into(),
        kind: "shell".into(),
        program: program.into(),
        args: args.iter().map(OsString::from).collect(),
        cwd: None,
        env: vec![("DIRECTOR_TEST_WORD".into(), "pear".into())],
        without: Vec::new(),
        size: SIZE,
        prefill: None,
    }
}

fn shell() -> Spec {
    if cfg!(windows) {
        spec("cmd.exe", &["/d", "/q"])
    } else {
        spec("/bin/sh", &[])
    }
}

/// Reads until `text` was printed, and returns all that was read.
async fn until(a: &mut Attached, text: &str) -> String {
    let mut all = Vec::new();
    let r = tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            match a.next().await {
                Event::Output { bytes, .. } => all.extend(bytes),
                e => panic!("{e:?} before {text:?}: {}", String::from_utf8_lossy(&all)),
            }
            if String::from_utf8_lossy(&all).contains(text) {
                return;
            }
        }
    })
    .await;
    let s = String::from_utf8_lossy(&all).into_owned();
    assert!(r.is_ok(), "never saw {text:?} in {s:?}");
    s
}

async fn ended(a: &mut Attached) -> Option<u32> {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let Event::Ended(c) = a.next().await {
                return c;
            }
        }
    })
    .await
    .expect("it ends")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shell_answers_and_reports_its_exit_code() {
    let t = Terminals::default();
    let id = t.open(shell()).expect("open").id;
    let mut a = t.attach(&id, 0).expect("attach");
    let word = if cfg!(windows) {
        "echo a-%DIRECTOR_TEST_WORD%-b\r"
    } else {
        "echo a-$DIRECTOR_TEST_WORD-b\r"
    };
    a.input(word.into()).await.expect("type");
    until(&mut a, "a-pear-b").await;
    a.input(b"exit 7\r".to_vec()).await.expect("type");
    assert_eq!(ended(&mut a).await, Some(7));
    let i = t.info(&id).expect("info");
    assert!(!i.running && i.exit_code == Some(7));
    assert!(matches!(
        a.input(b"x".to_vec()).await,
        Err(TerminalError::Ended)
    ));
    // Its output can still be read.
    let mut again = t.attach(&id, 0).expect("attach");
    until(&mut again, "a-pear-b").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_client_that_returns_gets_what_it_missed_and_no_more() {
    let t = Terminals::default();
    let id = t.open(shell()).expect("open").id;
    let mut a = t.attach(&id, 0).expect("attach");
    a.input(
        b"echo fir^st\r"
            .to_vec()
            .into_iter()
            .filter(|b| cfg!(windows) || *b != b'^')
            .collect(),
    )
    .await
    .expect("type");
    until(&mut a, "first").await;
    // Until it is quiet, so that the position is after the first answer.
    while let Ok(Event::Output { .. }) =
        tokio::time::timeout(Duration::from_secs(1), a.next()).await
    {}
    let seen = a.at();
    a.input(b"echo second\r".to_vec()).await.expect("type");
    drop(a);
    tokio::time::sleep(Duration::from_millis(500)).await;

    let mut b = t.attach(&id, seen).expect("attach");
    let missed = until(&mut b, "second").await;
    assert!(!missed.contains("first"), "{missed:?}");
    // A position this terminal never reached starts from the beginning.
    let mut c = t.attach(&id, u64::MAX).expect("attach");
    let all = until(&mut c, "second").await;
    assert!(all.contains("first"), "{all:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn one_client_types_at_a_time() {
    let t = Terminals::default();
    let id = t.open(shell()).expect("open").id;
    let mut a = t.attach(&id, 0).expect("attach");
    let mut b = t.attach(&id, 0).expect("attach");
    let told = tokio::time::timeout(Duration::from_secs(5), a.next()).await;
    assert_eq!(told.expect("told"), Event::TakenOver);
    assert!(matches!(
        a.input(b"x".to_vec()).await,
        Err(TerminalError::TakenOver)
    ));
    assert!(a.resize(SIZE).is_err());
    b.input(b"echo mine\r".to_vec()).await.expect("type");
    until(&mut b, "mine").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn closing_ends_the_program() {
    let t = Terminals::default();
    let id = t.open(shell()).expect("open").id;
    let mut a = t.attach(&id, 0).expect("attach");
    t.close(&id).expect("close");
    ended(&mut a).await;
    assert!(t.list().is_empty());
    assert!(matches!(t.attach(&id, 0), Err(TerminalError::Missing(_))));
    let no = t.open(spec("no-such-program-here", &[]));
    assert!(matches!(no, Err(TerminalError::Start { .. })));
    assert!(t.list().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_program_learns_its_size() {
    let t = Terminals::default();
    let id = t.open(shell()).expect("open").id;
    let mut a = t.attach(&id, 0).expect("attach");
    a.resize(Size { cols: 93, rows: 31 }).expect("resize");
    tokio::time::sleep(Duration::from_millis(300)).await;
    let ask: &[u8] = if cfg!(windows) {
        b"mode con\r"
    } else {
        b"stty size\r"
    };
    a.input(ask.to_vec()).await.expect("type");
    until(&mut a, if cfg!(windows) { "93" } else { "31 93" }).await;
}

/// The first prompt of an agent that takes none on its command line: it is
/// on the input line, and nothing pressed Enter.
#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_is_typed_but_not_sent() {
    let t = Terminals::default();
    let mut s = shell();
    s.prefill = Some("echo one-\ntwo\r\n".into());
    let id = t.open(s).expect("open").id;
    let mut a = t.attach(&id, 0).expect("attach");
    let typed = until(&mut a, "echo one- two").await;
    let quiet = tokio::time::timeout(Duration::from_secs(2), a.next()).await;
    if let Ok(Event::Output { bytes, .. }) = &quiet {
        assert!(!String::from_utf8_lossy(bytes).contains("one- two"));
    }
    assert_eq!(typed.matches("one- two").count(), 1, "{typed:?}");
    a.input(b"\r".to_vec()).await.expect("type");
    until(&mut a, "one- two").await;
}
