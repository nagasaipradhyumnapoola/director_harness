//! What MCP servers show in a chat (row O-A14, ADR-100). The bridge between
//! agent and server writes it down (see `director_connect::mcp::views`);
//! here it is put into the conversation, given to a frame, and what the
//! user does in it goes back to the server.

use director_agents::chat::{Chat, Status};
use director_connect::mcp::{bridge, views};

use super::*;

/// How often it is looked for while the agent runs.
pub(super) const LOOK: Duration = Duration::from_millis(700);
/// Those of a chat that is gone are kept as long as it could come back.
const KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// The most a view tells the agent of itself.
const TOLD: usize = 20_000;

pub(super) fn routes() -> Router<AppState> {
    Router::new().route(
        "/projects/{id}/chats/{chat}/views/{view}",
        get(one).post(ask),
    )
}

/// A frame cannot send the token. The name of a view is a random number of
/// 128 bits, and gives that page and nothing else.
pub(super) fn open_routes() -> Router<AppState> {
    Router::new().route("/view/{view}", get(page))
}

fn folder(home: &Path) -> PathBuf {
    server_dir(home).join("chats").join("views")
}

/// Where the bridges of a chat write what their servers show.
pub(super) fn dir(home: &Path, chat: &str) -> PathBuf {
    folder(home).join(chat)
}

/// Looks for the chats whose program runs.
pub(super) fn is_live(c: &std::sync::Weak<Chat>) -> bool {
    c.upgrade()
        .is_some_and(|c| c.head().status != Status::Asleep)
}

/// Puts what came since into the conversation.
pub(super) async fn look(s: &AppState, c: &Chat) {
    let chat = c.head().about.id;
    let d = dir(&s.0.home, &chat);
    if !d.is_dir() {
        return;
    }
    let new = tokio::task::spawn_blocking(move || views::take(&d)).await;
    for (id, v) in new.unwrap_or_default() {
        let name = v.tool["name"].as_str().unwrap_or("a tool");
        let title = v.tool["title"]
            .as_str()
            .or_else(|| v.tool["annotations"]["title"].as_str())
            .unwrap_or(name);
        c.show(format!("{chat}.{id}"), v.server.clone(), title.to_owned());
    }
}

/// Removes those of chats that are not there any more.
pub(super) fn tidy(home: &Path, open: &[String]) {
    let all = std::fs::read_dir(folder(home));
    for d in all.into_iter().flatten().flatten() {
        let name = d.file_name().to_string_lossy().into_owned();
        let old = d.metadata().and_then(|m| m.modified());
        let old = old.is_ok_and(|t| t.elapsed().is_ok_and(|e| e > KEPT));
        if old && !open.contains(&name) {
            let _ = std::fs::remove_dir_all(d.path());
        }
    }
}

/// A view by its name, `chat.number`: one that branched off shows those of
/// the chat it came from.
fn read(home: &Path, id: &str) -> Option<(PathBuf, views::View)> {
    let (chat, view) = id.split_once('.')?;
    if chat.is_empty() || !chat.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return None;
    }
    let d = dir(home, chat);
    let v = views::read(&d, view)?;
    Some((d, v))
}

async fn found(home: &Path, id: String) -> Option<(PathBuf, views::View)> {
    let home = home.to_owned();
    let r = tokio::task::spawn_blocking(move || read(&home, &id)).await;
    r.ok().flatten()
}

async fn its(
    s: &AppState,
    project: &str,
    chat: &str,
    view: &str,
) -> Result<(Arc<Chat>, PathBuf, views::View), ApiError> {
    let c = chats::one(s, project, chat)?;
    let gone = || ApiError::missing("this view is not there any more");
    if !c.shows(view) {
        return Err(gone());
    }
    let (d, v) = found(&s.0.home, view.to_owned()).await.ok_or_else(gone)?;
    Ok((c, d, v))
}

async fn one(
    State(s): State<AppState>,
    UrlPath((id, chat, view)): UrlPath<(String, String, String)>,
) -> ApiResult {
    let (_, _, v) = its(&s, &id, &chat, &view).await?;
    let mut hosts: Vec<String> = ["connectDomains", "resourceDomains", "frameDomains"]
        .iter()
        .flat_map(|k| allowed(&v.ui["csp"][k]))
        .collect();
    hosts.sort();
    hosts.dedup();
    Ok(Json(json!({
        "server": v.server,
        "tool": v.tool,
        "arguments": v.arguments,
        "result": v.result,
        "problem": v.problem,
        "may": v.may,
        "hosts": hosts,
        "border": v.ui["prefersBorder"] != false,
        "clipboard": v.ui["permissions"]["clipboardWrite"].is_object(),
    })))
}

#[derive(Deserialize)]
struct Ask {
    method: String,
    #[serde(default)]
    params: Value,
}

async fn ask(
    State(s): State<AppState>,
    UrlPath((id, chat, view)): UrlPath<(String, String, String)>,
    Json(a): Json<Ask>,
) -> ApiResult {
    let (c, d, v) = its(&s, &id, &chat, &view).await?;
    if a.method == "ui/update-model-context" {
        let name = v.tool["name"].as_str().unwrap_or_default();
        c.context(&view, &v.server, name, context(&a.params));
        return Ok(Json(json!({})));
    }
    if !views::ASKS.contains(&a.method.as_str()) {
        return Err(ApiError::bad(format!(
            "a view may not ask for {}",
            a.method
        )));
    }
    if a.method == "tools/call" {
        let name = a.params["name"].as_str().unwrap_or_default();
        if !v.may.contains_key(name) {
            return Err(ApiError::refused(format!("a view may not use {name:?}")));
        }
    }
    let r = match views::through(&d, &v.server, &a.method, &a.params).await {
        Some(r) => r,
        // No agent has it now, so it is started for this.
        None => {
            let keys = Arc::clone(&s.0.keys);
            bridge::ask(&s.0.home, keys, &v.server, &a.method, &a.params).await
        }
    };
    r.map(Json).map_err(ApiError::bad)
}

