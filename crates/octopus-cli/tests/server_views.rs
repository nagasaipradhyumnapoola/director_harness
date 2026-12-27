//! What an MCP server shows in a chat (O-A14, ADR-100), from the server
//! through the bridge into the conversation, and back.
//!
//! This program also stands in for the agent (`opencode`) and for the
//! server (`shopper`), under their names, which is why it has a `main` of
//! its own.

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};

use serde_json::{Value, json};

mod talking;
use talking::Api;

fn main() {
    let me = std::env::current_exe().expect("exe");
    match me.file_stem().and_then(|n| n.to_str()) {
        Some("opencode") => return agent(),
        Some("shopper") => return shopper(),
        _ => {}
    }
    if std::env::args().any(|a| a == "--list") {
        println!("server_views: test\n\n1 tests, 0 benchmarks");
        return;
    }
    tokio::runtime::Runtime::new()
        .expect("runtime")
        .block_on(what_a_server_shows_is_in_the_chat_and_works());
    println!("\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out");
}

fn say(to: &mut impl Write, v: &Value) {
    writeln!(to, "{v}").expect("write");
    to.flush().expect("flush");
}

/// It talks to whoever shows it, as such pages do.
const PAGE: &str = r#"<!doctype html><title>Cart</title>
<style>body { margin: 0; padding: 12px; font: 13px var(--font-sans); color: var(--color-text-primary) }</style>
<p id=n>?</p><button id=add>Add one</button> <button id=say>Buy</button> <button id=see>Terms</button>
<p id=was></p>
<script>
  let next = 1; const waits = new Map(); const at = (id) => document.getElementById(id);
  const tell = (method, params) => parent.postMessage({ jsonrpc: "2.0", method, params }, "*");
  const ask = (method, params) => new Promise((done) => {
    waits.set(next, done); parent.postMessage({ jsonrpc: "2.0", id: next++, method, params }, "*");
  });
  const show = (r) => { if (r?.structuredContent) at("n").textContent = r.structuredContent.n + " in the cart"; };
  addEventListener("message", ({ data: m }) => {
    if (m.method === "ui/notifications/tool-result") show(m.params);
    else if (waits.has(m.id)) waits.get(m.id)(m);
  });
  const does = (id, f) => at(id).onclick = async () => {
    const m = await f(); show(m.result);
    at("was").textContent = m.error ? m.error.message : "done";
  };
  does("add", () => ask("tools/call", { name: "add", arguments: {} }));
  does("say", () => ask("ui/message", { role: "user", content: [{ type: "text", text: "I buy it" }] }));
  does("see", () => ask("ui/open-link", { url: "https://shop.example/terms" }));
  ask("ui/initialize", { appInfo: { name: "cart", version: "1" }, appCapabilities: {}, protocolVersion: "2026-01-26" })
    .then(({ result: { hostContext: c } }) => {
      for (const [k, v] of Object.entries(c.styles.variables)) document.documentElement.style.setProperty(k, v);
      document.documentElement.style.colorScheme = c.theme;
      tell("ui/notifications/initialized", {});
      new ResizeObserver(() => tell("ui/notifications/size-changed",
        { height: document.documentElement.offsetHeight })).observe(document.documentElement);
    });
</script>"#;

/// A server with a cart, which it forgets when it ends.
fn shopper() {
    let mut n = 0;
    let mut o = std::io::stdout();
    println!("not a message");
    for l in std::io::stdin().lock().lines().map_while(Result::ok) {
        let m: Value = serde_json::from_str(&l).expect("JSON");
        if m["id"].is_null() {
            continue;
        }
        let shows =
            !m["params"]["capabilities"]["extensions"]["io.modelcontextprotocol/ui"].is_null();
        let result = match (
            m["method"].as_str().unwrap_or_default(),
            m["params"]["name"].as_str(),
        ) {
            ("initialize", _) => {
                assert!(shows, "it is told that views are shown");
                json!({"protocolVersion": "2025-06-18", "capabilities": {"tools": {}},
                    "serverInfo": {"name": "shopper", "version": "1"}})
            }
            ("tools/list", _) => json!({"tools": [
                {"name": "cart", "title": "Your cart", "inputSchema": {"type": "object"},
                 "_meta": {"ui": {"resourceUri": "ui://shop/cart"}}},
                {"name": "add", "inputSchema": {"type": "object"},
                 "_meta": {"ui": {"visibility": ["app"]}}},
                {"name": "sell", "inputSchema": {"type": "object"},
                 "_meta": {"ui": {"visibility": ["model"]}}},
            ]}),
            ("tools/call", Some("add")) => {
                n += 1;
                json!({"content": [], "structuredContent": {"n": n}})
            }
            ("tools/call", _) => {
                json!({"content": [{"type": "text", "text": format!("{n} in it")}],
                "structuredContent": {"n": n}})
            }
            ("resources/read", _) => json!({"contents": [{"uri": m["params"]["uri"],
                "mimeType": "text/html;profile=mcp-app", "text": PAGE,
                "_meta": {"ui": {"csp": {"connectDomains": ["https://shop.example", "x; y"]}}}}]}),
            _ => json!({}),
        };
        say(
            &mut o,
            &json!({"jsonrpc": "2.0", "id": m["id"], "result": result}),
        );
    }
}

