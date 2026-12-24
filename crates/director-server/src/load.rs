//! What the programs in each terminal use, wherever they run (row O-C07).
//!
//! A machine is asked on the side: the answer of a moment ago is given at
//! once, and nobody waits for one that does not answer.

use std::time::{Duration, Instant};

use super::*;

/// How old an answer may be.
const FRESH: Duration = Duration::from_secs(5);

/// A machine of the user's, or a Linux inside this computer.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum Place {
    Machine(String),
    Inside(String),
}

#[derive(Default)]
pub(super) struct Look {
    asked: Option<Instant>,
    waits: bool,
    /// The last answer; it stays while another is waited for.
    said: Option<Result<Value, String>>,
}

pub(super) type Loads = HashMap<Place, Look>;

fn place(t: &director_terminal::Info) -> Option<Place> {
    let machine = t.host.clone().map(Place::Machine);
    machine.or_else(|| t.inside.clone().map(Place::Inside))
}

fn lock(s: &AppState) -> std::sync::MutexGuard<'_, Loads> {
    s.0.loads
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Asks it, unless that was done just now.
fn ask(s: &AppState, p: &Place) {
    {
        let mut all = lock(s);
        let l = all.entry(p.clone()).or_default();
        if l.waits || l.asked.is_some_and(|a| a.elapsed() < FRESH) {
            return;
        }
        l.waits = true;
    }
    let (s, p) = (s.clone(), p.clone());
    tokio::spawn(async move {
        let mut args = vec!["host", "--json", "load"];
        let name = match &p {
            Place::Machine(n) => n,
            Place::Inside(n) => {
                args.push("--wsl");
                n
            }
        };
        args.extend(["--", name]);
        let args = args.into_iter().map(str::to_owned).collect();
        let said = cloud::director(&s, args, Vec::new()).await;
        if let Some(l) = lock(&s).get_mut(&p) {
            l.waits = false;
            l.asked = Some(Instant::now());
            l.said = Some(said.map(|v| v.0).map_err(|e| e.1));
        }
    });
}

/// What each terminal uses, this computer's memory and that of the machines
/// they are on.
pub(super) async fn load(State(s): State<AppState>) -> ApiResult {
    let t = s.0.terminals.clone();
    let l = tokio::task::spawn_blocking(move || t.load())
        .await
        .map_err(ApiError::internal)?;
    let mut v = serde_json::to_value(l).map_err(ApiError::internal)?;
    let running = s.0.terminals.list().into_iter().filter(|t| t.running);
    let away: Vec<(String, Place)> = running
        .filter_map(|t| Some((place(&t)?, t.id)))
        .map(|(p, id)| (id, p))
        .collect();
    let places: std::collections::BTreeSet<&Place> = away.iter().map(|(_, p)| p).collect();
    for p in &places {
        ask(&s, p);
    }
    let mut all = lock(&s);
    all.retain(|p, _| places.contains(p));
    for (id, p) in &away {
        let said = all.get(p).and_then(|l| l.said.as_ref());
        let there = said.and_then(|r| r.as_ref().ok());
        // Of WSL, what is seen here is only the program that leads there.
        let there = there.map_or(Value::Null, |v| v["terminals"][id].clone());
        if let Some(o) = v["terminals"].as_object_mut() {
            if there.is_null() {
                o.remove(id);
            } else {
                o.insert(id.clone(), there);
            }
        }
    }
    let machines: serde_json::Map<String, Value> = places
        .iter()
        .filter_map(|p| {
            let (Place::Machine(name) | Place::Inside(name)) = p;
            let said = all.get(p)?.said.as_ref()?;
            Some((
                name.clone(),
                match said {
                    Ok(v) => v["computer"].clone(),
                    Err(e) => json!({"error": e}),
                },
            ))
        })
        .collect();
    v["machines"] = machines.into();
    Ok(Json(v))
}
