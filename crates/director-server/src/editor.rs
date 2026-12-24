//! What the app's editor asks beside reading and writing a file (parity row
//! O-D02, ADR-063): whether the file changed since, who wrote its lines, and
//! its text put in order by the formatter of its language.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use director_agents::{detect, shim};
use director_connect::Programs;
use director_connect::git::Git;
use director_tools::project_files as files;

use super::*;

/// The largest file the editor opens.
const MAX: u64 = 8 * 1024 * 1024;
/// A formatter that takes longer is not waited for: the file is saved as it is.
const PATIENCE: Duration = Duration::from_secs(20);

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/projects/{id}/files/version", get(version))
        .route("/projects/{id}/files/format", post(format))
        .route("/projects/{id}/git/blame", get(blame))
}

#[derive(Deserialize)]
struct At {
    path: String,
}

/// Which content a file has now, to see whether something else wrote it.
async fn version(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<At>,
) -> ApiResult {
    let root = project(&s, &id)?.repo;
    let bytes = tokio::task::spawn_blocking(move || files::read(&root, &q.path, MAX))
        .await
        .map_err(ApiError::internal)??;
    Ok(Json(json!({
        "size": bytes.len(),
        "sha256": director_tools::sha256_bytes(&bytes),
    })))
}

/// Who wrote each line of a file, as git knows it.
async fn blame(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Query(q): Query<At>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let path = files::entry_path(&q.path)?;
    let programs = Programs::on_path();
    let git = Git {
        programs: &programs,
        repo: &p.repo,
    };
    Ok(Json(json!(git.blame(path).await?)))
}

#[derive(Deserialize)]
struct Format {
    path: String,
    text: String,
}

/// A formatter: its program, and what it is told. All read the text from
/// their input and print the result.
type Formatter = (&'static str, Vec<String>);

/// The formatters for a file, the first one found is used. `at` is the
/// file's whole path: where a formatter looks for the project's style, which
/// for all of these is a file of plain settings. Prettier is not among them,
/// because its settings can be a program.
fn formatters(root: &Path, at: &Path) -> Vec<Formatter> {
    let ext = at
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let shown = at.to_string_lossy();
    let args = |a: &[&str]| a.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
    match ext.as_str() {
        "rs" => {
            let mut a = args(&["--emit", "stdout", "--edition", &edition(root, at)]);
            let style = ["rustfmt.toml", ".rustfmt.toml"];
            if let Some(c) = above(root, at, &style).next() {
                a.extend(["--config-path".to_owned(), c.to_string_lossy().into_owned()]);
            }
            vec![("rustfmt", a)]
        }
        "go" => vec![("gofmt", Vec::new())],
        "py" | "pyi" => vec![
            ("ruff", args(&["format", "--stdin-filename", &shown, "-"])),
            ("black", args(&["-q", "--stdin-filename", &shown, "-"])),
        ],
        "c" | "h" | "cc" | "cpp" | "cxx" | "hpp" | "hh" | "m" | "mm" | "proto" => {
            vec![(
                "clang-format",
                args(&[&format!("--assume-filename={shown}")]),
            )]
        }
        "sh" | "bash" => vec![("shfmt", args(&["-filename", &shown]))],
        "tf" | "tfvars" => vec![("terraform", args(&["fmt", "-"]))],
        _ => Vec::new(),
    }
}

/// Files of these names beside `at` and in the folders above it, the nearest
/// first, down to the project's own folder.
fn above<'a>(
    root: &'a Path,
    at: &'a Path,
    names: &'a [&str],
) -> impl Iterator<Item = PathBuf> + 'a {
    at.ancestors()
        .skip(1)
        .take_while(move |d| d.starts_with(root))
        .flat_map(move |d| names.iter().map(move |n| d.join(n)))
        .filter(|f| f.is_file())
}

/// The Rust edition the file is written in, as the nearest manifest says it.
fn edition(root: &Path, at: &Path) -> String {
    above(root, at, &["Cargo.toml"])
        .filter_map(|m| std::fs::read_to_string(m).ok())
        .find_map(|m| {
            m.lines().find_map(|l| {
                let (key, value) = l.split_once('=')?;
                let year = value.trim().trim_matches('"');
                (key.trim() == "edition"
                    && year.len() == 4
                    && year.bytes().all(|b| b.is_ascii_digit()))
                .then(|| year.to_owned())
            })
        })
        .unwrap_or_else(|| "2021".to_owned())
}

/// The text as the formatter of its language writes it; `text` is null where
/// none is installed. Nothing is written to the project.
async fn format(
    State(s): State<AppState>,
    UrlPath(id): UrlPath<String>,
    Json(b): Json<Format>,
) -> ApiResult {
    let p = project(&s, &id)?;
    let at = files::resolve(&p.repo, files::entry_path(&b.path)?)?;
    // As `at` is written, so that one can be found in the other.
    let root = files::resolve(&p.repo, "")?;
    let found = formatters(&root, &at)
        .into_iter()
        .find_map(|(name, args)| Some((name, detect::which(name)?, args)));
    let Some((name, exe, args)) = found else {
        return Ok(Json(json!({ "text": null })));
    };
    // Not in the project: rustup reads there which toolchain to start, and
    // that can be a program the repository brings.
    let mut cmd = shim::command(&exe, &args);
    cmd.current_dir(&s.0.home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    hide_window(&mut cmd);
    let mut child = cmd
        .spawn()
        .map_err(|e| ApiError::bad(format!("starting {name}: {e}")))?;
    let mut input = child
        .stdin
        .take()
        .ok_or_else(|| ApiError::internal("no input"))?;
    let ran = tokio::time::timeout(PATIENCE, async {
        let give = async {
            // One that stops reading early says why itself.
            let _ = tokio::io::AsyncWriteExt::write_all(&mut input, b.text.as_bytes()).await;
            drop(input);
        };
        tokio::join!(give, child.wait_with_output()).1
    });
    let out = ran
        .await
        .map_err(|_| ApiError::bad(format!("{name} took too long")))?
        .map_err(ApiError::internal)?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        let why = said.lines().find(|l| !l.trim().is_empty());
        return Err(ApiError::bad(format!(
            "{name}: {}",
            why.unwrap_or("it did not say why it failed").trim()
        )));
    }
    let text = String::from_utf8(out.stdout).map_err(ApiError::internal)?;
    if text.is_empty() && !b.text.trim().is_empty() {
        return Err(ApiError::bad(format!("{name} gave nothing back")));
    }
    Ok(Json(json!({ "text": text, "with": name })))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_formatter_gets_the_project_s_style_and_nothing_outside_it() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("app");
        let deep = root.join("crates/one/src");
        std::fs::create_dir_all(&deep).unwrap();
        // Outside the project: not read.
        std::fs::write(tmp.path().join("rustfmt.toml"), "").unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[workspace.package]\nedition = \"2024\"\n",
        )
        .unwrap();
        std::fs::write(
            root.join("crates/one/Cargo.toml"),
            "[package]\nedition.workspace = true\n",
        )
        .unwrap();
        let at = deep.join("lib.rs");
        assert_eq!(edition(&root, &at), "2024");
        let (name, args) = formatters(&root, &at).remove(0);
        assert_eq!((name, args.len()), ("rustfmt", 4), "{args:?}");
        std::fs::write(root.join(".rustfmt.toml"), "").unwrap();
        let args = formatters(&root, &at).remove(0).1;
        assert_eq!(args[5], root.join(".rustfmt.toml").to_string_lossy());

        assert!(formatters(&root, &root.join("a.ts")).is_empty());
        assert!(formatters(&root, &root.join("Makefile")).is_empty());
    }
}