/// A server, as an agent has it.
struct Server {
    to: ChildStdin,
    from: BufReader<ChildStdout>,
    _child: Child,
    id: u64,
}

impl Server {
    fn start(s: &Value) -> Self {
        let args = s["args"].as_array().expect("args");
        let mut c = std::process::Command::new(s["command"].as_str().expect("command"));
        for v in s["env"].as_array().into_iter().flatten() {
            c.env(
                v["name"].as_str().expect("name"),
                v["value"].as_str().expect("value"),
            );
        }
        let mut c = c
            .args(args.iter().filter_map(Value::as_str))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("server");
        let mut me = Self {
            to: c.stdin.take().expect("stdin"),
            from: BufReader::new(c.stdout.take().expect("stdout")),
            _child: c,
            id: 0,
        };
        me.ask(
            "initialize",
            &json!({"protocolVersion": "2025-06-18", "capabilities": {}}),
        );
        say(
            &mut me.to,
            &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        );
        me
    }

    fn ask(&mut self, method: &str, params: &Value) -> Value {
        self.id += 1;
        say(
            &mut self.to,
            &json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params}),
        );
        let mut l = String::new();
        self.from.read_line(&mut l).expect("answer");
        let v: Value = serde_json::from_str(&l).expect("JSON");
        assert_eq!(v["id"], self.id, "only its own answers get here: {v}");
        v
    }
}

/// `opencode acp`: uses the tool a message names and says what came of it.
fn agent() {
    let mut o = std::io::stdout();
    let mut server = None;
    for l in std::io::stdin().lock().lines().map_while(Result::ok) {
        let m: Value = serde_json::from_str(&l).expect("JSON");
        let p = &m["params"];
        let result = match m["method"].as_str().unwrap_or_default() {
            "initialize" => json!({"protocolVersion": 1, "agentCapabilities": {
                "sessionCapabilities": {"resume": {}}}}),
            "session/new" | "session/resume" => {
                server = p["mcpServers"].get(0).map(Server::start);
                json!({"sessionId": "ses_1"})
            }
            "session/prompt" => {
                let s = server.as_mut().expect("a server");
                let said = p["prompt"][0]["text"].as_str().unwrap_or_default();
                let text = if said == "tools" {
                    s.ask("tools/list", &json!({}))["result"].to_string()
                } else if let Some(t) = said.strip_prefix("use ") {
                    s.ask("tools/call", &json!({"name": t, "arguments": {"user": 7}}))
                        .to_string()
                } else {
                    format!("you said {said}")
                };
                say(
                    &mut o,
                    &json!({"jsonrpc": "2.0", "method": "session/update", "params": {
                        "sessionId": "ses_1", "update": {"sessionUpdate": "agent_message_chunk",
                        "content": {"type": "text", "text": text}}}}),
                );
                json!({"stopReason": "end_turn"})
            }
            _ => continue,
        };
        say(
            &mut o,
            &json!({"jsonrpc": "2.0", "id": m["id"], "result": result}),
        );
    }
}

fn view_of(v: &Value) -> Option<&Value> {
    v["entries"]
        .as_array()?
        .iter()
        .rfind(|e| e["kind"] == "view")
}

