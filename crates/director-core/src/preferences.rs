//! The user's choices for the app as a file they can keep with their
//! dotfiles: `settings.json` in Director's home (ADR-096).
//!
//! It is JSON with comments and trailing commas, one name a line. A change
//! touches only the value it is about: comments, order and everything that
//! Director does not know stay as they are. What the names mean is the app's
//! business; secrets, accounts and permissions are never in it.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde::Serialize;
use serde_json::Value;

pub const FILE: &str = "settings.json";
const MOST_BYTES: u64 = 1024 * 1024;

/// Two changes at once would each lose the other's.
static ONE: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Default, Serialize)]
pub struct Preferences {
    pub path: PathBuf,
    /// Whether there is a file with something in it.
    pub exists: bool,
    pub values: BTreeMap<String, Value>,
    /// Why the file cannot be read. It has no values then.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

struct Entry {
    name: String,
    /// `null` for what is no text, number or yes and no.
    value: Value,
    key: usize,
    span: Range<usize>,
}

struct Parsed {
    entries: Vec<Entry>,
    /// Whether a comma follows the last one.
    comma: bool,
    /// Where the closing brace is.
    end: usize,
}

struct Scan<'a> {
    text: &'a str,
    at: usize,
}

impl Scan<'_> {
    fn wrong<T>(&self, what: &str) -> Result<T, String> {
        let line = self.text[..self.at].matches('\n').count() + 1;
        Err(format!("line {line}: {what}"))
    }
    fn rest(&self) -> &str {
        &self.text[self.at..]
    }
    fn next(&self) -> Option<char> {
        self.rest().chars().next()
    }
    /// Over spaces and comments.
    fn skip(&mut self) -> Result<(), String> {
        loop {
            let r = self.rest();
            let blank = r.len()
                - r.trim_start_matches([' ', '\t', '\r', '\n', '\u{feff}'])
                    .len();
            self.at += blank;
            let r = self.rest();
            if r.starts_with("//") {
                self.at += r.find('\n').unwrap_or(r.len());
            } else if r.starts_with("/*") {
                match r.find("*/") {
                    Some(n) => self.at += n + 2,
                    None => return self.wrong("this comment has no end"),
                }
            } else if blank == 0 {
                return Ok(());
            }
        }
    }
    fn take(&mut self, c: char) -> bool {
        let is = self.next() == Some(c);
        if is {
            self.at += c.len_utf8();
        }
        is
    }
    fn string(&mut self) -> Result<Range<usize>, String> {
        let from = self.at;
        if !self.take('"') {
            return self.wrong("a name or a text begins with a quotation mark");
        }
        while let Some(c) = self.next() {
            match c {
                '"' => {
                    self.at += 1;
                    return Ok(from..self.at);
                }
                '\n' => break,
                '\\' => {
                    self.at += 1;
                    self.at += self.next().map_or(0, char::len_utf8);
                }
                _ => self.at += c.len_utf8(),
            }
        }
        self.wrong("this text has no end")
    }
    /// A value of any kind, however deep.
    fn value(&mut self) -> Result<Range<usize>, String> {
        let from = self.at;
        match self.next() {
            Some('"') => return self.string(),
            Some('{' | '[') => {
                let mut open = 0usize;
                loop {
                    self.skip()?;
                    match self.next() {
                        None => return self.wrong("a bracket is not closed"),
                        Some('"') => {
                            self.string()?;
                            continue;
                        }
                        Some('{' | '[') => open += 1,
                        Some('}' | ']') => open -= 1,
                        Some(_) => {}
                    }
                    self.at += self.next().map_or(0, char::len_utf8);
                    if open == 0 {
                        return Ok(from..self.at);
                    }
                }
            }
            _ => {}
        }
        let r = self.rest();
        let ends = |c: char| c.is_whitespace() || matches!(c, ',' | '}' | ']' | '/' | ':');
        self.at += r.find(ends).unwrap_or(r.len());
        if self.at == from {
            return self.wrong("a value is missing");
        }
        Ok(from..self.at)
    }
}

fn parse(text: &str) -> Result<Parsed, String> {
    let mut s = Scan { text, at: 0 };
    s.skip()?;
    if !s.take('{') {
        return s.wrong("the file begins with {");
    }
    let mut p = Parsed {
        entries: Vec::new(),
        comma: true,
        end: 0,
    };
    loop {
        s.skip()?;
        p.end = s.at;
        if s.take('}') {
            break;
        }
        if s.next().is_none() {
            return s.wrong("the last } is missing");
        }
        if !p.comma {
            return s.wrong("a comma is missing before this");
        }
        let key = s.string()?;
        let Ok(name) = serde_json::from_str::<String>(&text[key.clone()]) else {
            return s.wrong("this name cannot be read");
        };
        s.skip()?;
        if !s.take(':') {
            return s.wrong("a : is missing after the name");
        }
        s.skip()?;
        let deep = matches!(s.next(), Some('{' | '['));
        let span = s.value()?;
        let value = if deep {
            Value::Null
        } else {
            match serde_json::from_str(&text[span.clone()]) {
                Ok(v) => v,
                Err(_) => {
                    s.at = span.start;
                    return s.wrong(&format!("{} is not a value", &text[span]));
                }
            }
        };
        p.entries.push(Entry {
            name,
            value,
            key: key.start,
            span,
        });
        s.skip()?;
        p.comma = s.take(',');
    }
    s.skip()?;
    if s.next().is_some() {
        return s.wrong("there is something after the last }");
    }
    Ok(p)
}

