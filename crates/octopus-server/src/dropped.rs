//! Files dropped or pasted onto a terminal (row O-C04). The program in it
//! takes a path, and the browser does not tell where a file came from, or it
//! never was one, as a screenshot. So it is kept beside Octopus's own files,
//! never in the project, and the terminal is given its path.

use std::path::{Path, PathBuf};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path as UrlPath, Query, State};
use axum::routing::post;
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::json;

use super::{ApiError, ApiResult, AppState, files, terminal};

/// How long what was given to a terminal that is gone is kept.
const KEPT: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const LONGEST_NAME: usize = 80;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/projects/{id}/terminals/{terminal}/dropped",
            // Counted as it arrives instead.
            post(take).layer(DefaultBodyLimit::disable()),
        )
        .route(
            "/projects/{id}/chats/{chat}/dropped",
            post(take_for).layer(DefaultBodyLimit::disable()),
        )
}

/// The same for a chat: the message names it by its path.
async fn take_for(
    State(s): State<AppState>,
    UrlPath((id, chat)): UrlPath<(String, String)>,
    Query(q): Query<Named>,
    body: Body,
) -> ApiResult {
    super::chats::one(&s, &id, &chat)?;
    let path = keep_for(&s, &chat, &q.name, body).await?;
    Ok(Json(json!({ "path": path })))
}

/// Whether a file is one that was given to this chat.
pub(super) fn is_of(s: &AppState, chat: &str, file: &str) -> bool {
    let its = s.0.home.join("dropped").join(chat);
    let real = |p: &Path| std::fs::canonicalize(p).ok();
    match (real(&its), real(Path::new(file))) {
        (Some(its), Some(f)) => f.is_file() && f.starts_with(its),
        _ => false,
    }
}

#[derive(Deserialize)]
struct Named {
    name: String,
}

async fn take(
    State(s): State<AppState>,
    UrlPath((id, term)): UrlPath<(String, String)>,
    Query(q): Query<Named>,
    body: Body,
) -> ApiResult {
    terminal::owned(&s, &id, &term)?;
    let info = s.0.terminals.info(&term)?;
    if !info.running {
        return Err(ApiError::bad("nothing runs in that terminal any more"));
    }
    let (path, windows) = keep(&s, &info, &q.name, body).await?;
    let shell = info.kind != "agent";
    Ok(Json(
        json!({ "text": typed(&path, windows, shell), "path": path }),
    ))
}

/// Keeps a file where the program of a terminal finds it. Its path there,
/// and whether that is one of Windows.
pub(super) async fn keep(
    s: &AppState,
    info: &octopus_terminal::Info,
    name: &str,
    body: Body,
) -> Result<(String, bool), ApiError> {
    let term = &info.id;
    let name = named(name)?;
    let path = if let Some(h) = &info.host {
        let to = format!(".octopus/dropped/{term}/{name}");
        files::store_there(s, h, None, &to, false, body).await?.0
    } else {
        here(s, term, &name, body).await?
    };
    let inside = info.kind == terminal::WSL || info.inside.is_some();
    Ok(match terminal::in_wsl(&path).filter(|_| inside) {
        Some(there) => (there, false),
        None => (path, cfg!(windows) && info.host.is_none()),
    })
}

/// The same for a chat, whose agent runs on this computer.
pub(super) async fn keep_for(
    s: &AppState,
    chat: &str,
    name: &str,
    body: Body,
) -> Result<String, ApiError> {
    here(s, chat, &named(name)?, body).await
}

fn named(name: &str) -> Result<String, ApiError> {
    let mut raw = [0u8; 4];
    getrandom::fill(&mut raw).map_err(ApiError::internal)?;
    Ok(format!("{:08x}-{}", u32::from_ne_bytes(raw), safe(name)))
}

async fn here(s: &AppState, whose: &str, name: &str, body: Body) -> Result<String, ApiError> {
    let root = s.0.home.join("dropped");
    std::fs::create_dir_all(&root).map_err(ApiError::internal)?;
    let mut there: Vec<String> = s.0.terminals.list().into_iter().map(|t| t.id).collect();
    there.extend(super::chats::heads(s).into_iter().map(|h| h.about.id));
    sweep(&root, &there);
    let to = format!("{whose}/{name}");
    files::store_here(&root, &to, false, None, body, files::MAX_THERE).await?;
    Ok(terminal::plain(&root.join(whose).join(name))
        .to_string_lossy()
        .into_owned())
}