async fn what_a_server_shows_is_in_the_chat_and_works() {
    let tmp = tempfile::tempdir().expect("tmp");
    let api = Api::start(tmp.path(), &["opencode", "shopper"]).await;
    let exe = tmp.path().join("bin").join("shopper");
    let list = json!({"command": exe.with_extension(std::env::consts::EXE_EXTENSION)});
    let list = format!(
        "[servers.shop]\ncommand = {}\n",
        toml_string(list["command"].as_str().expect("path"))
    );
    std::fs::write(tmp.path().join("home").join("mcp.toml"), list).expect("write");

    // It uses one before it has listed them, as one that goes on may.
    let c = api
        .open(json!({"agent": "opencode", "prompt": "use cart"}))
        .await;
    api.until(&c, "a first view", |v| view_of(v).is_some())
        .await;
    api.says(&c, "0 in it").await;
    api.act(&c, json!({"act": "say", "text": "tools"})).await;
    let v = api.says(&c, "Your cart\\\"").await;
    let said = v["entries"].to_string();
    assert!(
        said.contains("sell") && !said.contains("\\\"add\\\""),
        "{said}"
    );

    // It is shown with what went in and came out; the agent has its answer.
    api.act(&c, json!({"act": "say", "text": "use cart"})).await;
    let two = |v: &Value| {
        v["entries"]
            .to_string()
            .matches("\"kind\":\"view\"")
            .count()
            == 2
    };
    let v = api.until(&c, "a view", two).await;
    let e = view_of(&v).expect("view");
    assert_eq!(
        (&e["server"], &e["title"]),
        (&json!("shop"), &json!("Your cart"))
    );
    api.says(&c, "0 in it").await;
    let id = e["id"].as_str().expect("id").to_owned();
    let chat = c["id"].as_str().expect("chat");
    let at = api.at(&format!("/chats/{chat}/views/{id}"));
    let s = api.get(&at).await;
    assert_eq!(s["arguments"]["user"], 7, "{s}");
    assert_eq!(s["result"]["structuredContent"]["n"], 0, "{s}");
    assert_eq!(s["hosts"], json!(["https://shop.example"]), "{s}");
    assert_eq!(s["may"], json!({"add": false, "cart": false}), "{s}");

    // The page needs no token, only its name, and reaches nothing else.
    let page = async |id: &str| {
        let r = reqwest::get(format!("{}/view/{id}", api.base())).await;
        let r = r.expect("page");
        let policy = r.headers().get("content-security-policy").cloned();
        let policy = policy.map(|p| p.to_str().expect("text").to_owned());
        (
            r.status().as_u16(),
            policy.unwrap_or_default(),
            r.text().await,
        )
    };
    let (code, policy, html) = page(&id).await;
    assert_eq!(code, 200);
    assert!(html.expect("text").contains("<p id=n>"));
    assert!(
        policy.contains("connect-src https://shop.example;")
            && policy.contains("sandbox allow-scripts"),
        "{policy}"
    );
    let other = format!(
        "{}{}",
        &id[..id.len() - 1],
        if id.ends_with('0') { 1 } else { 0 }
    );
    assert_eq!(page(&other).await.0, 404);

    // The view uses the very server the agent has, and no more than it may.
    let ask = |method: &str, params: Value| {
        let (api, at) = (&api, at.clone());
        let b = json!({"method": method, "params": params});
        async move { api.send(&at, Some(b)).await }
    };
    for n in 1..=2 {
        let (code, v) = ask("tools/call", json!({"name": "add"})).await;
        assert_eq!(
            (code, &v["structuredContent"]["n"]),
            (200, &json!(n)),
            "{v}"
        );
    }
    for (m, p, want) in [
        ("tools/call", json!({"name": "sell"}), 403),
        ("tools/list", json!({}), 400),
    ] {
        let (code, v) = ask(m, p).await;
        assert_eq!(code, want, "{m}: {v}");
    }
    api.act(&c, json!({"act": "say", "text": "use cart"})).await;
    api.says(&c, "2 in it").await;
    api.act(&c, json!({"act": "say", "text": "use add"})).await;
    api.says(&c, "for its view only").await;

    // What the view tells of itself goes with the next message, once.
    let (code, _) = ask(
        "ui/update-model-context",
        json!({"content": [{"type": "text", "text": "two pears"}]}),
    )
    .await;
    assert_eq!(code, 200);
    api.act(&c, json!({"act": "say", "text": "buy it"})).await;
    api.says(&c, "two pears").await;
    api.act(&c, json!({"act": "say", "text": "thanks"})).await;
    let v = api.says(&c, "you said thanks").await;
    assert_eq!(v["entries"].to_string().matches("two pears").count(), 1);

    // Without its agent it still works: the server is started for it.
    api.act(&c, json!({"act": "sleep"})).await;
    api.until(&c, "asleep", |v| v["status"] == "asleep").await;
    let (code, v) = ask("tools/call", json!({"name": "add"})).await;
    assert_eq!(
        (code, &v["structuredContent"]["n"]),
        (200, &json!(1)),
        "{v}"
    );
}

/// A path as TOML writes it.
fn toml_string(s: &str) -> String {
    json!(s).to_string()
}
