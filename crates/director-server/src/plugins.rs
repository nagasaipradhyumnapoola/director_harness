//! Plugins over the API (row O-J05). A plugin's page is shown in a frame
//! with an origin of its own: it has neither the app's token nor its
//! storage, its policy keeps it from talking to anything but its own files,
//! and what it wants of Director it asks the app for.

use director_core::{catalogs, plugins};

use super::*;

/// What a page can call, and how it can look like the app.
const SCRIPT: &str = include_str!("plugin/director.js");
const STYLE: &str = include_str!("plugin/director.css");

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/plugins", get(list))
        .route("/plugins/look", post(look))
        .route("/plugins/add", post(add))
        .route("/plugins/{id}/on", post(turn))
        .route("/plugins/{id}/back", post(back))
        .route("/plugins/{id}/remove", post(remove))
        .route("/plugin-catalogs", get(listed).post(add_catalog))
        .route("/plugin-catalogs/refresh", post(refresh))
        .route("/plugin-catalogs/remove", post(remove_catalog))
        .route("/plugin-catalogs/newer", post(newer))
}

/// How often the catalogs are looked at, in seconds.
const EACH: u64 = 24 * 60 * 60;

/// Looks for newer versions of plugins once a day, as the user chose.
pub(super) async fn work_on(s: AppState) {
    loop {
        tokio::time::sleep(Duration::from_secs(10 * 60)).await;
        // Out of reach today is no news. The app sees what is new when it
        // asks for the plugins the next time.
        let _ = work(&s, |home| {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let due = catalogs::all(home)?
                .iter()
                .any(|c| now.saturating_sub(c.read) > EACH);
            if due {
                catalogs::keep_new(home)?;
            }
            Ok(())
        })
        .await;
    }
}

/// The catalogs, what is newer in them, and what happens then.
fn catalogs_of(home: &Path) -> Result<Value, String> {
    Ok(json!({
        "catalogs": catalogs::all(home)?,
        "updates": catalogs::updates(home)?,
        "newer": catalogs::newer(home),
    }))
}

async fn listed(State(s): State<AppState>) -> ApiResult {
    work(&s, catalogs_of).await.map(Json)
}

#[derive(Deserialize)]
struct NewCatalog {
    url: String,
    #[serde(default)]
    at: String,
}

async fn add_catalog(State(s): State<AppState>, Json(c): Json<NewCatalog>) -> ApiResult {
    work(&s, move |home| {
        catalogs::add(home, &c.url, &c.at)?;
        catalogs_of(home)
    })
    .await
    .map(Json)
}

#[derive(Deserialize)]
struct Which {
    url: Option<String>,
}

async fn refresh(State(s): State<AppState>, Json(w): Json<Which>) -> ApiResult {
    work(&s, move |home| {
        catalogs::refresh(home, w.url.as_deref())?;
        catalogs_of(home)
    })
    .await
    .map(Json)
}

async fn remove_catalog(State(s): State<AppState>, Json(w): Json<Which>) -> ApiResult {
    work(&s, move |home| {
        catalogs::remove(home, w.url.as_deref().unwrap_or_default())?;
        catalogs_of(home)
    })
    .await
    .map(Json)
}

#[derive(Deserialize)]
struct HowNewer {
    newer: catalogs::Newer,
}

async fn newer(State(s): State<AppState>, Json(h): Json<HowNewer>) -> ApiResult {
    work(&s, move |home| {
        catalogs::set_newer(home, h.newer)?;
        catalogs_of(home)
    })
    .await
    .map(Json)
}

/// A frame cannot send the token, so its address holds a key nobody can
/// guess, which gives the plugin's own files and nothing else.
pub(super) fn open_routes() -> Router<AppState> {
    Router::new().route("/plugin/{key}/{*path}", get(file))
}

