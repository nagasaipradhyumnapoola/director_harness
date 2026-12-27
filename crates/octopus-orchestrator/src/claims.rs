//! Which files work items say they will change (ADR-054). Items that share
//! one never run at the same time, so their changes cannot collide.

use crate::OrchestratorError;

const MOST: usize = 60;

/// `paths` as they are kept: relative, with `/`, each once.
pub fn clean(paths: &[String]) -> Result<Vec<String>, OrchestratorError> {
    let bad = |p: &str| {
        Err(OrchestratorError::Invalid(format!(
            "`{p}` is not a file or folder of the project"
        )))
    };
    if paths.len() > MOST {
        return Err(OrchestratorError::Invalid(format!(
            "name at most {MOST} files or folders; a folder stands for all in it"
        )));
    }
    let mut out: Vec<String> = Vec::new();
    for p in paths {
        let c = p.trim().replace('\\', "/");
        if c.is_empty() {
            continue;
        }
        if c.len() > 300 || c.starts_with('/') || c.contains(':') || c.contains(char::is_control) {
            return bad(p);
        }
        let parts: Vec<&str> = c.split('/').filter(|s| !matches!(*s, "" | ".")).collect();
        if parts.contains(&"..") {
            return bad(p);
        }
        let c = if parts.is_empty() {
            ".".to_owned()
        } else {
            parts.join("/")
        };
        if !out.contains(&c) {
            out.push(c);
        }
    }
    Ok(out)
}

/// The part of a path before its first pattern, in lower case: two names
/// that differ in case only are one file on Windows and macOS.
fn fixed(p: &str) -> Vec<String> {
    p.split('/')
        .filter(|s| !s.is_empty() && *s != ".")
        .take_while(|s| !s.contains(['*', '?', '[', '{']))
        .map(str::to_lowercase)
        .collect()
}

/// The first two that may name the same file: the same path, or one inside
/// the other. A pattern counts as the whole folder it is in.
pub fn overlap<'a>(a: &'a [String], b: &'a [String]) -> Option<(&'a str, &'a str)> {
    a.iter().find_map(|x| {
        let fx = fixed(x);
        b.iter()
            .find(|y| fx.iter().zip(&fixed(y)).all(|(i, j)| i == j))
            .map(|y| (x.as_str(), y.as_str()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_overlaps_what_is_in_it_and_nothing_beside_it() {
        let v = |p: &[&str]| -> Vec<String> { p.iter().map(|s| (*s).to_owned()).collect() };
        let hit = |a: &[&str], b: &[&str]| {
            let (a, b) = (v(a), v(b));
            assert_eq!(overlap(&a, &b).is_some(), overlap(&b, &a).is_some());
            overlap(&a, &b).is_some()
        };
        assert!(hit(&["src/api"], &["src/api/users.rs"]));
        assert!(hit(&["README.md"], &["docs", "readme.md"]));
        assert!(hit(&["src/*.rs"], &["src/main.rs"]));
        assert!(hit(&["."], &["anything"]));
        assert!(!hit(&["src/api"], &["src/apis"]));
        assert!(!hit(&["src/a.rs", "docs"], &["src/b.rs"]));
        assert!(!hit(&[], &["src"]), "nothing said, nothing known");
    }

    #[test]
    fn only_paths_of_the_project_are_kept() {
        let c = |p: &str| clean(&[p.to_owned()]);
        assert_eq!(c(".\\src\\api\\").expect("ok"), ["src/api"]);
        assert_eq!(c("./").expect("ok"), ["."]);
        for bad in ["../x", "/etc", "C:\\x", "a/../../b", "a\nb"] {
            assert!(c(bad).is_err(), "{bad}");
        }
    }
}
