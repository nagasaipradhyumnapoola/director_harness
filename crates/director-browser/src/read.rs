//! What a page is to somebody who cannot see it: its accessibility tree as
//! lines, where everything that can be used has a name to use it by.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde_json::Value;

/// The longest page that is told whole.
const LINES: usize = 1500;
/// The longest single text.
const TEXT: usize = 400;

/// Roles that somebody can do something with.
const USABLE: &[&str] = &[
    "button",
    "checkbox",
    "combobox",
    "gridcell",
    "link",
    "listbox",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "option",
    "radio",
    "searchbox",
    "slider",
    "spinbutton",
    "switch",
    "tab",
    "textbox",
    "treeitem",
];
/// Roles that say nothing by themselves.
const EMPTY: &[&str] = &["none", "generic", "InlineTextBox", "LineBreak", "ignored"];

/// The names given out for one page. A thing keeps its name for as long as
/// the page is open, so what an agent read a moment ago still holds.
#[derive(Default, Debug)]
pub struct Names {
    of: HashMap<i64, u32>,
    nodes: BTreeMap<u32, i64>,
    last: u32,
}

impl Names {
    fn name(&mut self, node: i64) -> u32 {
        if let Some(n) = self.of.get(&node) {
            return *n;
        }
        self.last += 1;
        self.of.insert(node, self.last);
        self.nodes.insert(self.last, node);
        self.last
    }

    /// The node that `e12` or `@e12` stands for.
    pub fn node(&self, name: &str) -> Option<i64> {
        let n = name.trim().trim_start_matches('@').strip_prefix('e')?;
        self.nodes.get(&n.parse().ok()?).copied()
    }

    /// Another page: names of the old one must not lead to something new.
    pub fn clear(&mut self) {
        self.of.clear();
        self.nodes.clear();
        // `last` goes on, so an old name is unknown and never another thing.
    }
}

fn value<'a>(n: &'a Value, key: &str) -> &'a Value {
    &n[key]["value"]
}

fn property<'a>(n: &'a Value, key: &str) -> Option<&'a Value> {
    n["properties"]
        .as_array()?
        .iter()
        .find(|p| p["name"] == key)
        .map(|p| &p["value"]["value"])
}

/// One line, however long and whatever is in it.
fn short(s: &str) -> String {
    let one = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if one.chars().count() <= TEXT {
        return one;
    }
    one.chars().take(TEXT).chain("…".chars()).collect()
}