fn keys(s: &AppState) -> std::sync::MutexGuard<'_, HashMap<String, String>> {
    s.0.plugins
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Before anything of a page runs. WebRTC is the one way out that no policy
/// of today's browsers shuts.
const FIRST: &str = "<script>for (const k of ['RTCPeerConnection', \
'webkitRTCPeerConnection', 'WebTransport']) delete window[k];</script>";

/// Puts [`FIRST`] behind the doctype, without which a page looks different.
pub(super) fn guarded(html: &str) -> String {
    let start = html.trim_start_matches('\u{feff}').trim_start();
    let begins = start
        .get(..9)
        .is_some_and(|s| s.eq_ignore_ascii_case("<!doctype"));
    let at = if begins {
        start.find('>').map_or(0, |i| i + 1)
    } else {
        0
    };
    format!("{}{FIRST}{}", &start[..at], &start[at..])
}

/// The key of a plugin for as long as this server runs.
fn key(s: &AppState, id: &str) -> Result<String, ApiError> {
    if let Some(k) = keys(s).get(id) {
        return Ok(k.clone());
    }
    let mut raw = [0u8; 24];
    getrandom::fill(&mut raw).map_err(ApiError::internal)?;
    let k: String = raw.iter().map(|b| format!("{b:02x}")).collect();
    Ok(keys(s).entry(id.to_owned()).or_insert(k).clone())
}

async fn work<T: Send + 'static>(
    s: &AppState,
    f: impl FnOnce(&Path) -> Result<T, String> + Send + 'static,
) -> Result<T, ApiError> {
    let home = s.0.home.clone();
    tokio::task::spawn_blocking(move || f(&home))
        .await
        .map_err(ApiError::internal)?
        .map_err(ApiError::bad)
}

async fn list(State(s): State<AppState>) -> ApiResult {
    let all = work(&s, |home| {
        let all = plugins::all(home)?.into_iter();
        Ok(all
            .map(|p| {
                // Read here, so that the app needs no second look for them.
                let m = p.manifest.iter().filter(|_| p.on);
                let themes: Vec<Value> = m
                    .flat_map(|m| &m.themes)
                    .filter_map(|t| {
                        let text = std::fs::read(plugins::file(home, &p.id, t)?).ok()?;
                        Some(json!({"file": t, "text": String::from_utf8_lossy(&text)}))
                    })
                    .collect();
                (p, themes)
            })
            .collect::<Vec<_>>())
    })
    .await?;
    let mut out = Vec::new();
    for (p, themes) in all {
        let key = p.on.then(|| key(&s, &p.id)).transpose()?;
        let mut v = serde_json::to_value(&p).map_err(ApiError::internal)?;
        v["key"] = json!(key);
        v["looks"] = json!(themes);
        out.push(v);
    }
    Ok(Json(json!(out)))
}

#[derive(Deserialize)]
struct From {
    /// A folder or a Git address.
    #[serde(default)]
    from: String,
    /// Else what a catalog lists under this id.
    id: Option<String>,
    catalog: Option<String>,
}

async fn look(State(s): State<AppState>, Json(f): Json<From>) -> ApiResult {
    let l = work(&s, move |home| match &f.id {
        Some(id) => catalogs::look(home, id, f.catalog.as_deref(), None),
        None => plugins::look(home, &f.from),
    })
    .await?;
    serde_json::to_value(l)
        .map(Json)
        .map_err(ApiError::internal)
}

#[derive(Deserialize)]
struct Seen {
    digest: String,
}

async fn add(State(s): State<AppState>, Json(d): Json<Seen>) -> ApiResult {
    let p = work(&s, move |home| plugins::add(home, &d.digest)).await?;
    serde_json::to_value(p)
        .map(Json)
        .map_err(ApiError::internal)
}

#[derive(Deserialize)]
struct On {
    on: bool,
}

