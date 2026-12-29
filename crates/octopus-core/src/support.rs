//! What Octopus says about itself when something goes wrong (ADR-058): a
//! short log of its own errors, and a report made of it that a user can
//! read and send. Tasks, chats, files, terminals and keys are in neither.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use octopus_contracts::managed::Managed;
use octopus_tools::SecretEnv;
use regex::{Captures, Regex};

/// The log is started anew at this size; one older part is kept.
const FULL: u64 = 512 * 1024;
const LONGEST_LINE: usize = 2000;
/// Lines of the log in a report.
const LAST: usize = 200;

pub fn log_file(home: &Path) -> PathBuf {
    home.join("server").join("log.txt")
}

/// Adds a line. What cannot be written is lost: a log must not be what
/// stops the program.
pub fn log(home: &Path, what: &str) {
    let file = log_file(home);
    if std::fs::metadata(&file).is_ok_and(|m| m.len() > FULL) {
        let _ = std::fs::rename(&file, file.with_extension("old.txt"));
    }
    let one: String = scrub(home, what)
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(LONGEST_LINE)
        .collect();
    let line = format!("{} {one}\n", chrono::Utc::now().format("%FT%TZ"));
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&file)
        .and_then(|mut f| f.write_all(line.as_bytes()));
}

/// Also logs where the program broke, before it says so as usual.
pub fn log_panics(home: &Path) {
    let home = home.to_owned();
    let usual = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        log(&home, &format!("broke: {p}"));
        usual(p);
    }));
}

/// Keys are ASCII, and `(?-u)` says so: with the letters of every language
/// in each `\w`, repeated as often as here, this one pattern took 14 MB.
static KEYS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?ix-u)
        \b(sk|pk|rk)[-_][a-z0-9_-]{12,} | \bgh[a-z]_[a-z0-9]{20,} | \bgithub_pat_\w{20,}
        | \bglpat-[\w-]{16,} | \bxox[a-z]-[\w-]{10,} | \bxapp-[\w-]{10,} | \bAKIA[0-9A-Z]{12,}
        | \bAIza[\w-]{20,} | \blin_api_\w{16,} | \beyJ[\w-]{16,}(\.[\w-]+)* | \b\d{8,10}:[\w-]{30,}
        | \b[a-f0-9]{40,}\b | \b(bearer|basic)(?u:\s)+[\w.~+/=-]{8,}",
    )
    .ok()
});
/// `token=…`, `"client_secret": "…"`, `DB_PASSWORD: …`, `api key is …`: the
/// name stays, whatever comes before and after the word in it.
static NAMED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r#"(?ix)
        ([\w.-]*(?:api[_\ -]?key|token|secret|passw(?:or)?d|passphrase|credential)[\w.-]*["']?\s*)
        (?: ([=:]\s*) (?: (")[^"\n]*"? | (')[^'\n]*'? | [^\s"',;&]+ )
          | (is\s+["']?)[^\s"',;&]{6,} )"#,
    )
    .ok()
});
static MAIL: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"[\w.+-]+@[\w-]+(\.[\w-]+)+").ok());
/// Who asks, and what for, in an address: `https://user:key@host/path?q`.
static ADDRESS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r#"\b([a-z][a-z0-9+.-]*://)([^\s/@"']*@)?([^\s?#"']*)([?#][^\s"')]*)?"#).ok()
});

/// Each way a program may write a path.
fn written(p: &str) -> Vec<String> {
    let p = p
        .strip_prefix(r"\\?\")
        .unwrap_or(p)
        .trim_end_matches(['/', '\\']);
    let mut all = vec![
        p.replace('/', "\\").replace('\\', "\\\\"),
        p.replace('/', "\\"),
        p.replace('\\', "/"),
    ];
    // Git Bash writes `C:\x` as `/c/x`.
    if let Some((drive, rest)) = p.split_once(':').filter(|(d, _)| d.len() == 1) {
        all.push(format!(
            "/{}{}",
            drive.to_lowercase(),
            rest.replace('\\', "/")
        ));
    }
    all
}

/// `text` without what says who the user is, what they work on and what
/// they sign in with. It cannot know everything: a report is shown before
/// it is sent.
pub fn scrub(home: &Path, text: &str) -> String {
    let mut out = secrets().redact(text);
    let mut places: Vec<(String, String)> = Vec::new();
    for (i, p) in crate::home::projects(home).iter().enumerate() {
        let name = format!("[project {}]", i + 1);
        places.extend(
            written(&p.repo.to_string_lossy())
                .into_iter()
                .map(|w| (w, name.clone())),
        );
    }
    let user_home = ["USERPROFILE", "HOME"]
        .iter()
        .filter_map(|k| std::env::var(k).ok())
        .filter(|h| h.len() > 3);
    for h in user_home {
        places.extend(written(&h).into_iter().map(|w| (w, "~".to_owned())));
    }
    places.sort_by_key(|(w, _)| std::cmp::Reverse(w.len()));
    for (w, name) in &places {
        if let Ok(r) = Regex::new(&format!("(?i){}", regex::escape(w))) {
            out = r.replace_all(&out, regex::NoExpand(name)).into_owned();
        }
    }
    if let Some(r) = ADDRESS.as_ref() {
        out = r
            .replace_all(&out, |c: &Captures<'_>| {
                let asked = if c.get(4).is_some() { "?…" } else { "" };
                format!("{}{}{asked}", &c[1], &c[3])
            })
            .into_owned();
    }
    for (r, with) in [
        (&NAMED, "${1}${2}${3}${4}${5}[hidden]${3}${4}"),
        (&KEYS, "[hidden]"),
        (&MAIL, "[email]"),
    ] {
        // An address may be in any language, which takes 1 MB to know.
        if std::ptr::eq(r, &MAIL) && !out.contains('@') {
            continue;
        }
        match r.as_ref() {
            Some(r) => out = r.replace_all(&out, with).into_owned(),
            // Without the pattern nothing can be called safe.
            None => return "[hidden]".to_owned(),
        }
    }
    for k in ["USERNAME", "USER"] {
        let name = std::env::var(k).unwrap_or_default();
        if name.len() < 3 || name.eq_ignore_ascii_case("root") {
            continue;
        }
        if let Ok(r) = Regex::new(&format!(r"(?i)\b{}\b", regex::escape(&name))) {
            out = r.replace_all(&out, "[user]").into_owned();
        }
    }
    out
}

