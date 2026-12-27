//! Bots on chat services, against one stand-in for all of them (ADR-098).

use std::path::Path;
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode, Uri};
use axum::response::Json;
use director_connect::Programs;
use director_connect::channels::{Cursor, Line};
use director_core::bots::{Channel, ReplyTo, Service};
use director_providers::keys::MemoryKeys;
use serde_json::{Value, json};

struct Call {
    path: String,
    query: String,
    auth: String,
    body: String,
}

type Answers = Box<dyn Fn(&str, &str) -> Value + Send + Sync>;

struct Stand {
    calls: Mutex<Vec<Call>>,
    answers: Answers,
}

impl Stand {
    fn all(&self, path: &str) -> Vec<String> {
        let c = self.calls.lock().expect("calls");
        c.iter()
            .filter(|c| c.path.ends_with(path))
            .map(|c| c.body.clone())
            .collect()
    }
}

async fn serve(
    State(s): State<Arc<Stand>>,
    uri: Uri,
    h: HeaderMap,
    body: Bytes,
) -> (StatusCode, Json<Value>) {
    let auth = h.get("authorization").and_then(|v| v.to_str().ok());
    let body = String::from_utf8_lossy(&body).into_owned();
    let v = (s.answers)(uri.path(), &body);
    s.calls.lock().expect("calls").push(Call {
        path: uri.path().to_owned(),
        query: uri.query().unwrap_or_default().to_owned(),
        auth: auth.unwrap_or_default().to_owned(),
        body,
    });
    // As Telegram and Lark tell of a mistake.
    let wrong = v["error_code"] == 400 || v["code"].as_i64().is_some_and(|c| c != 0);
    let code = if wrong {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::OK
    };
    (code, Json(v))
}

async fn stand(
    answers: impl Fn(&str, &str) -> Value + Send + Sync + 'static,
) -> (String, Arc<Stand>) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("http://{}", l.local_addr().expect("addr"));
    let s = Arc::new(Stand {
        calls: Mutex::default(),
        answers: Box::new(answers),
    });
    let app = Router::new().fallback(serve).with_state(s.clone());
    tokio::spawn(async move { axum::serve(l, app).await });
    (url, s)
}

fn channel(service: Service, chats: &[&str], url: &str) -> Channel {
    Channel {
        service,
        chats: chats.iter().map(|c| (*c).to_owned()).collect(),
        url: Some(url.to_owned()),
    }
}

fn line<'a>(
    at: &'a Path,
    keys: &MemoryKeys,
    programs: &'a Programs,
    c: &'a Channel,
    key: &str,
) -> Line<'a> {
    Line::open(at, keys, programs, "p", at, "scout", c, Some(key)).expect("line")
}

/// The fields of a form with a file, as text.
fn has_file(body: &str, name: &str, text: &str) -> bool {
    body.contains(&format!("filename=\"{name}\"")) && body.contains(text)
}

#[tokio::test]
async fn a_telegram_topic_is_answered_in_it_with_its_files() {
    let (url, s) = stand(|path, body| {
        if path.ends_with("/getUpdates") {
            let m = |id: i64, more: Value| {
                let mut m = json!({"message_id": id, "chat": {"id": 7}, "text": "hi",
                    "from": {"id": 1, "username": "ann"}});
                for (k, v) in more.as_object().expect("object") {
                    m[k] = v.clone();
                }
                json!({"update_id": id, "message": m})
            };
            let topic = json!({"is_topic_message": true, "message_thread_id": 5,
                "reply_to_message": {"message_id": 5}});
            let reply = json!({"reply_to_message": {"message_id": 20}});
            return json!({"ok": true, "result": [m(10, topic), m(11, reply)]});
        }
        // The topic is one that cannot be written to.
        let b: Value = serde_json::from_str(body).unwrap_or_default();
        if path.ends_with("/sendMessage") && b["message_thread_id"] == 5 {
            return json!({"ok": false, "error_code": 400,
                "description": "Bad Request: message thread not found"});
        }
        json!({"ok": true, "result": {"message_id": 30}})
    })
    .await;
    let t = tempfile::tempdir().expect("tmp");
    let (keys, programs) = (MemoryKeys::default(), Programs::default());
    let c = channel(Service::Telegram, &[], &url);
    let line = line(t.path(), &keys, &programs, &c, "1:abc");
    let mut at = Cursor::default();
    at.read.insert(String::new(), "1".into());
    let said = line.read(&mut at).await.expect("read");
    assert_eq!(said.len(), 2, "{said:?}");
    assert_eq!(said[0].reply_to.topic.as_deref(), Some("5"));
    assert_eq!(said[0].answers, None, "the topic is no question");
    assert_eq!(said[1].answers.as_deref(), Some("20"));
    assert_eq!(said[1].reply_to.topic, None);

    let file = t.path().join("report.txt");
    std::fs::write(&file, "all green").expect("write");
    let sent = line
        .send(&said[0].reply_to, "Here.", &[file])
        .await
        .expect("send");
    assert_eq!(sent.ids, ["30", "30"], "{sent:?}");
    assert!(sent.missing.is_none(), "{sent:?}");
    assert_eq!(s.all("/sendMessage").len(), 2, "again without the topic");
    let form = s.all("/sendDocument");
    assert!(has_file(&form[0], "report.txt", "all green"), "{form:?}");
    assert!(!form[0].contains("message_thread_id"));
}