/// The file's own name, without what a shell or a system reads something
/// into. It goes behind other characters, so it is never `NUL` or `-rf`.
fn safe(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '-'
            }
        })
        .collect();
    // The end says what it is.
    let skip = clean.chars().count().saturating_sub(LONGEST_NAME);
    let clean: String = clean.chars().skip(skip).collect();
    let clean = clean.trim_matches(['.', '-']);
    if clean.is_empty() {
        "file".into()
    } else {
        clean.into()
    }
}

/// The path as it is typed: one word for a shell. An agent gets it as it is
/// where it can, since not all of them take the quotes off.
fn typed(path: &str, windows: bool, shell: bool) -> String {
    let plain = |c: char| c.is_alphanumeric() || "/._-".contains(c);
    if windows {
        // Git Bash would read a backslash outside quotes as something else.
        if shell || path.contains(' ') {
            format!("\"{path}\"")
        } else {
            path.into()
        }
    } else if path.chars().all(plain) {
        path.into()
    } else {
        format!("'{}'", path.replace('\'', r"'\''"))
    }
}

/// Removes what was given to terminals that are long gone.
fn sweep(root: &Path, there: &[String]) {
    let old = |p: &PathBuf| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .is_ok_and(|t| t.elapsed().is_ok_and(|a| a > KEPT))
    };
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        // A folder itself, not what a link in its place leads to.
        if e.file_type().is_ok_and(|t| t.is_dir()) && !there.contains(&name) && old(&e.path()) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_name_is_only_a_name() {
        for (given, want) in [
            ("shot 1.png", "shot-1.png"),
            ("../../etc/passwd", "passwd"),
            (r"C:\x\$(calc).png", "calc-.png"),
            ("a\"b`c'd\n.txt", "a-b-c-d-.txt"),
            ("Übersicht.pdf", "Übersicht.pdf"),
            ("..", "file"),
            ("", "file"),
        ] {
            assert_eq!(safe(given), want, "{given}");
        }
        let long = safe(&format!("{}.png", "x".repeat(300)));
        assert_eq!((long.len(), long.ends_with(".png")), (LONGEST_NAME, true));
    }

    #[test]
    fn a_path_is_typed_as_one_word() {
        for (path, windows, shell, want) in [
            ("/home/me/a.png", false, true, "/home/me/a.png"),
            (
                "/home/it's me/a.png",
                false,
                false,
                r"'/home/it'\''s me/a.png'",
            ),
            (r"C:\Users\me\a.png", true, false, r"C:\Users\me\a.png"),
            (r"C:\Users\me\a.png", true, true, "\"C:\\Users\\me\\a.png\""),
            (
                r"C:\Users\m e\a.png",
                true,
                false,
                "\"C:\\Users\\m e\\a.png\"",
            ),
        ] {
            assert_eq!(typed(path, windows, shell), want);
        }
    }

    #[test]
    fn only_what_a_gone_terminal_had_is_removed_and_only_when_old() {
        let tmp = tempfile::tempdir().expect("tmp");
        let old = std::time::SystemTime::now() - KEPT * 2;
        for (name, aged) in [("gone", true), ("open", true), ("new", false)] {
            let d = tmp.path().join(name);
            std::fs::create_dir(&d).expect("mkdir");
            if aged {
                age(&d, old);
            }
        }
        sweep(tmp.path(), &["open".into()]);
        let left = |n: &str| tmp.path().join(n).exists();
        assert!(!left("gone") && left("open") && left("new"));
    }

    fn age(dir: &Path, to: std::time::SystemTime) {
        let mut o = std::fs::File::options();
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            // FILE_WRITE_ATTRIBUTES, FILE_FLAG_BACKUP_SEMANTICS: a folder.
            o.access_mode(0x100).custom_flags(0x0200_0000);
        }
        #[cfg(not(windows))]
        o.read(true);
        o.open(dir).expect("open").set_modified(to).expect("time");
    }
}