/// The values of this process's variables that are named like secrets.
fn secrets() -> SecretEnv {
    let named = std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .filter(|(k, v)| octopus_tools::is_secret_env(k) && v.trim().len() >= 8)
        .collect();
    SecretEnv::new(named).unwrap_or_default()
}

/// A report of this install for whoever helps with it, as text that the
/// user reads first. `facts` are what the caller knows, one a line.
pub fn report(home: &Path, version: &str, facts: &[(String, String)]) -> String {
    let mut t = String::from(
        "Octopus report\n\
         Tasks, chats, files, terminals and keys are not in here. Names of files may be, in an\n\
         error: read it before you send it.\n\n",
    );
    let mut say = |k: &str, v: &str| {
        let _ = writeln!(t, "{k}: {v}");
    };
    say("Octopus", version);
    say(
        "System",
        &format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
    );
    say("Projects", &crate::home::projects(home).len().to_string());
    match Managed::now() {
        Ok(m) if m.is_empty() => say("Administrator's policy", "none"),
        Ok(m) => say(
            "Administrator's policy",
            &serde_json::to_string(&Managed { contact: None, ..m }).unwrap_or_default(),
        ),
        Err(e) => say("Administrator's policy", &e),
    }
    for (k, v) in facts {
        say(k, v);
    }
    let mut lines = Vec::new();
    for f in [log_file(home).with_extension("old.txt"), log_file(home)] {
        if let Ok(b) = std::fs::read(&f) {
            lines.extend(String::from_utf8_lossy(&b).lines().map(str::to_owned));
        }
    }
    let from = lines.len().saturating_sub(LAST);
    let _ = writeln!(
        t,
        "\nLog, last {} of {} lines:",
        lines.len() - from,
        lines.len()
    );
    for l in &lines[from..] {
        let _ = writeln!(t, "{l}");
    }
    scrub(home, &t)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn what_tells_who_and_with_what_is_taken_out() {
        let tmp = tempfile::tempdir().unwrap();
        let s = |t: &str| scrub(tmp.path(), t);
        for (text, want) in [
            ("no `git` on PATH", "no `git` on PATH"),
            ("asked jo.doe@mail.example.org twice", "asked [email] twice"),
            (
                "GET https://me:pw@api.example.com/v1/x?key=abc failed",
                "GET https://api.example.com/v1/x?… failed",
            ),
            ("api_key=abcdef123 refused", "api_key=[hidden] refused"),
            (r#"{"token": "abcdef123"}"#, r#"{"token": "[hidden]"}"#),
            ("access_token=ab1 refused", "access_token=[hidden] refused"),
            (
                r#""client_secret": "two words, one", "x": 1"#,
                r#""client_secret": "[hidden]", "x": 1"#,
            ),
            ("DB_PASSWORD='a b' sh", "DB_PASSWORD='[hidden]' sh"),
            ("GITHUB_TOKEN: abc", "GITHUB_TOKEN: [hidden]"),
            (
                "aws_secret_access_key=ab/c+d",
                "aws_secret_access_key=[hidden]",
            ),
            ("password=\"cut off", "password=\"[hidden]\""),
            ("the api key is abcdef123.", "the api key is [hidden]"),
            ("the token is bad", "the token is bad"),
            ("used sk-test-abcdefghijklmnop", "used [hidden]"),
            (
                "Authorization: Bearer abc.def.ghi",
                "Authorization: [hidden]",
            ),
            // Any space a page may have put there, and any case.
            ("sent BEARER\u{a0}abcdefgh12 on", "sent [hidden] on"),
            (
                "schlüssel sk-abcdefghijklmn für é",
                "schlüssel [hidden] für é",
            ),
            ("asked zoë@müller.example twice", "asked [email] twice"),
        ] {
            assert_eq!(s(text), want);
        }
        let key = ["USERPROFILE", "HOME"];
        let h = key.iter().find_map(|k| std::env::var(k).ok()).unwrap();
        if h.len() > 3 {
            for w in written(&h) {
                assert_eq!(s(&format!("at {w}/x.rs")), "at ~/x.rs");
            }
        }
    }

    #[test]
    fn the_log_is_bounded_and_the_report_ends_with_it() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("server")).unwrap();
        std::fs::write(log_file(tmp.path()), vec![b'x'; FULL as usize + 1]).unwrap();
        log(tmp.path(), "first\nline token=abcdef123");
        let now = std::fs::read_to_string(log_file(tmp.path())).unwrap();
        assert_eq!(now.lines().count(), 1);
        assert!(now.ends_with("first line token=[hidden]\n"), "{now}");
        let r = report(tmp.path(), "1.2.3", &[("Agents".into(), "claude".into())]);
        assert!(r.contains("Octopus: 1.2.3\n") && r.contains("Agents: claude\n"));
        assert!(r.ends_with(&now), "{r}");
    }
}
