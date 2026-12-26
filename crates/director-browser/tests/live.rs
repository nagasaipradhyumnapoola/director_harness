//! With a real browser, which has no window. A computer without one leaves
//! these out; on GitHub's there must be one.

use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::time::Duration;

use director_browser::desk::{DEFAULT, Desk, Led, Way};
use director_browser::{Browser, Click, Size, Until, find};
use serde_json::json;

const PAGE: &str = r##"<!doctype html><meta name="viewport" content="width=device-width"><title>Shop</title>
<h1>Two shoes</h1>
<form onsubmit="event.preventDefault(); document.title = 'Paid'; out.textContent = 'Paid by ' + mail.value + ' in ' + size.value + (gift.checked ? ' as a gift' : '')">
  <label>Mail <input id="mail" value="old" required></label>
  <input id="secret" type="password" value="hunter2" aria-label="Password">
  <label>Size <select id="size"><option value="s">Small</option><option value="l">Large</option></select></label>
  <label><input id="gift" type="checkbox"> A gift</label>
  <button class="buy" style="color: rgb(1, 2, 3)" data-source="src/Buy.tsx:12">Pay now</button>
</form>
<p id="out"></p>
<a href="/second">Go on</a> <a href="/second" target="_blank">In a new tab</a>
<button onclick="out.textContent = confirm('Really?') ? 'yes' : 'no'">Ask</button>
<div style="height: 3000px"></div><p>The end</p>
<script>console.log("hello", { a: 1 }); document.cookie = "who=ann"; fetch("/missing")</script>"##;

/// A site of one page and a second one.
fn site() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").expect("port");
    let port = l.local_addr().expect("address").port();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let Ok(mut s) = s else { continue };
            std::thread::spawn(move || {
                let mut b = [0u8; 8192];
                let n = s.read(&mut b).unwrap_or(0);
                let head = String::from_utf8_lossy(&b[..n]).into_owned();
                let path = head.split(' ').nth(1).unwrap_or("/").to_owned();
                let (code, body) = match path.as_str() {
                    "/" => ("200 OK", PAGE.to_owned()),
                    "/key" => (
                        "200 OK",
                        "<!doctype html><title>Key</title><script>document.cookie = 'who=ann; max-age=9000'</script>\
                         <button onclick=\"navigator.credentials.get({publicKey: {challenge: new Uint8Array(16)}}).catch(() => {})\">Use a passkey</button>\
                         <p id=known></p><script>known.textContent = 'directorPasskey' in window ? 'seen' : 'unseen'</script>"
                            .to_owned(),
                    ),
                    "/second" => (
                        "200 OK",
                        format!(
                            "<!doctype html><title>Second</title><p>cookies: {}</p>",
                            if head.contains("who=ann") {
                                "ann"
                            } else {
                                "none"
                            }
                        ),
                    ),
                    _ => ("404 Not Found", String::new()),
                };
                let _ = write!(
                    s,
                    "HTTP/1.1 {code}\r\ncontent-type: text/html; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
            });
        }
    });
    port
}

async fn browser(dir: &std::path::Path) -> Option<Browser> {
    let program = match find::browser() {
        Ok(p) => p,
        Err(e) => {
            assert!(std::env::var_os("CI").is_none(), "{e}");
            eprintln!("left out: {e}");
            return None;
        }
    };
    // GitHub's Linux does not let a browser build its own sandbox.
    let more: Vec<String> = if cfg!(target_os = "linux") && std::env::var_os("CI").is_some() {
        vec!["--no-sandbox".into()]
    } else {
        Vec::new()
    };
    Some(
        Browser::start(&program, &dir.join("data"), &more, Some(&dir.join("files")))
            .await
            .expect("starts"),
    )
}

const SOON: Duration = Duration::from_secs(15);

