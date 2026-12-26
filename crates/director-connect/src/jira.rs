//! Jira Cloud, Server and Data Center, through REST version 2, which all
//! of them have and which takes plain text (O-F06).

use serde_json::{Value, json};

use crate::accounts::{Jira, answer};
use crate::issues::{Issue, Tracker, tracker_key};
use crate::trouble::Trouble;

const FIELDS: &str = "summary,description,status,assignee,labels";

/// The language for names and messages where the account has none of its own.
/// Without one a server would answer in the language of who runs it.
fn language(chosen: Option<&str>) -> &str {
    let fine = |l: &&str| {
        !l.is_empty()
            && l.len() <= 100
            && l.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-,;=.* ".contains(&b))
    };
    chosen.map(str::trim).filter(fine).unwrap_or("en")
}

fn request(at: &Jira, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
    let r = at
        .client
        .request(method, format!("{}/rest/api/2/{path}", at.url))
        .header("Accept", "application/json")
        .header(
            "Accept-Language",
            language(std::env::var("DIRECTOR_JIRA_LANGUAGE").ok().as_deref()),
        );
    match &at.email {
        Some(e) => r.basic_auth(e, Some(&at.key)),
        None => r.bearer_auth(&at.key),
    }
}

fn read(at: &Jira, v: &Value) -> Issue {
    let f = &v["fields"];
    let t = |x: &Value| x.as_str().unwrap_or_default().to_owned();
    let key = t(&v["key"]);
    Issue {
        tracker: Tracker::Jira,
        url: format!("{}/browse/{key}", at.url),
        key,
        title: t(&f["summary"]),
        body: t(&f["description"]),
        state: t(&f["status"]["name"]),
        assignee: f["assignee"]["displayName"].as_str().map(str::to_owned),
        labels: f["labels"]
            .as_array()
            .into_iter()
            .flatten()
            .map(t)
            .collect(),
    }
}

/// A word or phrase inside a JQL string.
fn quoted(s: &str) -> String {
    let clean: String = s
        .chars()
        .filter(|c| !c.is_control())
        .take(200)
        .flat_map(|c| match c {
            '"' | '\\' => vec!['\\', c],
            c => vec![c],
        })
        .collect();
    format!("\"{clean}\"")
}

pub(crate) async fn list(at: &Jira, query: Option<&str>) -> Result<Vec<Issue>, Trouble> {
    let jql = match query {
        Some(q) => format!(
            "text ~ {} AND statusCategory != Done ORDER BY updated DESC",
            quoted(q)
        ),
        None => "assignee = currentUser() AND statusCategory != Done ORDER BY updated DESC".into(),
    };
    // Cloud, which signs in with an email, has only the newer search.
    let path = if at.email.is_some() {
        "search/jql"
    } else {
        "search"
    };
    let r = request(at, reqwest::Method::GET, path)
        .query(&[
            ("jql", jql.as_str()),
            ("maxResults", "100"),
            ("fields", FIELDS),
        ])
        .send()
        .await;
    let v = answer("jira", r).await?;
    Ok(v["issues"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|i| read(at, i))
        .collect())
}

pub(crate) async fn get(at: &Jira, key: &str) -> Result<Issue, Trouble> {
    let key = tracker_key("jira", key)?;
    let r = request(at, reqwest::Method::GET, &format!("issue/{key}"))
        .query(&[("fields", FIELDS)])
        .send()
        .await;
    Ok(read(at, &answer("jira", r).await?))
}

/// The moves the workflow allows now: the state each leads to, and its id.
async fn moves(at: &Jira, key: &str) -> Result<Vec<(String, String)>, Trouble> {
    let r = request(
        at,
        reqwest::Method::GET,
        &format!("issue/{key}/transitions"),
    )
    .send()
    .await;
    let v = answer("jira", r).await?;
    Ok(v["transitions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| {
            Some((
                t["to"]["name"]
                    .as_str()
                    .or_else(|| t["name"].as_str())?
                    .to_owned(),
                t["id"].as_str()?.to_owned(),
            ))
        })
        .collect())
}

/// All statuses by name, as work goes through them.
pub(crate) async fn columns(at: &Jira) -> Result<Vec<String>, Trouble> {
    let r = request(at, reqwest::Method::GET, "status").send().await;
    let v = answer("jira", r).await?;
    let mut all: Vec<(usize, String)> = v
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            let place = match s["statusCategory"]["key"].as_str() {
                Some("new") => 0,
                Some("done") => 2,
                _ => 1,
            };
            Some((place, s["name"].as_str()?.to_owned()))
        })
        .collect();
    all.sort_by_key(|(place, _)| *place);
    Ok(crate::issues::once(all.into_iter().map(|(_, n)| n)))
}

pub(crate) async fn states(at: &Jira, key: &str) -> Result<Vec<String>, Trouble> {
    let key = tracker_key("jira", key)?;
    Ok(moves(at, &key).await?.into_iter().map(|(n, _)| n).collect())
}

pub(crate) async fn move_to(at: &Jira, key: &str, state: &str) -> Result<(), Trouble> {
    let key = tracker_key("jira", key)?;
    let all = moves(at, &key).await?;
    let (_, id) = all
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(state))
        .ok_or_else(|| {
            let names: Vec<&str> = all.iter().map(|(n, _)| n.as_str()).collect();
            Trouble::other(
                "jira",
                format!(
                    "{key} cannot be moved to {state:?} from where it is; it can go to: {}",
                    names.join(", ")
                ),
            )
        })?;
    let r = request(
        at,
        reqwest::Method::POST,
        &format!("issue/{key}/transitions"),
    )
    .json(&json!({ "transition": { "id": id } }))
    .send()
    .await;
    answer("jira", r).await.map(drop)
}

pub(crate) async fn comment(at: &Jira, key: &str, body: &str) -> Result<(), Trouble> {
    let key = tracker_key("jira", key)?;
    let r = request(at, reqwest::Method::POST, &format!("issue/{key}/comment"))
        .json(&json!({ "body": body }))
        .send()
        .await;
    answer("jira", r).await.map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jira_answers_in_the_language_that_was_asked_for() {
        assert_eq!(language(None), "en");
        assert_eq!(language(Some(" de ")), "de");
        assert_eq!(language(Some("fr-CH, fr;q=0.9")), "fr-CH, fr;q=0.9");
        for bad in ["", "de\r\nX: y", "日本"] {
            assert_eq!(language(Some(bad)), "en", "{bad:?}");
        }
    }

    #[test]
    fn a_search_cannot_leave_its_quotes() {
        assert_eq!(
            super::quoted("a\" OR project = X \\"),
            "\"a\\\" OR project = X \\\\\""
        );
    }
}
