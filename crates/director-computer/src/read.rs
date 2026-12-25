//! What a window is to somebody who cannot see it: lines, in which all that
//! can be used has a name such as e12.

use std::collections::HashMap;

use serde::Deserialize;

/// The longest text of one line.
const TEXT: usize = 400;

/// One part of a window, as a helper tells it.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Node {
    /// Which child of which child it is, from the window on.
    pub path: Vec<i64>,
    pub role: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default)]
    pub state: Vec<String>,
    /// What can be done with it.
    #[serde(default)]
    pub acts: Vec<String>,
}

/// How a window is read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Way {
    /// Only what can be used.
    pub usable: bool,
    /// Only what changed since the last time.
    pub delta: bool,
    /// Only what has this in it, and what that is in.
    pub find: Option<String>,
    /// The app's menus instead of the window (macOS).
    pub menus: bool,
}

type Key = (Vec<i64>, String, Option<String>);

/// What was read of one window, and the names that were given out for it.
#[derive(Debug, Default)]
pub struct Tree {
    of: HashMap<Key, u32>,
    nodes: HashMap<u32, Key>,
    last: u32,
    /// The whole window, as it was last read.
    before: Option<Vec<String>>,
}

/// What a name stands for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    pub path: Vec<i64>,
    pub role: String,
    pub name: Option<String>,
}

fn short(s: &str) -> String {
    let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= TEXT {
        return one;
    }
    one.chars().take(TEXT).chain("…".chars()).collect()
}

impl Tree {
    fn call(&mut self, n: &Node) -> u32 {
        let key = (n.path.clone(), n.role.clone(), n.name.clone());
        if let Some(i) = self.of.get(&key) {
            return *i;
        }
        self.last += 1;
        self.nodes.insert(self.last, key.clone());
        self.of.insert(key, self.last);
        self.last
    }

    pub fn was_read(&self) -> bool {
        self.before.is_some()
    }

    pub fn node(&self, name: &str) -> Option<Named> {
        let n = name.trim().trim_start_matches('@').strip_prefix('e')?;
        let (path, role, name) = self.nodes.get(&n.parse().ok()?)?.clone();
        Some(Named { path, role, name })
    }

    fn line(&mut self, n: &Node) -> String {
        let mut s = n.role.clone();
        if let Some(name) = &n.name {
            s += &format!(" {:?}", short(name));
        }
        if let Some(v) = &n.value {
            s += &format!(": {:?}", short(v));
        }
        if !n.acts.is_empty() {
            s += &format!(" [e{}]", self.call(n));
        }
        if !n.state.is_empty() {
            s += &format!(" ({})", n.state.join(", "));
        }
        s
    }

    /// The window as lines. What says nothing and does nothing is left out,
    /// and what is in it moves up.
    pub fn lines(&mut self, nodes: &[Node], how: &Way) -> Vec<String> {
        // Each line with how deep it is among the lines that are shown, and
        // whether it can be used.
        let mut out: Vec<(usize, String, bool)> = Vec::new();
        let mut above: Vec<Vec<i64>> = Vec::new();
        for n in nodes {
            while above.last().is_some_and(|a| !n.path.starts_with(a)) {
                above.pop();
            }
            let tells = !n.acts.is_empty() || n.name.is_some() || n.value.is_some();
            if !tells {
                continue;
            }
            // The words of a button are its name already.
            if n.role == "text" && n.acts.is_empty() {
                let up = &n.path[..n.path.len().saturating_sub(1)];
                let says = nodes.iter().find(|p| p.path == up);
                if says.is_some_and(|p| p.name.is_some() && p.name == n.name) {
                    continue;
                }
            }
            let line = self.line(n);
            out.push((above.len(), line, !n.acts.is_empty()));
            above.push(n.path.clone());
        }
        let written = |out: &[(usize, String, bool)]| -> Vec<String> {
            out.iter()
                .map(|(d, l, _)| format!("{}{l}", "  ".repeat(*d)))
                .collect()
        };
        // The menus are not the window.
        let before = if how.menus {
            None
        } else {
            self.before.replace(written(&out))
        };
        if how.usable {
            out.retain(|(.., can)| *can);
        }
        if let Some(what) = &how.find {
            let what = what.to_lowercase();
            let mut keep = vec![false; out.len()];
            for i in 0..out.len() {
                if !out[i].1.to_lowercase().contains(&what) {
                    continue;
                }
                keep[i] = true;
                let mut depth = out[i].0;
                for j in (0..i).rev() {
                    if out[j].0 < depth {
                        depth = out[j].0;
                        keep[j] = true;
                    }
                }
            }
            let mut k = keep.into_iter();
            out.retain(|_| k.next().unwrap_or(false));
        }
        let all = written(&out);
        match before {
            Some(b) if how.delta && how.find.is_none() && !how.usable => news(&b, &all),
            _ => all,
        }
    }
}