fn words(v: &Value) -> String {
    match v {
        Value::String(s) => short(s),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

/// What of a page is told.
#[derive(Clone, Debug, Default)]
pub struct Part {
    /// Only what can be used.
    pub usable: bool,
    /// Only so many levels deep.
    pub depth: Option<usize>,
    /// Only what is in these nodes of the document.
    pub within: Option<HashSet<i64>>,
}

/// The page as lines, or the part of it that is asked for.
pub fn lines(tree: &Value, names: &mut Names, part: &Part) -> Vec<String> {
    let usable = part.usable;
    let empty = Vec::new();
    let nodes = tree["nodes"].as_array().unwrap_or(&empty);
    let by_id: HashMap<&str, &Value> = nodes
        .iter()
        .filter_map(|n| Some((n["nodeId"].as_str()?, n)))
        .collect();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    // By hand and not by recursion: a page can be nested as deep as it likes.
    let inside = |n: &Value| {
        let id = n["backendDOMNodeId"].as_i64();
        part.within
            .as_ref()
            .is_none_or(|w| id.is_some_and(|i| w.contains(&i)))
    };
    let first = |n: &Value| match n["parentId"].as_str().and_then(|p| by_id.get(p)) {
        Some(p) if part.within.is_some() => inside(n) && !inside(p),
        Some(_) => false,
        None => inside(n),
    };
    let mut todo: Vec<(&Value, usize, String)> = nodes
        .iter()
        .filter(|n| first(n))
        .rev()
        .map(|n| (n, 0, String::new()))
        .collect();
    while let Some((n, depth, above)) = todo.pop() {
        if !seen.insert(n["nodeId"].as_str().unwrap_or_default()) {
            continue;
        }
        if out.len() >= LINES {
            out.push("… the page goes on; read a part of it".to_owned());
            break;
        }
        let role = value(n, "role").as_str().unwrap_or("generic");
        let name = words(value(n, "name"));
        let ignored = n["ignored"].as_bool().unwrap_or(false);
        let can = USABLE.contains(&role) || property(n, "editable").is_some();
        let text = role == "StaticText";
        // The words of a button are its name already.
        let said = text && (name.is_empty() || above == name);
        let show = !ignored
            && !said
            && !EMPTY.contains(&role)
            && (!usable || can)
            && (can || !name.is_empty() || property(n, "level").is_some());
        let mut inner = depth;
        if show {
            out.push(line(n, role, &name, can, depth, names));
            inner += 1;
        }
        if part.depth.is_some_and(|d| inner >= d) {
            continue;
        }
        let above = if show { name } else { above };
        for c in n["childIds"].as_array().unwrap_or(&empty).iter().rev() {
            if let Some(c) = c.as_str().and_then(|c| by_id.get(c)) {
                todo.push((c, inner, above.clone()));
            }
        }
    }
    out
}

fn line(n: &Value, role: &str, name: &str, can: bool, depth: usize, names: &mut Names) -> String {
    let mut s = "  ".repeat(depth.min(20));
    s.push_str("- ");
    if role == "StaticText" {
        s.push_str(name);
        return s;
    }
    s.push_str(match role {
        "RootWebArea" => "page",
        r => r,
    });
    if !name.is_empty() {
        s.push_str(&format!(" {name:?}"));
    }
    if can && let Some(id) = n["backendDOMNodeId"].as_i64() {
        s.push_str(&format!(" [e{}]", names.name(id)));
    }
    if let Some(l) = property(n, "level") {
        s.push_str(&format!(" level {l}"));
    }
    for (key, word) in [
        ("disabled", "disabled"),
        ("required", "required"),
        ("focused", "focused"),
        ("selected", "selected"),
        ("readonly", "read-only"),
    ] {
        if property(n, key).and_then(Value::as_bool) == Some(true) {
            s.push_str(&format!(" ({word})"));
        }
    }
    for (key, yes, no) in [
        ("checked", "checked", "not checked"),
        ("pressed", "pressed", "not pressed"),
        ("expanded", "open", "closed"),
    ] {
        if let Some(v) = property(n, key) {
            let on = v == &Value::Bool(true) || v == "true";
            s.push_str(&format!(" ({})", if on { yes } else { no }));
        }
    }
    let now = words(value(n, "value"));
    if !now.is_empty() && now != name {
        s.push_str(&format!(" = {now:?}"));
    }
    s
}

/// What changed since the last look: `+` is new, `-` is gone.
pub fn changes(before: &[String], now: &[String]) -> Vec<String> {
    let count = |all: &[String]| {
        let mut m: HashMap<String, i32> = HashMap::new();
        for l in all {
            *m.entry(l.trim_start().to_owned()).or_default() += 1;
        }
        m
    };
    let (mut old, mut new) = (count(before), count(now));
    let mut out = Vec::new();
    for l in before {
        let k = l.trim_start();
        let left = new.entry(k.to_owned()).or_default();
        if *left > 0 {
            *left -= 1;
        } else {
            out.push(format!("- {}", k.trim_start_matches("- ")));
        }
    }
    for l in now {
        let k = l.trim_start();
        let left = old.entry(k.to_owned()).or_default();
        if *left > 0 {
            *left -= 1;
        } else {
            out.push(format!("+ {}", k.trim_start_matches("- ")));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn node(id: &str, parent: Option<&str>, role: &str, name: &str, children: &[&str]) -> Value {
        json!({
            "nodeId": id,
            "parentId": parent,
            "ignored": false,
            "role": {"value": role},
            "name": {"value": name},
            "backendDOMNodeId": id.parse::<i64>().expect("number"),
            "childIds": children,
        })
    }

    fn shop() -> Value {
        let mut mail = node("5", Some("2"), "textbox", "Mail", &[]);
        mail["value"] = json!({"value": "ann@example.invalid"});
        mail["properties"] = json!([{"name": "required", "value": {"value": true}}]);
        json!({"nodes": [
            node("1", None, "RootWebArea", "Shop", &["2"]),
            node("2", Some("1"), "generic", "", &["3", "5", "6"]),
            node("3", Some("2"), "button", "Pay now", &["4"]),
            node("4", Some("3"), "StaticText", "Pay now", &[]),
            mail,
            node("6", Some("2"), "StaticText", "Two  things\nin it", &[]),
        ]})
    }

    #[test]
    fn a_page_is_told_with_names_for_what_can_be_used() {
        let mut names = Names::default();
        assert_eq!(
            lines(&shop(), &mut names, &Part::default()),
            [
                "- page \"Shop\"",
                "  - button \"Pay now\" [e1]",
                "  - textbox \"Mail\" [e2] (required) = \"ann@example.invalid\"",
                "  - Two things in it",
            ]
        );
        assert_eq!(names.node("@e2"), Some(5));
        assert_eq!(names.node("e1"), Some(3));
        assert_eq!(names.node("e9"), None);
        assert_eq!(names.node("3"), None);
        let usable = Part {
            usable: true,
            ..Part::default()
        };
        assert_eq!(lines(&shop(), &mut names, &usable).len(), 2);
    }

    #[test]
    fn a_part_of_a_page_is_told_alone() {
        let told = |part: Part| lines(&shop(), &mut Names::default(), &part);
        assert_eq!(
            told(Part {
                depth: Some(1),
                ..Part::default()
            }),
            ["- page \"Shop\""]
        );
        assert_eq!(
            told(Part {
                within: Some(HashSet::from([3, 4])),
                ..Part::default()
            }),
            ["- button \"Pay now\" [e1]"]
        );
        assert!(
            told(Part {
                within: Some(HashSet::new()),
                ..Part::default()
            })
            .is_empty()
        );
    }

    #[test]
    fn a_name_never_leads_to_another_thing() {
        let mut names = Names::default();
        lines(&shop(), &mut names, &Part::default());
        lines(&shop(), &mut names, &Part::default());
        assert_eq!(names.node("e1"), Some(3), "the same page, the same names");
        names.clear();
        assert_eq!(names.node("e1"), None);
        lines(&shop(), &mut names, &Part::default());
        assert_eq!(names.node("e1"), None, "not given out twice");
        assert_eq!(names.node("e3"), Some(3));
    }

    #[test]
    fn a_page_that_leads_back_to_itself_ends() {
        let t = json!({"nodes": [
            node("1", None, "RootWebArea", "Loop", &["2"]),
            node("2", Some("1"), "link", "Round", &["1", "2"]),
        ]});
        assert_eq!(lines(&t, &mut Names::default(), &Part::default()).len(), 2);
    }

    #[test]
    fn a_long_page_says_that_it_goes_on() {
        let ids: Vec<String> = (2..2000).map(|n| n.to_string()).collect();
        let ids: Vec<&str> = ids.iter().map(String::as_str).collect();
        let mut nodes = vec![node("1", None, "RootWebArea", "Long", &ids)];
        nodes.extend(ids.iter().map(|i| node(i, Some("1"), "link", i, &[])));
        let l = lines(
            &json!({ "nodes": nodes }),
            &mut Names::default(),
            &Part::default(),
        );
        assert_eq!(l.len(), LINES + 1);
        assert!(l.last().expect("last").contains("goes on"));
    }

    #[test]
    fn only_what_changed_is_told() {
        let a = ["- page \"A\"", "  - link \"x\" [e1]", "  - link \"x\" [e1]"].map(str::to_owned);
        let b = [
            "- page \"A\"",
            "  - link \"x\" [e1]",
            "  - button \"y\" [e2]",
        ]
        .map(str::to_owned);
        assert_eq!(
            changes(&a, &b),
            ["- link \"x\" [e1]", "+ button \"y\" [e2]"]
        );
        assert!(changes(&a, &a).is_empty());
    }
}