/// The text with `name` set to `value`, and all else as it was.
fn with(text: &str, name: &str, value: &Value) -> Result<String, String> {
    let said = value.to_string();
    if text
        .trim_matches(['\u{feff}', ' ', '\t', '\r', '\n'])
        .is_empty()
    {
        return Ok(format!("{{\n  {}: {said}\n}}\n", Value::from(name)));
    }
    let p = parse(text)?;
    let mut out = text.to_owned();
    // Of two with one name the last counts, as everywhere in JSON.
    if let Some(e) = p.entries.iter().rfind(|e| e.name == name) {
        out.replace_range(e.span.clone(), &said);
        return Ok(out);
    }
    let line = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let last = p.entries.last();
    let indent = last
        .map(|e| {
            let start = text[..e.key].rfind('\n').map_or(0, |n| n + 1);
            &text[start..e.key]
        })
        .filter(|i| !i.is_empty() && i.trim().is_empty())
        .unwrap_or("  ");
    let before = text[..p.end].trim_end().len();
    let mut new = format!("{line}{indent}{}: {said}", Value::from(name));
    if last.is_some() && p.comma {
        new.push(',');
    }
    if !text[before..p.end].contains('\n') {
        new.push_str(line);
    }
    out.insert_str(before, &new);
    if let Some(e) = last.filter(|_| !p.comma) {
        out.insert(e.span.end, ',');
    }
    Ok(out)
}

/// The file itself, behind any links to it: a dotfile manager's link stays.
fn behind(path: PathBuf) -> PathBuf {
    let mut at = path;
    for _ in 0..16 {
        let Ok(to) = std::fs::read_link(&at) else {
            break;
        };
        at = match at.parent() {
            Some(p) => p.join(to),
            None => to,
        };
    }
    at
}

fn text(path: &Path) -> Result<Option<String>, String> {
    match std::fs::metadata(path) {
        Ok(m) if !m.is_file() => return Err("it is not a file".into()),
        Ok(m) if m.len() > MOST_BYTES => return Err("it is too large".into()),
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    }
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
            Err("it is not text in UTF-8".into())
        }
        Err(e) => Err(e.to_string()),
    }
}

pub fn read(home: &Path) -> Preferences {
    let path = home.join(FILE);
    let mut p = Preferences {
        path: path.clone(),
        ..Preferences::default()
    };
    match text(&behind(path)) {
        Ok(None) => {}
        Ok(Some(t))
            if t.trim_matches(['\u{feff}', ' ', '\t', '\r', '\n'])
                .is_empty() => {}
        Ok(Some(t)) => {
            p.exists = true;
            match parse(&t) {
                Ok(f) => p.values = f.entries.into_iter().map(|e| (e.name, e.value)).collect(),
                Err(e) => p.problem = Some(e),
            }
        }
        Err(e) => {
            p.exists = true;
            p.problem = Some(e);
        }
    }
    p
}

