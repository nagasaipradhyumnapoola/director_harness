//! Linear, through its GraphQL API with the user's own key (O-F07).

use serde_json::{Value, json};

use crate::accounts::{Linear, answer};
use crate::issues::{Issue, Tracker, tracker_key};
use crate::trouble::{Kind, Trouble};

const FIELDS: &str = "identifier title description url state { name } assignee { displayName } labels { nodes { name } }";

/// What the user typed goes in as a variable, never into the query.
async fn ask(at: &Linear, query: &str, variables: Value) -> Result<Value, Trouble> {
    let r = at
        .client
        .post(&at.url)
        .header("Authorization", &at.key)
        .json(&json!({ "query": query, "variables": variables }))
        .send()
        .await;
    let v = answer("linear", r).await?;
    if let Some(e) = v["errors"].get(0) {
        let said = e["extensions"]["userPresentableMessage"]
            .as_str()
            .or_else(|| e["message"].as_str())
            .unwrap_or("it refused without a reason");
        let kind = match e["extensions"]["code"].as_str() {
            Some("RATELIMITED") => Kind::RateLimited,
            Some("AUTHENTICATION_ERROR") => Kind::NotSignedIn,
            _ if said.to_ascii_lowercase().contains("not found") => Kind::NotFound,
            _ => Kind::Other,
        };
        return Err(Trouble::new(kind, "linear", crate::cut(said, 300)));
    }
    Ok(v["data"].clone())
}

