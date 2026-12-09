//! Trace analysis (spec §24): turns a failing check's output into
//! structured failures, each with its error line and the stack frames that
//! lead to it.
//!
//! Formats: Python tracebacks, pytest, Rust panics, Node/JS stacks, Go
//! panics, Java stacks, and a generic `path:line` fallback. Paths are made
//! workspace-relative; a frame counts as project code only when its file is
//! in the workspace and not in a dependency directory.

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::LazyLock,
};

use director_contracts::{StackFrame, TraceFailure};
use regex::Regex;

/// Most failures kept per check; a test run can report hundreds.
const MAX_FAILURES: usize = 20;
/// Most frames kept per failure (outermost dropped first).
const MAX_FRAMES: usize = 40;
/// Longest symptom kept, in bytes.
const MAX_SYMPTOM: usize = 400;

/// Directories whose files are never the project's own code.
const DEPENDENCY_DIRS: &[&str] = &[
    "site-packages",
    "dist-packages",
    "node_modules",
    ".venv",
    "venv",
    ".tox",
    ".cargo",
    "target",
    "vendor",
    "__pypackages__",
];

macro_rules! re {
    ($name:ident, $pat:literal) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new($pat).expect("static regex"));
    };
}

re!(
    PY_FRAME,
    r#"^\s*File "(?P<path>[^"]+)", line (?P<line>\d+)(?:, in (?P<func>.+))?$"#
);
re!(
    PY_ERROR,
    r"^(?P<type>[A-Za-z_][\w.]*(?:Error|Exception|Exit|Interrupt|Warning|Failure)|AssertionError|StopIteration|KeyError)(?::\s?(?P<msg>.*))?$"
);
re!(PYTEST_SECTION, r"^_{3,} (?P<name>.+?) _{3,}$");
re!(
    PYTEST_FRAME,
    r"^(?P<path>[^\s:][^:]*\.py):(?P<line>\d+): (?:in (?P<func>\S+)|(?P<type>[A-Za-z_][\w.]*))\s*$"
);
re!(PYTEST_E, r"^E\s{2,}(?P<msg>.+)$");
re!(
    RUST_PANIC,
    r"panicked at (?P<path>[^:\s]+\.rs):(?P<line>\d+):\d+:?(?: (?P<msg>.+))?$"
);
re!(
    RUST_BT,
    r"^\s+at (?:\./)?(?P<path>[^:\s]+\.rs):(?P<line>\d+):\d+$"
);
re!(RUST_BT_FN, r"^\s*\d+: (?P<func>\S+)$");
re!(
    NODE_AT,
    r"^\s+at (?:(?P<func>[^(]+?) \()?(?:file://)?(?P<path>[^()\s]+?):(?P<line>\d+):\d+\)?$"
);
re!(
    NODE_ERROR,
    r"^(?:Uncaught )?(?P<type>[A-Z]\w*(?:Error|Exception))(?::\s?(?P<msg>.*))?$"
);
re!(
    GO_FILE,
    r"^\s+(?P<path>\S+\.go):(?P<line>\d+)(?: \+0x[0-9a-f]+)?$"
);
re!(GO_PANIC, r"^panic: (?P<msg>.+)$");
re!(
    JAVA_AT,
    r"^\s+at (?P<func>[\w$.<>]+)\((?P<file>[\w$-]+\.(?:java|kt|scala)):(?P<line>\d+)\)$"
);
re!(
    JAVA_ERROR,
    r"^(?:Exception in thread \S+ )?(?P<type>(?:[a-z_$][\w$]*\.)+[A-Z][\w$]*(?:Error|Exception))(?::\s?(?P<msg>.*))?$"
);
re!(
    GENERIC,
    r"(?P<path>[\w./\\-]*[\w-]\.[A-Za-z]{1,6}):(?P<line>\d+)"
);