#[tokio::test]
async fn a_role_on_discord_is_looked_up_only_when_one_is_listed() {
    let (url, s) = stand(|path, body| match path {
        "/users/@me" => json!({"id": "42", "username": "scout"}),
        "/channels/5" => json!({"id": "5", "guild_id": "8"}),
        "/guilds/8/members/77" => json!({"roles": ["100", "200"]}),
        "/channels/5/messages" if body.is_empty() => json!([
            {"id": "1002", "author": {"id": "77", "username": "bo"}, "content": "<@42> look",
             "mentions": [{"id": "42"}], "message_reference": {"message_id": "900"}},
        ]),
        _ => json!({"id": "1003"}),
    })
    .await;
    let t = tempfile::tempdir().expect("tmp");
    let (keys, programs) = (MemoryKeys::default(), Programs::default());
    let c = channel(Service::Discord, &["5"], &url);
    let mut line = line(t.path(), &keys, &programs, &c, "dis");
    let fresh = || {
        let mut at = Cursor::default();
        at.read.insert("5".into(), "1".into());
        at
    };
    let said = line.read(&mut fresh()).await.expect("read");
    assert_eq!(said[0].roles, Vec::<String>::new());
    assert_eq!(said[0].answers.as_deref(), Some("900"));
    let asked = |s: &Stand| {
        let c = s.calls.lock().expect("calls");
        c.iter().filter(|c| c.path.starts_with("/guilds")).count()
    };
    assert_eq!(asked(&s), 0, "nobody's roles are looked at for nothing");
    let people = ["discord:role/200".to_owned()];
    line.people = &people;
    let said = line.read(&mut fresh()).await.expect("read");
    assert_eq!(said[0].roles, ["discord:role/100", "discord:role/200"]);

    let file = t.path().join("a.txt");
    std::fs::write(&file, "words").expect("write");
    let to = &said[0].reply_to;
    let sent = line.send(to, "ok", &[file]).await.expect("send");
    assert_eq!(sent.ids, ["1003", "1003"]);
    let form = s.all("/channels/5/messages").pop().expect("form");
    assert!(has_file(&form, "a.txt", "words") && form.contains("payload_json"));
    assert!(
        form.contains(r#""allowed_mentions":{"parse":[]}"#),
        "{form}"
    );
}

#[tokio::test]
async fn a_file_for_slack_goes_to_slack_and_without_the_key() {
    let here = Arc::new(Mutex::new(String::new()));
    let up = here.clone();
    let (url, s) = stand(move |path, _| {
        let base = up.lock().expect("url").clone();
        match path {
            "/files.getUploadURLExternal" => {
                json!({"ok": true, "upload_url": format!("{base}/upload"), "file_id": "F1"})
            }
            _ => json!({"ok": true, "ts": "2.0"}),
        }
    })
    .await;
    *here.lock().expect("url") = url.clone();
    let t = tempfile::tempdir().expect("tmp");
    let (keys, programs) = (MemoryKeys::default(), Programs::default());
    let c = channel(Service::Slack, &["C1"], &url);
    let line = line(t.path(), &keys, &programs, &c, "xoxb");
    let to = ReplyTo {
        service: Service::Slack,
        chat: "C1".into(),
        thread: Some("1.0".into()),
        topic: None,
    };
    let file = t.path().join("a.txt");
    std::fs::write(&file, "words").expect("write");
    let files = [file];
    let sent = line.send(&to, "ok", &files).await.expect("send");
    assert_eq!((sent.ids.len(), sent.missing.is_none()), (1, true));
    assert_eq!(s.all("/upload"), ["words"]);
    {
        let c = s.calls.lock().expect("calls");
        let up = c.iter().find(|c| c.path == "/upload").expect("upload");
        assert_eq!(up.auth, "", "the key stays with the service");
    }
    let done = s.all("/files.completeUploadExternal").pop().expect("done");
    assert!(done.contains("thread_ts=1.0") && done.contains("channel_id=C1"));

    // An address that is not Slack's gets nothing; the words arrived.
    *here.lock().expect("url") = "https://slack.com.example.invalid".into();
    let sent = line.send(&to, "ok", &files).await.expect("send");
    assert!(sent.missing.is_some(), "{sent:?}");
    assert_eq!(s.all("/upload").len(), 1);
}

#[tokio::test]
async fn lark_is_read_and_answered_as_its_app() {
    let (url, s) = stand(|path, _| {
        let m = |id: &str, at: &str, kind: &str, text: &str, more: Value| {
            let mut m = json!({"message_id": id, "msg_type": "text", "create_time": at,
                "deleted": false, "sender": {"id": "ou_ann", "sender_type": kind},
                "body": {"content": json!({"text": text}).to_string()}});
            for (k, v) in more.as_object().expect("object") {
                m[k] = v.clone();
            }
            m
        };
        let me = json!([{"key": "@_user_1", "id": "ou_bot", "name": "scout"},
            {"key": "@_user_10", "id": "ou_bo", "name": "Bo"}]);
        match path {
            "/open-apis/auth/v3/tenant_access_token/internal" => {
                json!({"code": 0, "tenant_access_token": "t-1", "expire": 7200})
            }
            "/open-apis/bot/v3/info" => {
                json!({"code": 0, "bot": {"open_id": "ou_bot", "app_name": "Scout"}})
            }
            "/open-apis/im/v1/chats/oc_1" => json!({"code": 0, "data": {"chat_mode": "group"}}),
            "/open-apis/im/v1/messages" => json!({"code": 0, "data": {"has_more": false, "items": [
                m("om_0", "5000", "user", "@_user_1 seen before", json!({"mentions": me})),
                m("om_1", "5001", "user", "not to it", json!({})),
                m("om_2", "5002", "app", "@_user_1 loop", json!({"mentions": me})),
                m("om_3", "5003", "user", "@_user_1 ask @_user_10 about it",
                    json!({"mentions": me, "root_id": "om_r", "parent_id": "om_p"})),
            ]}}),
            "/open-apis/im/v1/messages/om_x/reply" => json!({"code": 230_002, "msg": "not in it"}),
            "/open-apis/im/v1/files" => json!({"code": 0, "data": {"file_key": "file_1"}}),
            _ => json!({"code": 0, "data": {"message_id": "om_9"}}),
        }
    })
    .await;
    let t = tempfile::tempdir().expect("tmp");
    let (keys, programs) = (MemoryKeys::default(), Programs::default());
    let c = channel(Service::Lark, &["oc_1"], &url);
    let bad = Line::open(
        t.path(),
        &keys,
        &programs,
        "p",
        t.path(),
        "scout",
        &c,
        Some("no-secret"),
    );
    assert!(bad.is_err(), "a key is an id and a secret");
    let line = line(t.path(), &keys, &programs, &c, "cli_a:secret");
    assert_eq!(line.hello().await.expect("hello").1, "Scout");
    let mut at = Cursor::default();
    assert!(line.read(&mut at).await.expect("first").is_empty());
    at.read.insert("oc_1".into(), "5000".into());
    let said = line.read(&mut at).await.expect("read");
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(said[0].who, "lark:ou_ann");
    assert_eq!(said[0].text, "ask @Bo about it");
    assert_eq!(said[0].answers.as_deref(), Some("om_p"));
    assert_eq!(said[0].reply_to.thread.as_deref(), Some("om_r"));
    assert_eq!(at.read["oc_1"], "5003");

    let file = t.path().join("a.txt");
    std::fs::write(&file, "words").expect("write");
    let to = &said[0].reply_to;
    let sent = line
        .send(to, "Hi <at user_id=\"all\">", &[file])
        .await
        .expect("send");
    assert_eq!(sent.ids, ["om_9", "om_9"]);
    let replies = s.all("/messages/om_r/reply");
    assert_eq!(replies.len(), 2);
    assert!(!replies[0].contains("<at"), "nobody is called: {replies:?}");
    assert!(replies[1].contains("file_1"));
    assert!(has_file(&s.all("/im/v1/files")[0], "a.txt", "words"));
    {
        let c = s.calls.lock().expect("calls");
        let read = c.iter().find(|c| c.path.ends_with("/im/v1/messages"));
        let read = read.expect("read");
        assert_eq!(read.auth, "Bearer t-1");
        assert!(read.query.contains("container_id=oc_1"), "{}", read.query);
        let tokens = c.iter().filter(|c| c.path.contains("tenant_access"));
        assert_eq!(tokens.count(), 1, "one key for all of it");
    }
    let gone = ReplyTo {
        thread: Some("om_x".into()),
        ..to.clone()
    };
    let e = line.send(&gone, "x", &[]).await.expect_err("not in it");
    assert!(e.fix.is_some_and(|f| f.contains("Add the bot")));
    let odd = ReplyTo {
        thread: Some("../x".into()),
        ..to.clone()
    };
    assert!(line.send(&odd, "x", &[]).await.is_err());
}

/// The programs of a Mac are shell scripts here, which note what they get.
#[cfg(unix)]
#[tokio::test]
async fn messages_on_a_mac_are_read_and_answered() {
    use std::os::unix::fs::PermissionsExt;
    let t = tempfile::tempdir().expect("tmp");
    let program = |name: &str, does: &str| {
        let p = t.path().join(name);
        std::fs::write(
            &p,
            format!("#!/bin/sh\ncd '{}'\n{does}\n", t.path().display()),
        )
        .expect("write");
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("mode");
        Some(p)
    };
    let row = |n: i64, who: &str, text: Value, body: Value| {
        json!({"n": n, "guid": format!("g{n}"), "text": text, "body": body, "who": who,
            "chat": "iMessage;-;+1555", "with": who, "root": "g1"})
    };
    let mut body = b"NSString\x01\x94\x84\x01+\x05".to_vec();
    body.extend(b"hello");
    let body: String = body.iter().map(|b| format!("{b:02X}")).collect();
    let rows = json!([
        row(8, "+1555", Value::Null, json!(body)),
        row(9, "+1666", json!("a stranger"), json!("")),
        row(
            10,
            "+1555",
            json!("scout, a Director bot:\n\nmine"),
            json!("")
        ),
    ]);
    std::fs::write(t.path().join("rows.json"), rows.to_string()).expect("rows");
    let programs = Programs {
        sqlite3: program(
            "sqlite3",
            "echo \"$4\" >> asked\ncase \"$4\" in *max*) echo '[{\"n\":7}]';; *) cat rows.json;; esac",
        ),
        osascript: program("osascript", "printf '%s|' \"$@\" >> told"),
        ..Programs::default()
    };
    let keys = MemoryKeys::default();
    let c = Channel {
        service: Service::Imessage,
        chats: vec!["+1555".into()],
        url: None,
    };
    let open = |p| Line::open(t.path(), &keys, p, "p", t.path(), "scout", &c, None);
    let nowhere = Programs::default();
    let e = open(&nowhere).err().expect("no Mac");
    assert!(e.message.contains("Mac"), "{e}");
    let line = open(&programs).expect("line");
    let mut at = Cursor::default();
    assert!(line.read(&mut at).await.expect("first").is_empty());
    let said = line.read(&mut at).await.expect("read");
    assert_eq!(said.len(), 1, "{said:?}");
    assert_eq!(
        (said[0].who.as_str(), said[0].text.as_str()),
        ("imessage:+1555", "hello")
    );
    assert_eq!(at.read[""], "10");
    let asked = std::fs::read_to_string(t.path().join("asked")).expect("asked");
    assert!(asked.contains("m.ROWID > 7"), "{asked}");
    let text = "It's \" & (do shell script \"x\")";
    line.send(&said[0].reply_to, text, &[]).await.expect("send");
    let told = std::fs::read_to_string(t.path().join("told")).expect("told");
    assert!(told.contains("|iMessage;-;+1555|scout, a Director bot:"));
    let script = told.split("|end run|").next().expect("script");
    assert!(!script.contains("do shell"), "words are no script: {told}");
}
