//! What somebody types and where they want to go.

use serde_json::{Value, json};

/// Where words that are no address are looked for.
const SEARCH: &str = "https://duckduckgo.com/?q=";

/// The address for what was typed into the address bar. Only pages of the
/// web and an empty page: `file:`, `javascript:` and the browser's own pages
/// are refused, because an agent or a link may have typed it. Files of a
/// project come from Director's server.
pub fn address(typed: &str) -> Result<String, String> {
    let t = typed.trim();
    if t.is_empty() {
        return Err("Type an address".into());
    }
    if t == "about:blank" {
        return Ok(t.into());
    }
    let low = t.to_ascii_lowercase();
    if low.starts_with("http://") || low.starts_with("https://") {
        return if t.contains(char::is_whitespace) || t.len() < 9 {
            Err(format!("{t} is no address"))
        } else {
            Ok(t.into())
        };
    }
    let search = |q: &str| Ok(format!("{SEARCH}{}", encoded(q)));
    if let Some(q) = t.strip_prefix('?') {
        return search(q.trim());
    }
    if t.contains(char::is_whitespace) {
        return search(t);
    }
    let host = t.split(['/', '?', '#']).next().unwrap_or_default();
    let (name, port) = match host.rsplit_once(':') {
        Some((n, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) => (n, true),
        Some(_) if !host.starts_with('[') => {
            return Err(format!("Only http and https pages are opened, not {t}"));
        }
        _ => (host, false),
    };
    let numbers = name.split('.').count() == 4 && name.split('.').all(|p| p.parse::<u8>().is_ok());
    let near = name.eq_ignore_ascii_case("localhost")
        || name.to_ascii_lowercase().ends_with(".localhost")
        || name.starts_with('[')
        || numbers;
    if near || (port && !name.contains('.')) {
        return Ok(format!("http://{t}"));
    }
    if name.contains('.') && !name.starts_with('.') && !name.ends_with('.') {
        return Ok(format!("https://{t}"));
    }
    search(t)
}

fn encoded(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            b' ' => "+".into(),
            b => format!("%{b:02X}"),
        })
        .collect()
}