/// Parses `output` (stdout and stderr of a check) run in `root`.
pub fn parse(output: &str, root: &Path) -> Vec<TraceFailure> {
    let mut paths = PathCache::new(root);
    let lines: Vec<&str> = output.lines().map(|l| l.trim_end_matches('\r')).collect();
    let mut found = Vec::new();
    for parser in [python, pytest, rust, node, go, java] {
        found.extend(parser(&lines, &mut paths));
    }
    if found.is_empty() {
        found.extend(generic(&lines, &mut paths));
    }
    for f in &mut found {
        f.symptom = clip(&f.symptom);
        if f.frames.len() > MAX_FRAMES {
            f.frames.drain(..f.frames.len() - MAX_FRAMES);
        }
        f.frames.dedup();
    }
    dedup_failures(&mut found);
    found.truncate(MAX_FAILURES);
    found
}

/// A stable key for "the same failure": error type, where it surfaced in
/// the project (file and function, not line: edits move lines) and the
/// error text with numbers removed.
pub fn signature(f: &TraceFailure) -> String {
    let place = f.innermost_project_frame().map_or_else(String::new, |fr| {
        format!("{}#{}", fr.path, fr.function.as_deref().unwrap_or(""))
    });
    let text: String = f
        .symptom
        .chars()
        .map(|c| if c.is_ascii_digit() { '0' } else { c })
        .collect();
    format!(
        "{}|{place}|{}",
        f.error_type.as_deref().unwrap_or(""),
        text.trim()
    )
}

fn clip(s: &str) -> String {
    let s = s.trim();
    if s.len() <= MAX_SYMPTOM {
        return s.to_owned();
    }
    let mut end = MAX_SYMPTOM;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}...", &s[..end])
}

/// The same failure printed twice (pytest prints a summary line, chained
/// exceptions repeat frames): keep the first, richest one.
fn dedup_failures(found: &mut Vec<TraceFailure>) {
    let mut seen = std::collections::HashSet::new();
    found.retain(|f| seen.insert((f.symptom.clone(), f.frames.last().cloned())));
}

/// Resolves printed paths to workspace-relative ones, once per path.
struct PathCache {
    root: PathBuf,
    canonical_root: Option<PathBuf>,
    cache: HashMap<String, (String, bool)>,
    by_name: Option<HashMap<String, Vec<String>>>,
}

impl PathCache {
    fn new(root: &Path) -> Self {
        Self {
            root: root.to_owned(),
            canonical_root: root.canonicalize().ok(),
            cache: HashMap::new(),
            by_name: None,
        }
    }

    /// `(display path, in project)`.
    fn resolve(&mut self, raw: &str) -> (String, bool) {
        if let Some(hit) = self.cache.get(raw) {
            return hit.clone();
        }
        let hit = self.lookup(raw);
        self.cache.insert(raw.to_owned(), hit.clone());
        hit
    }

    fn lookup(&self, raw: &str) -> (String, bool) {
        let raw_clean = raw.trim().trim_start_matches("./");
        let p = Path::new(raw_clean);
        let rel: Option<PathBuf> = if p.is_absolute() {
            [Some(&self.root), self.canonical_root.as_ref()]
                .into_iter()
                .flatten()
                .find_map(|r| strip_prefix_ci(p, r))
        } else {
            Some(p.to_owned())
        };
        let Some(rel) = rel else {
            return (raw.to_owned(), false);
        };
        let shown = rel.to_string_lossy().replace('\\', "/");
        let exists = self.root.join(&rel).is_file();
        let dependency = shown.split('/').any(|part| DEPENDENCY_DIRS.contains(&part));
        (shown, exists && !dependency)
    }

    /// Java prints file names only. Resolves one to its path if exactly one
    /// project file has that name.
    fn by_file_name(&mut self, name: &str) -> Option<String> {
        let root = self.root.clone();
        let index = self.by_name.get_or_insert_with(|| {
            let mut m: HashMap<String, Vec<String>> = HashMap::new();
            for e in ignore::WalkBuilder::new(&root)
                .require_git(false)
                .build()
                .filter_map(Result::ok)
                .filter(|e| e.file_type().is_some_and(|t| t.is_file()))
                .take(50_000)
            {
                if let (Some(n), Ok(rel)) = (e.file_name().to_str(), e.path().strip_prefix(&root)) {
                    m.entry(n.to_owned())
                        .or_default()
                        .push(rel.to_string_lossy().replace('\\', "/"));
                }
            }
            m
        });
        match index.get(name).map(Vec::as_slice) {
            Some([one]) => Some(one.clone()),
            _ => None,
        }
    }