/// What a view says of itself, as text for the agent.
fn context(p: &Value) -> String {
    let texts = p["content"].as_array().into_iter().flatten();
    let mut all: Vec<String> = texts
        .filter_map(|c| c["text"].as_str().map(str::to_owned))
        .collect();
    if !p["structuredContent"].is_null() {
        all.push(p["structuredContent"].to_string());
    }
    let mut t = all.join("\n");
    let end = (0..=TOLD.min(t.len()))
        .rev()
        .find(|i| t.is_char_boundary(*i));
    t.truncate(end.unwrap_or(0));
    t
}

/// The hosts a page names, those that are written as a policy takes them. A
/// space or a semicolon in one would add to the policy.
fn allowed(v: &Value) -> Vec<String> {
    let fine = |h: &str| {
        let near = [
            "http://localhost",
            "http://127.0.0.1",
            "ws://localhost",
            "ws://127.0.0.1",
        ];
        let rest = h
            .strip_prefix("https://")
            .or_else(|| h.strip_prefix("wss://"));
        let rest = rest.or_else(|| {
            let it = near.iter().find_map(|n| h.strip_prefix(n))?;
            (it.is_empty() || it.starts_with(':')).then_some("near")
        });
        rest.is_some_and(|r| {
            let name = r.strip_prefix("*.").unwrap_or(r);
            name.starts_with(|c: char| c.is_ascii_alphanumeric())
        }) && h
            .chars()
            .enumerate()
            .all(|(_, c)| c.is_ascii_alphanumeric() || ".-_:/*".contains(c))
            && h.matches('*').count() <= usize::from(h.contains("//*."))
    };
    let all = v.as_array().into_iter().flatten();
    all.filter_map(Value::as_str)
        .filter(|h| h.len() <= 200 && fine(h))
        .take(50)
        .map(str::to_owned)
        .collect()
}

/// What a page may do: run what is written in it and reach the hosts it
/// names. It has no origin, so nothing of the app's or of another page's is
/// within its reach.
fn policy(csp: &Value) -> String {
    let of = |k: &str| allowed(&csp[k]).join(" ");
    let or_none = |k: &str| {
        Some(of(k))
            .filter(|h| !h.is_empty())
            .unwrap_or("'none'".into())
    };
    let from = of("resourceDomains");
    format!(
        "default-src 'none'; script-src 'unsafe-inline' 'wasm-unsafe-eval' blob: {from}; \
         style-src 'unsafe-inline' {from}; img-src data: blob: {from}; font-src data: {from}; \
         media-src data: blob: {from}; worker-src blob:; connect-src {}; frame-src {}; \
         base-uri {}; object-src 'none'; form-action 'none'; webrtc 'block'; \
         sandbox allow-scripts allow-forms",
        or_none("connectDomains"),
        or_none("frameDomains"),
        or_none("baseUriDomains"),
    )
}

async fn page(State(s): State<AppState>, UrlPath(view): UrlPath<String>) -> Response {
    let Some((_, v)) = found(&s.0.home, view).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8".to_owned()),
            (header::CONTENT_SECURITY_POLICY, policy(&v.ui["csp"])),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()),
            (header::REFERRER_POLICY, "no-referrer".into()),
            (header::CACHE_CONTROL, "no-store".into()),
        ],
        plugins::guarded(&v.html),
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_reaches_only_the_hosts_it_names() {
        let p = policy(&Value::Null);
        assert!(
            p.contains("connect-src 'none'; frame-src 'none'; base-uri 'none'"),
            "{p}"
        );
        let good = [
            "https://api.example.com",
            "https://*.example.com",
            "wss://live.example.com:8443",
            "http://localhost:3000",
            "http://127.0.0.1",
        ];
        assert_eq!(allowed(&json!(good)), good);
        for bad in [
            "*",
            "https:",
            "https://",
            "https://*",
            "https://*.*",
            "http://example.com",
            "http://localhost.example.com",
            "data:",
            "'unsafe-eval'",
            "https://a.example; script-src *",
            "https://a.example https://b.example",
            "https://a.example,b",
        ] {
            assert!(allowed(&json!([bad])).is_empty(), "{bad}");
        }
        let p = policy(
            &json!({"connectDomains": ["https://a.example"], "resourceDomains": ["https://b.example"]}),
        );
        assert!(p.contains("connect-src https://a.example;"), "{p}");
        assert!(p.contains("img-src data: blob: https://b.example;"), "{p}");
    }

    #[test]
    fn what_a_view_tells_is_cut() {
        let c = json!({"content": [{"type": "text", "text": "two in the cart"}, {"type": "image"}],
            "structuredContent": {"n": 2}});
        assert_eq!(context(&c), "two in the cart\n{\"n\":2}");
        let long = json!({"content": [{"text": "ä".repeat(TOLD)}]});
        assert_eq!(context(&long).len(), TOLD);
        assert_eq!(context(&json!({})), "");
    }

    #[test]
    fn a_name_leads_nowhere_else() {
        let t = tempfile::tempdir().expect("tmp");
        for bad in [
            "",
            ".",
            "a",
            "a.b",
            "../x.00",
            "..",
            "a/b.00112233445566778899aabbccddeeff",
        ] {
            assert!(read(t.path(), bad).is_none(), "{bad}");
        }
    }
}