/// A key as the browser wants it: `Enter`, `a`, `Control+Shift+P`.
pub fn key(typed: &str) -> Result<Vec<Value>, String> {
    let mut parts: Vec<&str> = typed.split('+').collect();
    // "+" itself, and "Control++".
    if typed.ends_with('+') {
        parts.truncate(parts.len().saturating_sub(2));
        parts.push("+");
    }
    let Some((last, before)) = parts.split_last() else {
        return Err("Name a key".into());
    };
    let mut held = 0;
    for m in before {
        held |= match m.to_ascii_lowercase().as_str() {
            "alt" | "option" => 1,
            "control" | "ctrl" => 2,
            "meta" | "cmd" | "command" => 4,
            "shift" => 8,
            _ => return Err(format!("{m} is no key to hold")),
        };
    }
    let known = [
        ("enter", "Enter", 13, "\r"),
        ("tab", "Tab", 9, ""),
        ("escape", "Escape", 27, ""),
        ("esc", "Escape", 27, ""),
        ("backspace", "Backspace", 8, ""),
        ("delete", "Delete", 46, ""),
        ("space", " ", 32, " "),
        ("arrowup", "ArrowUp", 38, ""),
        ("arrowdown", "ArrowDown", 40, ""),
        ("arrowleft", "ArrowLeft", 37, ""),
        ("arrowright", "ArrowRight", 39, ""),
        ("home", "Home", 36, ""),
        ("end", "End", 35, ""),
        ("pageup", "PageUp", 33, ""),
        ("pagedown", "PageDown", 34, ""),
    ];
    let low = last.to_ascii_lowercase();
    let mut letters = last.chars();
    let (name, code, text, physical) = if let Some((_, n, c, t)) = known.iter().find(|k| k.0 == low)
    {
        let physical = if *n == " " { "Space" } else { n };
        ((*n).to_owned(), *c, (*t).to_owned(), physical.to_owned())
    } else if let Some(n) = low
        .strip_prefix('f')
        .and_then(|n| n.parse::<i64>().ok())
        .filter(|n| (1..=12).contains(n))
    {
        (format!("F{n}"), 111 + n, String::new(), format!("F{n}"))
    } else if let (Some(c), None) = (letters.next(), letters.next()) {
        let c = if held & 8 != 0 {
            c.to_ascii_uppercase()
        } else {
            c
        };
        let up = c.to_ascii_uppercase();
        let physical = match up {
            'A'..='Z' => format!("Key{up}"),
            '0'..='9' => format!("Digit{up}"),
            _ => String::new(),
        };
        let code = if physical.is_empty() { 0 } else { up as i64 };
        (c.to_string(), code, c.to_string(), physical)
    } else {
        return Err(format!("{last} is no key"));
    };
    // With Control or Alt held, a letter is a command and no text.
    let text = if held & 7 == 0 { text } else { String::new() };
    let one = |kind: &str, text: &str| {
        let mut v = json!({
            "type": kind,
            "modifiers": held,
            "key": name,
            "code": physical,
            "windowsVirtualKeyCode": code,
        });
        if !text.is_empty() {
            v["text"] = json!(text);
        }
        v
    };
    let down = if text.is_empty() {
        "rawKeyDown"
    } else {
        "keyDown"
    };
    let mut first = one(down, &text);
    // A browser without a window has no menus that do these.
    if held & !8 == 2 || held & !8 == 4 {
        let does = match (low.as_str(), held & 8 != 0) {
            ("a", false) => Some("selectAll"),
            ("c", false) => Some("copy"),
            ("x", false) => Some("cut"),
            ("v", false) => Some("paste"),
            ("z", false) => Some("undo"),
            ("z", true) | ("y", false) => Some("redo"),
            _ => None,
        };
        if let Some(d) = does {
            first["commands"] = json!([d]);
        }
    }
    Ok(vec![first, one("keyUp", "")])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_typed_leads_where_people_expect() {
        for (typed, to) in [
            ("localhost:3000", "http://localhost:3000"),
            ("app.localhost:3000/x", "http://app.localhost:3000/x"),
            ("127.0.0.1:8080/a?b", "http://127.0.0.1:8080/a?b"),
            ("[::1]:8080", "http://[::1]:8080"),
            ("devbox:5173", "http://devbox:5173"),
            ("example.com/docs", "https://example.com/docs"),
            ("HTTP://Example.com", "HTTP://Example.com"),
            (" about:blank ", "about:blank"),
            ("how to centre", "https://duckduckgo.com/?q=how+to+centre"),
            ("? a.b", "https://duckduckgo.com/?q=a.b"),
            ("ä&b c", "https://duckduckgo.com/?q=%C3%A4%26b+c"),
            ("word", "https://duckduckgo.com/?q=word"),
        ] {
            assert_eq!(address(typed).as_deref(), Ok(to), "{typed}");
        }
    }

    #[test]
    fn only_pages_of_the_web_are_opened() {
        for typed in [
            "",
            "file:///etc/passwd",
            "FILE:///C:/x",
            "javascript:alert(1)",
            "data:text/html,x",
            "chrome://settings",
            "view-source:https://example.com",
            "http://",
            "https://a b",
        ] {
            assert!(address(typed).is_err(), "{typed}");
        }
    }

    #[test]
    fn keys_are_what_a_keyboard_sends() {
        let a = key("a").expect("a");
        assert_eq!(
            (a[0]["text"].as_str(), a[0]["code"].as_str()),
            (Some("a"), Some("KeyA"))
        );
        assert_eq!(a[1]["type"], "keyUp");
        let all = key("Ctrl+a").expect("all");
        assert_eq!(all[0]["commands"][0], "selectAll");
        assert!(all[0]["text"].is_null(), "a command types nothing");
        assert_eq!(key("Shift+p").expect("P")[0]["text"], "P");
        assert_eq!(key("Enter").expect("enter")[0]["text"], "\r");
        assert_eq!(key("Control++").expect("plus")[0]["key"], "+");
        assert_eq!(key("+").expect("plus")[0]["text"], "+");
        assert_eq!(key("F5").expect("F5")[0]["windowsVirtualKeyCode"], 116);
        assert!(key("Hyper+a").is_err());
        assert!(key("Nothing").is_err());
    }
}
