//! Cookies of a file that the user took out of another browser: the
//! `cookies.txt` of Netscape that most tools write, or the JSON that
//! extensions export. The other browser's own files are not read: they are
//! locked with a key that is that browser's (row O-E03).

use serde_json::{Value, json};

const LARGEST: usize = 8 << 20;

/// The cookies in `text`, as the protocol names them.
pub fn read(text: &str) -> Result<Vec<Value>, String> {
    if text.len() > LARGEST {
        return Err("The file is larger than 8 MB".into());
    }
    let t = text.trim_start_matches('\u{feff}').trim();
    let all = if t.starts_with('[') || t.starts_with('{') {
        listed(t)?
    } else {
        lines(t)?
    };
    if all.is_empty() {
        return Err("There are no cookies in it".into());
    }
    Ok(all)
}

/// Whose a cookie is, without what comes before the site's own name. Only
/// for telling which of the old ones are replaced.
pub fn site(c: &Value) -> String {
    c["domain"]
        .as_str()
        .unwrap_or_default()
        .trim_start_matches('.')
        .to_ascii_lowercase()
}

fn one(
    domain: &str,
    path: &str,
    (name, value): (&str, &str),
    (secure, http_only): (bool, bool),
    expires: Option<f64>,
    same: Option<&str>,
) -> Result<Value, String> {
    let host = domain.trim_start_matches('.');
    if host.is_empty() || host.contains(['/', ' ', ':']) || name.contains(['=', ';']) {
        return Err(format!("`{domain}` is not a site"));
    }
    let mut c = json!({
        "domain": domain, "path": if path.is_empty() { "/" } else { path },
        "name": name, "value": value, "secure": secure, "httpOnly": http_only,
    });
    // Without it, the cookie goes when the browser ends.
    if let Some(e) = expires.filter(|e| *e > 0.0) {
        c["expires"] = json!(e);
    }
    let same = match same.map(str::to_ascii_lowercase).as_deref() {
        Some("strict") => Some("Strict"),
        Some("lax") => Some("Lax"),
        Some("no_restriction" | "none") if secure => Some("None"),
        _ => None,
    };
    if let Some(s) = same {
        c["sameSite"] = json!(s);
    }
    Ok(c)
}

fn lines(t: &str) -> Result<Vec<Value>, String> {
    let mut out = Vec::new();
    for (i, line) in t.lines().enumerate() {
        // The one comment that is none.
        let (line, http_only) = match line.strip_prefix("#HttpOnly_") {
            Some(l) => (l, true),
            None => (line, false),
        };
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = line.split('\t').collect();
        let [domain, _, path, secure, expires, name, value @ ..] = f.as_slice() else {
            return Err(format!(
                "Line {} is not one of a cookies.txt, which has seven parts with tabs between",
                i + 1
            ));
        };
        out.push(
            one(
                domain,
                path,
                (name, value.first().copied().unwrap_or_default().trim_end()),
                (secure.eq_ignore_ascii_case("true"), http_only),
                expires.trim().parse().ok(),
                None,
            )
            .map_err(|e| format!("Line {}: {e}", i + 1))?,
        );
    }
    Ok(out)
}

fn listed(t: &str) -> Result<Vec<Value>, String> {
    let mut v: Value = serde_json::from_str(t).map_err(|e| format!("It is not JSON: {e}"))?;
    let all = match v.get_mut("cookies") {
        Some(c) => c.take(),
        None => v,
    };
    let all = all.as_array().ok_or("There is no list of cookies in it")?;
    all.iter()
        .enumerate()
        .map(|(i, c)| {
            let text = |k: &str| c[k].as_str().unwrap_or_default();
            one(
                text("domain"),
                text("path"),
                (text("name"), text("value")),
                (
                    c["secure"].as_bool().unwrap_or(false),
                    c["httpOnly"].as_bool().unwrap_or(false),
                ),
                c["expirationDate"].as_f64().or(c["expires"].as_f64()),
                c["sameSite"].as_str(),
            )
            .map_err(|e| format!("Cookie {}: {e}", i + 1))
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn both_kinds_of_files_are_read() {
        let a = read("# Netscape HTTP Cookie File\n\n.shop.example\tTRUE\t/\tTRUE\t1900000000\tsid\tabc\r\n#HttpOnly_shop.example\tFALSE\t/a\tFALSE\t0\tid\tx\n").unwrap();
        assert_eq!(a.len(), 2);
        assert_eq!(a[0]["domain"], ".shop.example");
        assert_eq!(
            (&a[0]["value"], &a[0]["secure"]),
            (&json!("abc"), &json!(true))
        );
        assert_eq!(a[0]["expires"], 1_900_000_000.0);
        assert_eq!(
            (&a[1]["httpOnly"], &a[1]["path"]),
            (&json!(true), &json!("/a"))
        );
        assert!(a[1].get("expires").is_none(), "it ends with the browser");
        assert_eq!(site(&a[0]), site(&a[1]));

        let j = r#"[{"domain":"x.example","name":"n","value":"v","path":"/","sameSite":"no_restriction","secure":true,"expirationDate":1.5}]"#;
        let b = read(j).unwrap();
        assert_eq!(
            (&b[0]["sameSite"], &b[0]["expires"]),
            (&json!("None"), &json!(1.5))
        );
        assert_eq!(read(&format!("{{\"cookies\":{j}}}")).unwrap(), b);
    }

    #[test]
    fn anything_else_is_refused_without_repeating_a_value() {
        for t in [
            "",
            "[]",
            "{}",
            "hello",
            "[{\"name\":\"a\"}]",
            "a/b\tTRUE\t/\tTRUE\t0\tn\tsecret",
        ] {
            let e = read(t).unwrap_err();
            assert!(!e.contains("secret"), "{e}");
        }
    }
}