    fn frame(&mut self, raw: &str, line: &str, func: Option<&str>) -> StackFrame {
        let (path, in_project) = self.resolve(raw);
        StackFrame {
            path,
            line: line.parse().unwrap_or(0),
            function: func
                .map(str::trim)
                .filter(|f| !f.is_empty() && *f != "<module>" && *f != "<anonymous>")
                .map(str::to_owned),
            in_project,
        }
    }
}

/// `strip_prefix`, case-insensitive on Windows. Compares whole path
/// components, so case folding (which can change a string's length) never
/// produces an offset into the original.
fn strip_prefix_ci(p: &Path, root: &Path) -> Option<PathBuf> {
    if let Ok(rel) = p.strip_prefix(root) {
        return Some(rel.to_owned());
    }
    if !cfg!(windows) {
        return None;
    }
    let fold = |c: std::path::Component<'_>| {
        let s = c.as_os_str().to_string_lossy().to_lowercase();
        s.strip_prefix(r"\\?\")
            .map_or_else(|| s.clone(), str::to_owned)
    };
    let mut rest = p.components();
    for r in root.components() {
        if fold(rest.next()?) != fold(r) {
            return None;
        }
    }
    Some(rest.as_path().to_owned())
}

fn python(lines: &[&str], paths: &mut PathCache) -> Vec<TraceFailure> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if !lines[i]
            .trim_start()
            .starts_with("Traceback (most recent call last)")
        {
            i += 1;
            continue;
        }
        let mut frames = Vec::new();
        i += 1;
        while i < lines.len() {
            let l = lines[i];
            if let Some(c) = PY_FRAME.captures(l) {
                frames.push(paths.frame(
                    &c["path"],
                    &c["line"],
                    c.name("func").map(|m| m.as_str()),
                ));
            } else if !l.starts_with(' ') && !l.trim().is_empty() {
                break;
            }
            i += 1;
        }
        let (symptom, error_type) = match lines.get(i).and_then(|l| PY_ERROR.captures(l.trim())) {
            Some(c) => (lines[i].trim().to_owned(), Some(c["type"].to_owned())),
            None => (lines.get(i).map_or("", |l| l.trim()).to_owned(), None),
        };
        out.push(TraceFailure {
            symptom,
            error_type,
            frames,
        });
    }
    out
}

fn pytest(lines: &[&str], paths: &mut PathCache) -> Vec<TraceFailure> {
    let mut out = Vec::new();
    let mut current: Option<TraceFailure> = None;
    let flush = |cur: &mut Option<TraceFailure>, out: &mut Vec<TraceFailure>| {
        if let Some(f) = cur.take() {
            if !f.frames.is_empty() || !f.symptom.is_empty() {
                out.push(f);
            }
        }
    };
    for l in lines {
        if let Some(c) = PYTEST_SECTION.captures(l) {
            flush(&mut current, &mut out);
            let name = &c["name"];
            if name.contains("summary") || name.contains("captured") || name.starts_with("warnings")
            {
                continue;
            }
            current = Some(TraceFailure {
                symptom: String::new(),
                error_type: None,
                frames: Vec::new(),
            });
            continue;
        }
        let Some(f) = current.as_mut() else { continue };
        if let Some(c) = PYTEST_FRAME.captures(l) {
            let frame = paths.frame(&c["path"], &c["line"], c.name("func").map(|m| m.as_str()));
            if let Some(t) = c.name("type") {
                f.error_type.get_or_insert_with(|| t.as_str().to_owned());
                // `path:line: Type` repeats the innermost frame without its
                // function; keep the function from the `in func` line.
                if f.frames
                    .last()
                    .is_some_and(|last| last.path == frame.path && last.line == frame.line)
                {
                    continue;
                }
            }
            f.frames.push(frame);
        } else if let Some(c) = PYTEST_E.captures(l) {
            if f.symptom.is_empty() {
                c["msg"].trim().clone_into(&mut f.symptom);
                if f.error_type.is_none() {
                    f.error_type = PY_ERROR
                        .captures(c["msg"].trim())
                        .map(|m| m["type"].to_owned());
                }
            }
        }
    }
    flush(&mut current, &mut out);
    out
}