async fn turn(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(o): Json<On>,
) -> ApiResult {
    if !o.on {
        // A page of it that is still open gets nothing more.
        keys(&s).remove(&id);
    }
    let p = work(&s, move |home| plugins::set_on(home, &id, o.on)).await?;
    serde_json::to_value(p)
        .map(Json)
        .map_err(ApiError::internal)
}

async fn back(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    let p = work(&s, move |home| plugins::back(home, &id)).await?;
    serde_json::to_value(p)
        .map(Json)
        .map_err(ApiError::internal)
}

async fn remove(State(s): State<AppState>, UrlPath(id): UrlPath<String>) -> ApiResult {
    keys(&s).remove(&id);
    work(&s, move |home| plugins::remove(home, &id)).await?;
    Ok(Json(json!({ "removed": true })))
}

fn kind(path: &str) -> &'static str {
    let end = path.rsplit('.').next().unwrap_or_default();
    match end.to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "woff2" => "font/woff2",
        "wasm" => "application/wasm",
        "txt" | "md" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

async fn file(
    State(s): State<AppState>,
    UrlPath((given, path)): UrlPath<(String, String)>,
    headers: HeaderMap,
) -> Response {
    let id = keys(&s)
        .iter()
        .find(|(_, k)| same(k.as_bytes(), given.as_bytes()))
        .map(|(id, _)| id.clone());
    let Some(id) = id else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let name = path.rsplit('/').next().unwrap_or_default();
    let bytes = match name {
        "director.js" => SCRIPT.as_bytes().to_vec(),
        "director.css" => STYLE.as_bytes().to_vec(),
        _ => {
            let p = path.clone();
            let read = work(&s, move |home| {
                let f = plugins::file(home, &id, &p).ok_or("no such file")?;
                std::fs::read(f).map_err(|e| e.to_string())
            });
            match read.await {
                Ok(b) if kind(&path).starts_with("text/html") => {
                    guarded(&String::from_utf8_lossy(&b)).into_bytes()
                }
                Ok(b) => b,
                Err(_) => return StatusCode::NOT_FOUND.into_response(),
            }
        }
    };
    // Checked already: it is the address this server listens on.
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok());
    let own = format!(
        "http://{}/api/v1/plugin/{given}/",
        host.unwrap_or("127.0.0.1")
    );
    let policy = format!(
        "default-src 'none'; script-src {own} 'unsafe-inline' 'wasm-unsafe-eval'; \
         style-src {own} 'unsafe-inline'; img-src {own} data: blob:; font-src {own} data:; \
         connect-src {own}; media-src {own} blob:; worker-src blob:; form-action 'none'; \
         base-uri 'none'; webrtc 'block'; sandbox allow-scripts allow-forms"
    );
    (
        [
            (header::CONTENT_TYPE, kind(&path).to_owned()),
            (header::CONTENT_SECURITY_POLICY, policy),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".into()),
            (header::REFERRER_POLICY, "no-referrer".into()),
            // Another version may be there the next time.
            (header::CACHE_CONTROL, "no-store".into()),
            // The page has an origin of its own, which is none; without
            // this it could not load its own modules.
            (header::ACCESS_CONTROL_ALLOW_ORIGIN, "*".into()),
        ],
        bytes,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_begins_without_a_way_out() {
        let g = guarded("\u{feff}\n<!DOCTYPE html>\n<p>x");
        assert_eq!(g, format!("<!DOCTYPE html>{FIRST}\n<p>x"));
        assert_eq!(guarded("<p>x"), format!("{FIRST}<p>x"));
        assert_eq!(guarded(""), FIRST);
        assert_eq!(guarded("<!doctype"), format!("{FIRST}<!doctype"));
    }

    #[test]
    fn what_a_page_loads_has_its_kind() {
        assert_eq!(kind("web/Index.HTML"), "text/html; charset=utf-8");
        assert_eq!(kind("a.b/x.mjs"), "text/javascript; charset=utf-8");
        assert_eq!(kind("LICENSE"), "application/octet-stream");
    }
}