/// What went and what came, each once.
fn news(before: &[String], now: &[String]) -> Vec<String> {
    let count = |l: &[String]| {
        let mut m: HashMap<String, usize> = HashMap::new();
        for x in l {
            *m.entry(x.trim_start().to_owned()).or_default() += 1;
        }
        m
    };
    let differ = |a: &[String], mut b: HashMap<String, usize>, sign: &str| {
        a.iter()
            .map(|l| l.trim_start())
            .filter(|l| match b.get_mut(*l) {
                Some(n) if *n > 0 => {
                    *n -= 1;
                    false
                }
                _ => true,
            })
            .map(|l| format!("{sign} {l}"))
            .collect::<Vec<_>>()
    };
    let mut out = differ(before, count(now), "-");
    out.extend(differ(now, count(before), "+"));
    out
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn n(path: &[i64], role: &str, name: &str, value: &str, acts: &[&str]) -> Node {
        let word = |s: &str| (!s.is_empty()).then(|| s.to_owned());
        Node {
            path: path.to_vec(),
            role: role.into(),
            name: word(name),
            value: word(value),
            state: Vec::new(),
            acts: acts.iter().map(|a| (*a).to_owned()).collect(),
        }
    }

    fn window(total: &str) -> Vec<Node> {
        vec![
            n(&[], "window", "Till", "", &[]),
            n(&[0], "pane", "", "", &[]),
            n(&[0, 0], "textbox", "Price", "12", &["set"]),
            n(&[0, 1], "button", "Add", "", &["click"]),
            n(&[0, 1, 0], "text", "Add", "", &[]),
            n(&[1], "text", total, "", &[]),
        ]
    }

    #[test]
    fn a_window_reads_as_lines_with_names() {
        let mut t = Tree::default();
        let all = t.lines(&window("Total 0"), &Way::default());
        assert_eq!(
            all,
            [
                "window \"Till\"",
                "  textbox \"Price\": \"12\" [e1]",
                "  button \"Add\" [e2]",
                "  text \"Total 0\"",
            ]
        );
        let add = t.node("e2").expect("named");
        assert_eq!(
            (add.path.as_slice(), add.role.as_str()),
            (&[0, 1][..], "button")
        );
        assert!(t.node("e9").is_none() && t.node("x").is_none());
        let found = Way {
            find: Some("add".into()),
            ..Way::default()
        };
        assert_eq!(
            t.lines(&window("Total 0"), &found),
            ["window \"Till\"", "  button \"Add\" [e2]"]
        );
    }

    #[test]
    fn only_what_changed_is_told_and_names_stay() {
        let mut t = Tree::default();
        t.lines(&window("Total 0"), &Way::default());
        let delta = Way {
            delta: true,
            ..Way::default()
        };
        assert_eq!(
            t.lines(&window("Total 12"), &delta),
            ["- text \"Total 0\"", "+ text \"Total 12\""]
        );
        assert!(t.lines(&window("Total 12"), &delta).is_empty());
        assert!(t.lines(&window("x"), &Way::default())[2].contains("[e2]"));
    }
}