fn rust(lines: &[&str], paths: &mut PathCache) -> Vec<TraceFailure> {
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let Some(c) = RUST_PANIC.captures(l) else {
            continue;
        };
        let symptom = c.name("msg").map_or_else(
            || lines.get(i + 1).map_or("", |n| n.trim()).to_owned(),
            |m| m.as_str().to_owned(),
        );
        // A backtrace, if printed, lists the innermost frame first.
        let mut frames = Vec::new();
        let mut func: Option<String> = None;
        for b in lines.iter().skip(i + 1).take(200) {
            if let Some(f) = RUST_BT_FN.captures(b) {
                func = Some(f["func"].to_owned());
            } else if let Some(f) = RUST_BT.captures(b) {
                let fr = paths.frame(&f["path"], &f["line"], func.as_deref());
                if fr.in_project {
                    frames.push(fr);
                }
            } else if b.contains("panicked at") {
                break;
            }
        }
        frames.reverse();
        let site = paths.frame(&c["path"], &c["line"], None);
        if frames
            .last()
            .is_none_or(|f| f.path != site.path || f.line != site.line)
        {
            frames.push(site);
        }
        out.push(TraceFailure {
            symptom,
            error_type: Some("panic".into()),
            frames,
        });
    }
    out
}

fn node(lines: &[&str], paths: &mut PathCache) -> Vec<TraceFailure> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if !NODE_AT.is_match(lines[i]) {
            i += 1;
            continue;
        }
        // The error line is the closest one above the `at` run.
        let head = lines[..i]
            .iter()
            .rev()
            .take(5)
            .map(|l| l.trim())
            .find(|l| NODE_ERROR.is_match(l));
        let mut frames = Vec::new();
        while i < lines.len() {
            let Some(c) = NODE_AT.captures(lines[i]) else {
                break;
            };
            if !c["path"].starts_with("node:") && !c["path"].starts_with("internal/") {
                frames.push(paths.frame(
                    &c["path"],
                    &c["line"],
                    c.name("func").map(|m| m.as_str()),
                ));
            }
            i += 1;
        }
        frames.reverse();
        let error_type = head
            .and_then(|h| NODE_ERROR.captures(h))
            .map(|c| c["type"].to_owned());
        out.push(TraceFailure {
            symptom: head.unwrap_or_default().to_owned(),
            error_type,
            frames,
        });
    }
    out
}

fn go(lines: &[&str], paths: &mut PathCache) -> Vec<TraceFailure> {
    let Some(start) = lines.iter().position(|l| GO_PANIC.is_match(l)) else {
        return Vec::new();
    };
    let symptom = lines[start].trim().to_owned();
    let mut frames = Vec::new();
    for (j, l) in lines.iter().enumerate().skip(start + 1) {
        if let Some(c) = GO_FILE.captures(l) {
            let func = lines[j - 1].trim().split('(').next().map(str::to_owned);
            frames.push(paths.frame(&c["path"], &c["line"], func.as_deref()));
        }
    }
    frames.reverse();
    vec![TraceFailure {
        symptom,
        error_type: Some("panic".into()),
        frames,
    }]
}

fn java(lines: &[&str], paths: &mut PathCache) -> Vec<TraceFailure> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let Some(head) = JAVA_ERROR.captures(lines[i].trim()) else {
            i += 1;
            continue;
        };
        let symptom = lines[i].trim().to_owned();
        let error_type = head["type"].rsplit('.').next().map(str::to_owned);
        let mut frames = Vec::new();
        i += 1;
        while i < lines.len() {
            let Some(c) = JAVA_AT.captures(lines[i]) else {
                break;
            };
            let func = c["func"].rsplit('.').next().map(str::to_owned);
            let frame = match paths.by_file_name(&c["file"]) {
                Some(p) => paths.frame(&p, &c["line"], func.as_deref()),
                None => StackFrame {
                    path: c["file"].to_owned(),
                    line: c["line"].parse().unwrap_or(0),
                    function: func,
                    in_project: false,
                },
            };
            frames.push(frame);
            i += 1;
        }
        if frames.is_empty() {
            continue;
        }
        frames.reverse();
        out.push(TraceFailure {
            symptom,
            error_type,
            frames,
        });
    }
    out
}