/// The name of the line that has `what` in it.
fn named(lines: &[String], what: &str) -> String {
    let l = lines
        .iter()
        .find(|l| l.contains(what))
        .unwrap_or_else(|| panic!("no {what} in {lines:#?}"));
    let from = l.find("[e").expect("a name") + 1;
    l[from..].split(']').next().expect("end").to_owned()
}

/// The next picture's width and height, from the JPEG itself.
async fn drawn(w: &mut director_browser::Watching) -> (u16, u16) {
    let p = tokio::time::timeout(SOON, w.next())
        .await
        .expect("in time")
        .expect("a picture");
    let b = director_browser::bytes(&p).expect("base64");
    let mut at = 2;
    while at + 9 < b.len() {
        let two = |i: usize| u16::from_be_bytes([b[i], b[i + 1]]);
        // The frame's own header has the size; others are skipped.
        if matches!(b[at + 1], 0xC0..=0xC2) {
            return (two(at + 7), two(at + 5));
        }
        at += 2 + usize::from(two(at + 2));
    }
    panic!("no size in the picture");
}

#[tokio::test(flavor = "multi_thread")]
async fn two_can_watch_and_the_size_can_change() {
    let dir = tempfile::tempdir().expect("dir");
    let Some(b) = browser(dir.path()).await else {
        return;
    };
    let base = format!("http://127.0.0.1:{}", site());
    let t = b
        .open("work-1", &format!("{base}/"))
        .await
        .expect("open")
        .id;
    b.wait(&t, &Until::Text("The end".into()), SOON)
        .await
        .expect("loads");
    // Pages change what they are called long after they loaded.
    b.run(&t, "document.title = 'two news'").await.expect("run");
    tokio::time::timeout(SOON, async {
        while b.info(&t).expect("tab").title != "two news" {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("its new title");
    let size = |width, height| Size {
        width,
        height,
        mobile: false,
        scale: 1.0,
    };
    b.resize(&t, size(800, 600), false).await.expect("size");
    let mut one = b.watch(&t).await.expect("one watches");
    drawn(&mut one).await;
    let mut two = b.watch(&t).await.expect("another watches");
    drawn(&mut two).await;
    // One leaves and the other still sees what happens, at the new size.
    drop(one);
    b.resize(&t, size(500, 400), false).await.expect("smaller");
    tokio::time::timeout(SOON, async { while drawn(&mut two).await != (500, 400) {} })
        .await
        .expect("drawn at its new size");
    b.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_reads_and_uses_a_page() {
    let dir = tempfile::tempdir().expect("dir");
    let Some(b) = browser(dir.path()).await else {
        return;
    };
    let base = format!("http://127.0.0.1:{}", site());
    let t = b
        .open("work-1", &format!("{base}/"))
        .await
        .expect("open")
        .id;
    b.wait(&t, &Until::Text("The end".into()), SOON)
        .await
        .expect("loads");

    let page = b.snapshot(&t, false, false).await.expect("page");
    assert!(
        page.iter().any(|l| l.contains("heading \"Two shoes\"")),
        "{page:#?}"
    );
    assert!(
        !page.join("\n").contains("hunter2"),
        "a password is not told"
    );
    let part = b.part(&t, Some("#size"), None, false).await.expect("part");
    let all = part.join("\n");
    assert!(
        all.contains("combobox") && !all.contains("Two shoes"),
        "{part:#?}"
    );
    let top = b.part(&t, None, Some(1), false).await.expect("top");
    assert_eq!(top.len(), 1, "{top:#?}");
    assert!(b.part(&t, Some("#nothing"), None, false).await.is_err());
    let wide = b.widths(&t).await.expect("widths");
    assert!(wide["has"].as_u64() > Some(0), "{wide}");
    b.fill(&t, &named(&page, "\"Mail\""), "ann@example.invalid")
        .await
        .expect("fill");
    b.fill(&t, "#size", "Large").await.expect("choose");
    b.fill(&t, "#gift", "true").await.expect("tick");
    let bad = b.fill(&t, "#size", "Huge").await.expect_err("no such size");
    assert!(bad.contains("Small, Large"), "{bad}");
    b.click(&t, &named(&page, "Pay now"), Click::Left)
        .await
        .expect("click");
    b.wait(
        &t,
        &Until::Text("Paid by ann@example.invalid in l as a gift".into()),
        SOON,
    )
    .await
    .expect("paid");
    let news = b.snapshot(&t, false, true).await.expect("changes");
    assert!(
        news.iter().any(|l| l.starts_with("+ Paid by ann")),
        "{news:#?}"
    );
    assert!(
        !news.join("\n").contains("Two shoes"),
        "only what changed: {news:#?}"
    );

    let said = b.console(&t).expect("console");
    assert!(
        said.iter()
            .any(|l| l["text"].as_str().is_some_and(|t| t.starts_with("hello"))),
        "{said:?}"
    );
    // The page is read before all it asked for is answered.
    let asked = tokio::time::timeout(SOON, async {
        loop {
            let asked = b.network(&t).expect("network");
            if asked.iter().any(|r| r["status"] == 404) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    });
    if asked.await.is_err() {
        panic!("{:?}", b.network(&t));
    }

    // Another page: old names lead nowhere.
    let old = named(&page, "Pay now");
    b.click(&t, &named(&page, "\"Go on\""), Click::Left)
        .await
        .expect("link");
    b.wait(&t, &Until::Text("cookies: ann".into()), SOON)
        .await
        .expect("second");
    let e = b.click(&t, &old, Click::Left).await.expect_err("old name");
    assert!(e.contains("new snapshot"), "{e}");
    b.step(&t, -1).await.expect("back");
    b.wait(&t, &Until::Text("The end".into()), SOON)
        .await
        .expect("first again");
    assert!(b.step(&t, -5).await.is_err());
    b.end().await;
}

/// A question holds the page until it is answered. Says how long it took.
async fn question(b: &Browser, t: &str) -> Duration {
    let page = b.snapshot(t, true, false).await.expect("page");
    let since = std::time::Instant::now();
    b.click(t, &named(&page, "\"Ask\""), Click::Left)
        .await
        .expect("ask");
    let q = b.info(t).expect("tab").question.expect("a question");
    assert_eq!((q.kind.as_str(), q.text.as_str()), ("confirm", "Really?"));
    b.answer(t, true, None).await.expect("answer");
    b.wait(t, &Until::Text("yes".into()), SOON)
        .await
        .expect("yes");
    since.elapsed()
}

#[tokio::test(flavor = "multi_thread")]
async fn tabs_belong_to_a_place_and_so_does_what_they_open() {
    let dir = tempfile::tempdir().expect("dir");
    let Some(b) = browser(dir.path()).await else {
        return;
    };
    let base = format!("http://127.0.0.1:{}", site());
    let t = b
        .open("work-1", &format!("{base}/"))
        .await
        .expect("open")
        .id;
    b.open("work-2", "about:blank").await.expect("another");
    b.wait(&t, &Until::Text("The end".into()), SOON)
        .await
        .expect("loads");
    let page = b.snapshot(&t, true, false).await.expect("page");
    b.click(&t, &named(&page, "In a new tab"), Click::Left)
        .await
        .expect("click");
    let mut mine = b.tabs(Some("work-1"));
    for _ in 0..100 {
        if mine.len() == 2 && mine[1].title == "Second" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
        mine = b.tabs(Some("work-1"));
    }
    assert_eq!(mine.len(), 2, "{mine:?}");
    assert_eq!(mine[1].title, "Second");
    assert_eq!(b.tabs(Some("work-2")).len(), 1);
    b.close(&mine[1].id).await.expect("close");
    assert_eq!(b.tabs(Some("work-1")).len(), 1);

    // A tab behind another is as quick as the one in front. How quick that
    // is depends on the computer, so the two are held against each other.
    let front = b
        .open("work-2", &format!("{base}/"))
        .await
        .expect("open")
        .id;
    b.wait(&front, &Until::Text("The end".into()), SOON)
        .await
        .expect("loads");
    // One that is held back is slow every time; a busy computer is not.
    let mut took = Vec::new();
    loop {
        let (behind, ahead) = (question(&b, &t).await, question(&b, &front).await);
        took.push((behind, ahead));
        if behind < ahead * 3 + Duration::from_secs(2) {
            break;
        }
        assert!(took.len() < 3, "behind and in front: {took:?}");
        for tab in [&t, &front] {
            b.go(tab, "about:blank").await.expect("leave");
            b.go(tab, &format!("{base}/")).await.expect("again");
            b.wait(tab, &Until::Text("The end".into()), SOON)
                .await
                .expect("loads again");
        }
    }

    // A server that is not there.
    let gone = TcpListener::bind("127.0.0.1:0")
        .expect("port")
        .local_addr()
        .expect("address")
        .port();
    let f = b
        .open("work-1", &format!("http://127.0.0.1:{gone}/"))
        .await
        .expect("open");
    let why = b.info(&f.id).expect("tab").failed.expect("a reason");
    assert!(why.contains("Is the server running"), "{why}");
    b.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_is_shown_sized_and_pointed_at() {
    let dir = tempfile::tempdir().expect("dir");
    let Some(b) = browser(dir.path()).await else {
        return;
    };
    let base = format!("http://127.0.0.1:{}", site());
    let t = b
        .open("work-1", &format!("{base}/"))
        .await
        .expect("open")
        .id;
    b.wait(&t, &Until::Text("The end".into()), SOON)
        .await
        .expect("loads");
    let mut w = b.watch(&t).await.expect("watch");
    let first = tokio::time::timeout(SOON, w.next())
        .await
        .expect("in time")
        .expect("a picture");
    assert!(first.starts_with("/9j/"), "a JPEG");
    b.run(&t, "document.body.style.background = 'red'")
        .await
        .expect("change");
    tokio::time::timeout(SOON, w.next())
        .await
        .expect("in time")
        .expect("another");
    drop(w);

    let phone = Size {
        width: 390,
        height: 844,
        mobile: true,
        scale: 2.0,
    };
    b.resize(&t, phone, true).await.expect("size");
    assert_eq!(b.run(&t, "innerHeight").await.expect("height"), json!(844));
    assert_eq!(
        b.run(&t, "navigator.maxTouchPoints").await.expect("touch"),
        json!(5)
    );
    // Sites that look at the name send their page for phones.
    let name = b
        .run(
            &t,
            "[/Android.*Chrome.\\d+.*Mobile/.test(navigator.userAgent), navigator.userAgentData.mobile, navigator.webdriver]",
        )
        .await
        .expect("name");
    assert_eq!(name, json!([true, true, true]));
    let png = b
        .picture(&t, false, Some("button.buy"))
        .await
        .expect("picture");
    assert!(png.starts_with("iVBOR"), "a PNG");

    let at = b.run(&t, "(() => { scrollTo(0, 0); const r = document.querySelector('.buy').getBoundingClientRect(); return [r.x + 3, r.y + 3]; })()").await.expect("where");
    let e = b
        .at(&t, at[0].as_f64().expect("x"), at[1].as_f64().expect("y"))
        .await
        .expect("element");
    assert_eq!(e["tag"], "button");
    assert_eq!(e["text"], "Pay now");
    assert_eq!(e["source"], "src/Buy.tsx:12");
    assert_eq!(e["css"]["color"], "rgb(1, 2, 3)");
    let form = b
        .run(&t, "document.querySelector('form').matches('form')")
        .await
        .expect("form");
    assert_eq!(form, json!(true));
    assert!(b.find(&t, "The end", false).await.expect("find"));
    assert!(!b.find(&t, "not there at all", false).await.expect("find"));
    b.end().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_profiles_keep_separate_cookies() {
    let (a, z) = (
        tempfile::tempdir().expect("dir"),
        tempfile::tempdir().expect("dir"),
    );
    let (Some(a), Some(z)) = tokio::join!(browser(a.path()), browser(z.path())) else {
        return;
    };
    let base = format!("http://127.0.0.1:{}", site());
    let one = a.open("w", &format!("{base}/")).await.expect("open").id;
    a.wait(&one, &Until::Text("The end".into()), SOON)
        .await
        .expect("loads");
    for (b, cookies) in [(&a, "cookies: ann"), (&z, "cookies: none")] {
        let t = b
            .open("w", &format!("{base}/second"))
            .await
            .expect("open")
            .id;
        b.wait(&t, &Until::Text(cookies.into()), SOON)
            .await
            .expect(cookies);
    }
    a.end().await;
    let asked = std::time::Instant::now();
    assert!(a.open("w", "about:blank").await.is_err(), "it has ended");
    assert!(
        asked.elapsed() < Duration::from_secs(2),
        "and says so at once"
    );
    z.end().await;
}

struct Home;
impl Way for Home {
    fn to<'a>(
        &'a self,
        machine: &'a str,
    ) -> std::pin::Pin<Box<dyn Future<Output = Result<Led, String>> + Send + 'a>> {
        Box::pin(async move { Err(format!("no way to {machine}")) })
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sleeping_tab_comes_back_where_it_was() {
    if find::browser().is_err() {
        return;
    }
    let dir = tempfile::tempdir().expect("dir");
    let desk = Desk::new(dir.path(), Box::new(Home));
    let base = format!("http://127.0.0.1:{}/", site());
    let id = desk
        .open("shop", Some("blue"), &base, None, None)
        .await
        .expect("open")
        .tab
        .id;
    let (b, live) = desk.live(&id).await.expect("live");
    b.wait(&live, &Until::Text("The end".into()), SOON)
        .await
        .expect("loads");
    b.run(&live, "scrollTo(0, 700)").await.expect("scroll");

    // Not while somebody looks, and not with something typed in.
    let w = desk.watch(&id).await.expect("watch");
    assert!(desk.sleep(&id, false).await.is_err());
    drop(w);
    b.fill(&live, "#mail", "ann").await.expect("type");
    let e = desk.sleep(&id, false).await.expect_err("typed");
    assert!(e.contains("typed"), "{e}");
    b.fill(&live, "#mail", "old").await.expect("as it was");
    // Typing brought the field into view.
    b.run(&live, "scrollTo(0, 700)").await.expect("scroll");
    desk.sleep(&id, false).await.expect("sleep");
    let t = desk.tab(&id).expect("still there");
    assert!(t.asleep);
    assert_eq!(
        (t.tab.title.as_str(), t.tab.url.as_str()),
        ("Shop", base.as_str())
    );
    assert!(b.tabs(None).is_empty(), "its page is gone");

    let (b, live) = desk.live(&id).await.expect("wakes");
    b.wait(&live, &Until::Text("The end".into()), SOON)
        .await
        .expect("loads");
    assert_eq!(b.run(&live, "scrollY").await.expect("where"), json!(700));

    // What a page opens is in the same place; a machine is asked for its way.
    b.click(&live, "a[target]", Click::Left)
        .await
        .expect("click");
    let mut all = Vec::new();
    for _ in 0..100 {
        all = desk.tabs("shop", Some(Some("blue")));
        if all.len() == 2 && all[1].tab.title == "Second" {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(all.len(), 2, "{all:?}");
    assert_eq!(all[1].tab.profile, DEFAULT);
    assert!(desk.tabs("shop", Some(None)).is_empty());
    let e = desk
        .open("shop", None, &base, None, Some("box"))
        .await
        .expect_err("way");
    assert_eq!(e, "no way to box");

    // After a restart they are there, asleep, and a closed one comes back.
    desk.end().await;
    let desk = Desk::new(dir.path(), Box::new(Home));
    let all = desk.tabs("shop", None);
    assert_eq!(all.len(), 2);
    assert!(all.iter().all(|t| t.asleep));
    desk.close(&id).await.expect("close");
    assert_eq!(desk.again("shop").await.expect("again").tab.url, base);
    // Cookies are the profile's, and those of a file join them.
    let text = "shop.example\tFALSE\t/\tFALSE\t0\tsid\tx\n127.0.0.1\tFALSE\t/\tFALSE\t0\tnew\ty\n";
    assert_eq!(
        desk.import_cookies(DEFAULT, text).await.expect("import"),
        (2, 2)
    );
    let (b, _) = desk
        .live(&desk.tabs("shop", None)[0].tab.id)
        .await
        .expect("live");
    let sites = b.sites().await.expect("sites");
    assert_eq!(sites.get("shop.example"), Some(&1), "{sites:?}");
    // Everything goes with the profile.
    desk.remove_profile(DEFAULT).await.expect("remove");
    assert!(desk.tabs("shop", None).is_empty());
    assert_eq!(
        std::fs::read_dir(dir.path().join("profiles"))
            .expect("folder")
            .count(),
        0
    );
}

/// A profile goes into a window of its own and comes back. Here the window
/// is one that nobody sees; with `DIRECTOR_TEST_WINDOW` it is a real one,
/// which only GitHub's machines should open.
#[tokio::test(flavor = "multi_thread")]
async fn a_page_that_asks_for_a_passkey_goes_on_in_a_window() {
    if find::browser().is_err() {
        return;
    }
    let real = std::env::var_os("DIRECTOR_TEST_WINDOW").is_some();
    let dir = tempfile::tempdir().expect("dir");
    let mut desk = Desk::new(dir.path(), Box::new(Home));
    if !real {
        desk = desk.with(&["--headless=new"]);
    }
    let url = format!("http://localhost:{}/key", site());
    let open = desk.open("shop", None, &url, None, None).await;
    let id = open.expect("open").tab.id;
    let (b, live) = desk.live(&id).await.expect("live");
    b.wait(&live, &Until::Text("unseen".into()), SOON)
        .await
        .expect("the page finds nothing of ours");
    assert!(!desk.tab(&id).expect("tab").passkey);
    b.click(&live, "button", Click::Left).await.expect("click");
    let asked = async {
        while !desk.tab(&id).expect("tab").passkey {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    };
    tokio::time::timeout(SOON, asked).await.expect("it is told");

    desk.window(&id).await.expect("a window");
    let t = desk.tab(&id).expect("tab");
    assert!(t.window && t.asleep, "{t:?}");
    assert_eq!(t.tab.url, url);
    // Nothing else gets at the profile meanwhile.
    for e in [
        desk.live(&id).await.map(drop),
        desk.window(&id).await,
        desk.sites(DEFAULT).await.map(drop),
        desk.remove_profile(DEFAULT).await,
    ] {
        assert!(e.expect_err("refused").contains("window of its own"));
    }
    // Long enough to load the page.
    tokio::time::sleep(Duration::from_secs(if real { 8 } else { 1 })).await;
    let asked = std::time::Instant::now();
    desk.back(&id).await.expect("back");
    eprintln!("closed after {:?}", asked.elapsed());
    assert!(!desk.tab(&id).expect("tab").window);
    let (b, live) = desk.live(&id).await.expect("wakes");
    b.go(&live, &url.replace("/key", "/second"))
        .await
        .expect("go");
    // One that was ended and not closed may not have written it down.
    if real {
        b.wait(&live, &Until::Text("cookies: ann".into()), SOON)
            .await
            .expect("what the window kept is there");
    }
    // One left open closes with Director.
    desk.window(&id).await.expect("again");
    desk.end().await;
    assert!(!desk.tab(&id).expect("tab").window);
}