/// Sets some of them. A file with a mistake is left alone.
pub fn set(home: &Path, changes: &BTreeMap<String, Value>) -> Result<Preferences, String> {
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    for (name, v) in changes {
        let fine = !name.is_empty()
            && name.len() <= 100
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'));
        if !fine {
            return Err(format!("{name:?} is not the name of a setting"));
        }
        let small = match v {
            Value::String(s) => s.len() <= 1000,
            Value::Number(_) | Value::Bool(_) => true,
            _ => false,
        };
        if !small {
            return Err(format!(
                "{name}: a value is a short text, a number, true or false"
            ));
        }
    }
    let path = behind(home.join(FILE));
    let was = text(&path)?;
    let mut now = was.clone().unwrap_or_default();
    for (name, v) in changes {
        now = with(&now, name, v)?;
    }
    if was.as_deref() != Some(now.as_str()) && !changes.is_empty() {
        write(&path, &now)?;
    }
    Ok(read(home))
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    let old = std::fs::metadata(path).ok().map(|m| m.permissions());
    // A rename would replace it all the same.
    if old.as_ref().is_some_and(|p| p.readonly()) {
        return Err("the file may only be read".into());
    }
    let dir = path.parent().ok_or("it has no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let part = path.with_extension("json.part");
    let done = std::fs::write(&part, text)
        .and_then(|()| match old {
            Some(p) => std::fs::set_permissions(&part, p),
            None => Ok(()),
        })
        .and_then(|()| std::fs::rename(&part, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    done.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn one(name: &str, v: Value) -> BTreeMap<String, Value> {
        BTreeMap::from([(name.to_owned(), v)])
    }

    #[test]
    fn a_change_touches_its_own_value_only() {
        let was = "{\n\t// How it looks.\n\t\"a\": \"x\", /* one */\n\t\"other\": {\"deep\": [1, \"}\"]},\n\n\t\"b\": 1 // last\n}\n";
        let now = with(was, "a", &json!("say \"hi\"")).expect("a");
        assert_eq!(now, was.replace("\"x\"", "\"say \\\"hi\\\"\""));
        let now = with(was, "c", &json!(true)).expect("c");
        assert_eq!(
            now,
            was.replace("\"b\": 1 // last", "\"b\": 1, // last\n\t\"c\": true")
        );
        let p = parse(&now).expect("it can be read");
        let names: Vec<_> = p.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["a", "other", "b", "c"]);
        assert_eq!(p.entries[1].value, Value::Null);
    }

    #[test]
    fn it_fits_in_however_the_file_is_written() {
        for (was, now) in [
            ("", "{\n  \"a\": 1\n}\n"),
            ("\u{feff}\r\n", "{\n  \"a\": 1\n}\n"),
            ("{}", "{\n  \"a\": 1\n}"),
            ("{\n}\n", "{\n  \"a\": 1\n}\n"),
            ("{ // none\n}", "{ // none\n  \"a\": 1\n}"),
            ("{\"b\": 2}", "{\"b\": 2,\n  \"a\": 1\n}"),
            (
                "{\r\n    \"b\": 2,\r\n}\r\n",
                "{\r\n    \"b\": 2,\r\n    \"a\": 1,\r\n}\r\n",
            ),
            ("{\"a\": 5, \"a\": 6}", "{\"a\": 5, \"a\": 1}"),
        ] {
            assert_eq!(with(was, "a", &json!(1)).expect(was), now);
            parse(now).expect(now);
        }
    }

    #[test]
    fn a_mistake_is_named_and_nothing_is_written() {
        for (text, line) in [
            ("{\n\"a\": 1\n\"b\": 2}", "line 3: a comma"),
            ("{\n\"a\": yes}", "line 2: yes is not"),
            ("{\"a\": 1", "line 1: the last }"),
            ("{\"a\"\n1}", "line 2: a : is"),
            ("{} x", "line 1: there is something"),
            ("{\"a\": [1}", "line 1:"),
            ("{\"a\": \"x\n}", "line 1: this text"),
            ("/* ", "line 1: this comment"),
            ("[]", "line 1: the file begins"),
            ("{,}", "line 1: a name"),
        ] {
            let t = tempfile::tempdir().expect("tmp");
            std::fs::write(t.path().join(FILE), text).expect("write");
            let p = read(t.path());
            let e = p.problem.unwrap_or_default();
            assert!(p.exists && e.starts_with(line), "{text}: {e}");
            set(t.path(), &one("a", json!(2))).expect_err("it is left alone");
            let still = std::fs::read_to_string(t.path().join(FILE)).expect("read");
            assert_eq!(still, text);
        }
    }

    #[test]
    fn it_is_made_when_there_is_something_to_keep() {
        let t = tempfile::tempdir().expect("tmp");
        let home = t.path().join("home");
        let p = read(&home);
        assert!(!p.exists && p.problem.is_none());
        set(&home, &BTreeMap::new()).expect("nothing");
        assert!(!home.join(FILE).exists());
        let p = set(&home, &one("editor.vim", json!(true))).expect("set");
        assert_eq!(p.values, one("editor.vim", json!(true)));
        for bad in [json!(null), json!([1]), json!("x".repeat(2000))] {
            set(&home, &one("a", bad)).expect_err("no such value");
        }
        set(&home, &one("a b", json!(1))).expect_err("no such name");

        let f = home.join(FILE);
        let mut may = std::fs::metadata(&f).expect("meta").permissions();
        may.set_readonly(true);
        std::fs::set_permissions(&f, may.clone()).expect("read only");
        set(&home, &one("editor.vim", json!(false))).expect_err("read only");
        #[allow(clippy::permissions_set_readonly_false)]
        may.set_readonly(false);
        std::fs::set_permissions(&f, may).expect("as before");
        assert_eq!(read(&home).values["editor.vim"], true);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_it_stays() {
        let t = tempfile::tempdir().expect("tmp");
        let (home, dots) = (t.path().join("home"), t.path().join("dots"));
        std::fs::create_dir_all(&home).expect("dir");
        std::os::unix::fs::symlink("../dots/director.json", home.join(FILE)).expect("link");
        set(&home, &one("a", json!(1))).expect("through the link");
        assert!(home.join(FILE).is_symlink());
        assert!(dots.join("director.json").is_file());
        assert_eq!(read(&home).values["a"], 1);
    }
}
