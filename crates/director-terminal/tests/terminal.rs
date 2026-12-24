//! Real programs in real terminals: a PTY on Unix, ConPTY on Windows.

use std::ffi::OsString;
use std::time::Duration;

use director_terminal::{Attached, Event, Size, Spec, Stage, TerminalError, Terminals, Told};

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
        submit: false,
        also_on_path: None,
        memory_limit: None,
        here: true,
        host: None,
        inside: None,
        place: None,
        team: false,
        lead: None,
        first_on_path: None,
        agent: None,
        session: None,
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
async fn a_saved_command_is_typed_and_run() {
    let t = Terminals::default();
    let mut s = shell();
    // Typed into the shell once it is up, and run: the shell expands the
    // variable, so the joined word shows it ran rather than only echoed.
    s.prefill = Some(if cfg!(windows) {
        "echo ran-%DIRECTOR_TEST_WORD%-it".into()
    } else {
        "echo ran-$DIRECTOR_TEST_WORD-it".into()
    });
    s.submit = true;
    let id = t.open(s).expect("open").id;
    let mut a = t.attach(&id, 0).expect("attach");
    until(&mut a, "ran-pear-it").await;
    t.close(&id).expect("close");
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
    // Whoever looks at many is told that this one waits.
    assert!(t.info(&id).expect("info").attention.is_some());
    a.input(b"\r".to_vec()).await.expect("type");
    until(&mut a, "one- two").await;
    assert!(t.info(&id).expect("info").attention.is_none());
}

/// PowerShell holding 700 MB until it is ended:
/// `$a = New-Object byte[] 734003200`, every page of it touched.
const HOG: &str = "JABhACAAPQAgAE4AZQB3AC0ATwBiAGoAZQBjAHQAIABiAHkAdABlAFsAXQAgADcAMwA0ADAAMAAzADIAMAAwADsAIABmAG8AcgAoACQAaQA9ADAAOwAkAGkAIAAtAGwAdAAgACQAYQAuAEwAZQBuAGcAdABoADsAJABpACsAPQA0ADAAOQA2ACkAewAkAGEAWwAkAGkAXQA9ADEAfQA7ACAAUwB0AGEAcgB0AC0AUwBsAGUAZQBwACAAMQAyADAA";

/// The Resource Manager: what a terminal's programs use is seen, and one
/// that goes over its memory limit is ended with all it started.
#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_over_its_memory_limit_is_ended() {
    const MB: u64 = 1024 * 1024;
    let t = Terminals::default();
    let quiet = t.open(shell()).expect("open").id;
    let mut away = shell();
    away.here = false;
    let away = t.open(away).expect("open").id;
    t.load();
    tokio::time::sleep(Duration::from_millis(500)).await;
    let load = t.load();
    let used = load.terminals.get(&quiet).expect("measured");
    assert!(used.processes >= 1 && used.memory > 0, "{used:?}");
    assert!(!load.terminals.contains_key(&away), "not on this computer");
    assert!(load.computer.memory_total > load.computer.memory_used);

    let mut small = shell();
    small.memory_limit = Some(MB);
    assert!(t.open(small).is_err(), "too small to be a limit");

    // A child holds the memory, not the shell.
    let mut hog = if cfg!(windows) {
        spec(
            "cmd.exe",
            &[
                "/d",
                "/c",
                "powershell",
                "-NoProfile",
                "-EncodedCommand",
                HOG,
            ],
        )
    } else {
        spec(
            "/bin/sh",
            &["-c", "head -c 700000000 /dev/zero | tail; sleep 120"],
        )
    };
    hog.memory_limit = Some(256 * MB);
    let id = t.open(hog).expect("open").id;
    let mut a = t.attach(&id, 0).expect("attach");
    let mut shown = Vec::new();
    tokio::time::timeout(Duration::from_secs(60), async {
        loop {
            match a.next().await {
                Event::Output { bytes, .. } => shown.extend(bytes),
                Event::Ended(_) => return,
                _ => {}
            }
        }
    })
    .await
    .expect("it ends");
    let info = t.info(&id).expect("info");
    let why = info
        .ended_because
        .clone()
        .unwrap_or_else(|| panic!("{info:?}: {}", String::from_utf8_lossy(&shown)));
    assert!(why.contains("more than its limit of 256 MB"), "{why}");
    t.close_all();
}

/// One that sleeps keeps its terminal, and goes on in it with a new program.
#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_sleeps_and_is_woken_in_its_place() {
    let t = Terminals::default();
    let first = t.open(shell()).expect("open");
    let other = t.open(shell()).expect("open").id;
    let id = first.id.clone();
    assert!(t.sleep(&id).is_err(), "what it goes on with is not known");
    let told = |stage| Told {
        session: Some("s-1".into()),
        stage: Some(stage),
        ..Told::default()
    };
    t.told(&id, told(Stage::Working)).expect("told");
    assert!(t.sleep(&id).is_err(), "it is at work");
    let mut a = t.attach(&id, 0).expect("attach");
    a.input(b"x".to_vec()).await.expect("type");
    assert!(t.typed_since(&id));
    tokio::time::sleep(Duration::from_millis(20)).await;
    t.told(&id, told(Stage::Done)).expect("told");
    assert!(!t.typed_since(&id), "that was before its turn ended");

    t.sleep(&id).expect("sleep");
    ended(&mut a).await;
    for _ in 0..100 {
        if !t.info(&id).expect("info").running {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let i = t.info(&id).expect("info");
    assert!(i.asleep && !i.running && i.ended_at.is_none(), "{i:?}");
    assert!(t.wake(&other, shell()).is_err(), "it does not sleep");

    let i = t.wake(&id, shell()).expect("wake");
    assert!(i.running && !i.asleep && i.woken == 1, "{i:?}");
    assert_eq!(i.started_at, first.started_at);
    assert_eq!(t.list()[0].id, id, "it stands where it stood");
    let mut a = t.attach(&id, 0).expect("attach");
    let word: &[u8] = if cfg!(windows) {
        b"echo a-%DIRECTOR_TEST_WORD%-b\r"
    } else {
        b"echo a-$DIRECTOR_TEST_WORD-b\r"
    };
    a.input(word.to_vec()).await.expect("type");
    until(&mut a, "a-pear-b").await;
    t.close_all();

    // After a restart there is only what was written down.
    let t = Terminals::default();
    t.restore(first, std::env::temp_dir());
    let i = t.info(&id).expect("info");
    assert!(i.asleep && !i.running, "{i:?}");
    ended(&mut t.attach(&id, 0).expect("attach")).await;
    assert!(t.wake(&id, shell()).expect("wake").running);
    t.close_all();
}

/// A program that rings asks for the user, until they type.
#[tokio::test(flavor = "multi_thread")]
async fn a_program_that_rings_asks_for_the_user() {
    let t = Terminals::default();
    let id = t.open(shell()).expect("open").id;
    let a = t.attach(&id, 0).expect("attach");
    let ring: &[u8] = if cfg!(windows) {
        // cmd has no escape for it; the character itself works.
        b"echo ready\x07\r"
    } else {
        b"printf 'ready\\007\\n'\r"
    };
    assert!(t.info(&id).expect("info").attention.is_none());
    a.input(ring.to_vec()).await.expect("input");
    let heard = async |want: bool| {
        for _ in 0..100 {
            if t.info(&id).expect("info").attention.is_some() == want {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        false
    };
    assert!(heard(true).await, "nobody heard it");
    a.input(b"x".to_vec()).await.expect("input");
    assert!(heard(false).await, "typing answers it");
    t.close(&id).expect("close");
}