/// No recognised format: project `path:line` mentions, in order, and the
/// last line that reads like an error.
fn generic(lines: &[&str], paths: &mut PathCache) -> Vec<TraceFailure> {
    let mut frames = Vec::new();
    for l in lines {
        for c in GENERIC.captures_iter(l) {
            let f = paths.frame(&c["path"], &c["line"], None);
            if f.in_project {
                frames.push(f);
            }
        }
    }
    let symptom = lines
        .iter()
        .rev()
        .map(|l| l.trim())
        .find(|l| {
            let low = l.to_lowercase();
            low.contains("error") || low.contains("fail") || low.contains("panic")
        })
        .or_else(|| lines.iter().rev().map(|l| l.trim()).find(|l| !l.is_empty()))
        .unwrap_or_default()
        .to_owned();
    if frames.is_empty() && symptom.is_empty() {
        return Vec::new();
    }
    vec![TraceFailure {
        symptom,
        error_type: None,
        frames,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(files: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().expect("tmp");
        for f in files {
            let p = dir.path().join(f);
            std::fs::create_dir_all(p.parent().expect("parent")).expect("mkdir");
            std::fs::write(p, "x").expect("write");
        }
        dir
    }

    fn places(f: &TraceFailure) -> Vec<(String, u32, bool)> {
        f.frames
            .iter()
            .map(|x| (x.path.clone(), x.line, x.in_project))
            .collect()
    }

    #[test]
    fn python_traceback() {
        let dir = project(&["app/util.py", "app/report.py"]);
        let abs = dir.path().join("app").join("util.py");
        let out = format!(
            "Traceback (most recent call last):\n  File \"app/report.py\", line 9, in render\n    return pad(n)\n  File \"{}\", line 3, in pad\n    return \" \" * width + s\n  File \"/usr/lib/python3.12/site-packages/x.py\", line 1, in y\nTypeError: can only concatenate str (not \"int\") to str\n",
            abs.display()
        );
        let f = parse(&out, dir.path());
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].error_type.as_deref(), Some("TypeError"));
        assert!(f[0].symptom.starts_with("TypeError: can only"));
        assert_eq!(
            places(&f[0])[..2],
            [
                ("app/report.py".into(), 9, true),
                ("app/util.py".into(), 3, true)
            ]
        );
        assert!(
            !f[0].frames[2].in_project,
            "dependencies are not project code"
        );
        let inner = f[0].innermost_project_frame().expect("frame");
        assert_eq!(
            (inner.path.as_str(), inner.function.as_deref()),
            ("app/util.py", Some("pad"))
        );
    }

    #[test]
    fn pytest_long_and_short() {
        let dir = project(&["tests/test_report.py", "app/util.py"]);
        let out = "\
=================================== FAILURES ===================================
________________________________ test_render ________________________________

    def test_render():
>       assert render(3) == '   x'

tests/test_report.py:5: in test_render
    assert render(3) == '   x'
app/util.py:3: in pad
    return ' ' * width + s
E   TypeError: can only concatenate str (not \"int\") to str

app/util.py:3: TypeError
=========================== short test summary info ============================
FAILED tests/test_report.py::test_render - TypeError: can only concatenate
1 failed in 0.02s
";
        let f = parse(out, dir.path());
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0].error_type.as_deref(), Some("TypeError"));
        assert!(
            f[0].symptom.starts_with("TypeError: can only"),
            "{}",
            f[0].symptom
        );
        assert_eq!(
            places(&f[0]),
            [
                ("tests/test_report.py".into(), 5, true),
                ("app/util.py".into(), 3, true)
            ]
        );
    }

    #[test]
    fn rust_panic_with_and_without_backtrace() {
        let dir = project(&["src/lib.rs", "src/fmt.rs"]);
        let out = "thread 'tests::pads' panicked at src/fmt.rs:12:9:\nattempt to subtract with overflow\n";
        let f = parse(out, dir.path());
        assert_eq!(f[0].symptom, "attempt to subtract with overflow");
        assert_eq!(places(&f[0]), [("src/fmt.rs".into(), 12, true)]);

        let bt = "thread 'main' panicked at src/fmt.rs:12:9:\noverflow\nstack backtrace:\n   0: core::panicking::panic\n             at /rustc/abc/library/core/src/panicking.rs:1:1\n   1: app::fmt::pad\n             at ./src/fmt.rs:12:9\n   2: app::render\n             at ./src/lib.rs:40:5\n";
        let f = parse(bt, dir.path());
        assert_eq!(
            places(&f[0]),
            [
                ("src/lib.rs".into(), 40, true),
                ("src/fmt.rs".into(), 12, true)
            ]
        );
        assert_eq!(f[0].frames[1].function.as_deref(), Some("app::fmt::pad"));
    }

    #[test]
    fn node_stack() {
        let dir = project(&["src/util.js", "test/report.test.js"]);
        let out = "TypeError: Cannot read properties of undefined (reading 'length')\n    at pad (src/util.js:4:12)\n    at Object.<anonymous> (test/report.test.js:8:3)\n    at Module._compile (node:internal/modules/cjs/loader:1256:14)\n";
        let f = parse(out, dir.path());
        assert_eq!(f[0].error_type.as_deref(), Some("TypeError"));
        assert_eq!(
            places(&f[0]),
            [
                ("test/report.test.js".into(), 8, true),
                ("src/util.js".into(), 4, true)
            ]
        );
    }

    #[test]
    fn go_and_java() {
        let dir = project(&["util/pad.go", "src/main/java/app/Util.java"]);
        let go = "panic: runtime error: index out of range [3] with length 3\n\ngoroutine 1 [running]:\nmain.pad(...)\n\tutil/pad.go:7 +0x1d\nmain.main()\n\tmain.go:3 +0x18\n";
        let f = parse(go, dir.path());
        assert_eq!(
            f[0].frames.last().map(|x| x.path.as_str()),
            Some("util/pad.go")
        );
        let java = "Exception in thread \"main\" java.lang.NullPointerException: boom\n\tat app.Util.pad(Util.java:14)\n\tat app.Main.main(Main.java:3)\n";
        let f = parse(java, dir.path());
        assert_eq!(f[0].error_type.as_deref(), Some("NullPointerException"));
        let inner = f[0].innermost_project_frame().expect("frame");
        assert_eq!(
            (inner.path.as_str(), inner.line),
            ("src/main/java/app/Util.java", 14)
        );
    }

    #[test]
    fn generic_fallback_and_signature() {
        let dir = project(&["lib/core.c"]);
        let f = parse(
            "lib/core.c:88: error: expected ';'\nmake: *** [all] Error 1\n",
            dir.path(),
        );
        assert_eq!(places(&f[0]), [("lib/core.c".into(), 88, true)]);
        assert_eq!(f[0].symptom, "make: *** [all] Error 1");
        // Lines and numbers move between rounds; the signature does not.
        let mut a = f[0].clone();
        a.frames[0].line = 90;
        a.symptom = "make: *** [all] Error 2".into();
        assert_eq!(signature(&a), signature(&f[0]));
        assert!(parse("", dir.path()).is_empty());
    }

    #[test]
    fn paths_whose_case_folding_changes_length_do_not_panic() {
        let dir = project(&["a.py"]);
        // `İ` lowercases to two characters; check output is repository-controlled.
        let out = "Traceback (most recent call last):\n  File \"C:\\İİİİ\\x\\a.py\", line 1, in f\nValueError: x\n";
        let f = parse(out, dir.path());
        assert!(!f[0].frames[0].in_project);
        #[cfg(windows)]
        {
            let root = Path::new(r"C:\Users\Me\Repo");
            assert_eq!(
                strip_prefix_ci(Path::new(r"c:\users\me\repo\app\u.py"), root),
                Some(PathBuf::from(r"app\u.py"))
            );
            assert_eq!(
                strip_prefix_ci(Path::new(r"\\?\C:\USERS\me\Repo\u.py"), root),
                Some(PathBuf::from("u.py"))
            );
            assert_eq!(strip_prefix_ci(Path::new(r"C:\İİ\Repo\u.py"), root), None);
        }
    }
}