fn read(v: &Value) -> Issue {
    let t = |x: &Value| x.as_str().unwrap_or_default().to_owned();
    Issue {
        tracker: Tracker::Linear,
        key: t(&v["identifier"]),
        title: t(&v["title"]),
        body: t(&v["description"]),
        url: t(&v["url"]),
        state: t(&v["state"]["name"]),
        assignee: v["assignee"]["displayName"].as_str().map(str::to_owned),
        labels: v["labels"]["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|l| t(&l["name"]))
            .collect(),
    }
}

pub(crate) async fn list(at: &Linear, query: Option<&str>) -> Result<Vec<Issue>, Trouble> {
    let open = json!({ "state": { "type": { "nin": ["completed", "canceled"] } } });
    let mut filter = open;
    match query {
        Some(q) => {
            filter["or"] = json!([
                { "title": { "containsIgnoreCase": q } },
                { "description": { "containsIgnoreCase": q } },
            ]);
        }
        None => filter["assignee"] = json!({ "isMe": { "eq": true } }),
    }
    let v = ask(
        at,
        &format!(
            "query($filter: IssueFilter) {{ issues(first: 100, filter: $filter, orderBy: updatedAt) {{ nodes {{ {FIELDS} }} }} }}"
        ),
        json!({ "filter": filter }),
    )
    .await?;
    Ok(v["issues"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(read)
        .collect())
}

pub(crate) async fn get(at: &Linear, key: &str) -> Result<Issue, Trouble> {
    let key = tracker_key("linear", key)?;
    let v = ask(
        at,
        &format!("query($id: String!) {{ issue(id: $id) {{ {FIELDS} }} }}"),
        json!({ "id": key }),
    )
    .await?;
    if v["issue"].is_null() {
        return Err(Trouble::new(
            Kind::NotFound,
            "linear",
            format!("There is no {key}."),
        ));
    }
    Ok(read(&v["issue"]))
}

/// The issue's own id, and its team's states by name.
async fn team_states(at: &Linear, key: &str) -> Result<(String, Vec<(String, String)>), Trouble> {
    let key = tracker_key("linear", key)?;
    let v = ask(
        at,
        "query($id: String!) { issue(id: $id) { id team { states { nodes { id name position } } } } }",
        json!({ "id": key }),
    )
    .await?;
    let i = &v["issue"];
    let id = i["id"]
        .as_str()
        .ok_or_else(|| Trouble::new(Kind::NotFound, "linear", format!("There is no {key}.")))?;
    let mut states: Vec<(f64, String, String)> = i["team"]["states"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| {
            Some((
                s["position"].as_f64().unwrap_or(0.0),
                s["name"].as_str()?.to_owned(),
                s["id"].as_str()?.to_owned(),
            ))
        })
        .collect();
    states.sort_by(|a, b| a.0.total_cmp(&b.0));
    Ok((
        id.to_owned(),
        states.into_iter().map(|(_, n, i)| (n, i)).collect(),
    ))
}

/// The states of all teams by name, as work goes through them.
pub(crate) async fn columns(at: &Linear) -> Result<Vec<String>, Trouble> {
    const WAY: [&str; 6] = [
        "triage",
        "backlog",
        "unstarted",
        "started",
        "completed",
        "canceled",
    ];
    let v = ask(
        at,
        "query { workflowStates(first: 250) { nodes { name type position } } }",
        json!({}),
    )
    .await?;
    let all = v["workflowStates"]["nodes"]
        .as_array()
        .into_iter()
        .flatten();
    let mut all: Vec<(usize, f64, String)> = all
        .filter_map(|s| {
            let of = s["type"].as_str().unwrap_or_default();
            Some((
                WAY.iter().position(|t| *t == of).unwrap_or(WAY.len()),
                s["position"].as_f64().unwrap_or(0.0),
                s["name"].as_str()?.to_owned(),
            ))
        })
        .collect();
    all.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
    Ok(crate::issues::once(all.into_iter().map(|(.., n)| n)))
}

pub(crate) async fn states(at: &Linear, key: &str) -> Result<Vec<String>, Trouble> {
    Ok(team_states(at, key)
        .await?
        .1
        .into_iter()
        .map(|(n, _)| n)
        .collect())
}

fn done(v: &Value, what: &str) -> Result<(), Trouble> {
    if v[what]["success"] == true {
        Ok(())
    } else {
        Err(Trouble::other("linear", "Linear did not do it."))
    }
}

pub(crate) async fn move_to(at: &Linear, key: &str, state: &str) -> Result<(), Trouble> {
    let (id, all) = team_states(at, key).await?;
    let (_, state_id) = all
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(state))
        .ok_or_else(|| {
            let names: Vec<&str> = all.iter().map(|(n, _)| n.as_str()).collect();
            Trouble::other(
                "linear",
                format!("{state:?} is not a state here: {}", names.join(", ")),
            )
        })?;
    let v = ask(
        at,
        "mutation($id: String!, $state: String!) { issueUpdate(id: $id, input: { stateId: $state }) { success } }",
        json!({ "id": id, "state": state_id }),
    )
    .await?;
    done(&v, "issueUpdate")
}

pub(crate) async fn comment(at: &Linear, key: &str, body: &str) -> Result<(), Trouble> {
    let (id, _) = team_states(at, key).await?;
    let v = ask(
        at,
        "mutation($id: String!, $body: String!) { commentCreate(input: { issueId: $id, body: $body }) { success } }",
        json!({ "id": id, "body": body }),
    )
    .await?;
    done(&v, "commentCreate")
}

pub(crate) struct Comment {
    pub at: String,
    /// The writer's id, and the name they go by.
    pub user: String,
    pub name: String,
    pub body: String,
    pub issue: String,
}

/// Comments made after `at`, oldest first.
pub(crate) async fn comments_since(at: &Linear, since: &str) -> Result<Vec<Comment>, Trouble> {
    let v = ask(
        at,
        "query($since: DateTimeOrDuration!) { comments(first: 100, orderBy: createdAt, filter: { createdAt: { gt: $since } }) { nodes { body createdAt user { id displayName } issue { identifier } } } }",
        json!({ "since": since }),
    )
    .await?;
    let t = |x: &Value| x.as_str().map(str::to_owned);
    let mut all: Vec<Comment> = v["comments"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            Some(Comment {
                at: t(&c["createdAt"])?,
                user: t(&c["user"]["id"])?,
                name: t(&c["user"]["displayName"]).unwrap_or_default(),
                body: t(&c["body"])?,
                issue: t(&c["issue"]["identifier"])?,
            })
        })
        .collect();
    all.sort_by(|a, b| a.at.cmp(&b.at));
    Ok(all)
}
