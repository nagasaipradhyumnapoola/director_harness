//! `director` as the program `ssh` asks through (`SSH_ASKPASS`, ADR-087):
//! it hands the question to the app and prints the answer.

use std::process::ExitCode;
use std::time::Duration;

use director_cloud::signin::{ASK_QUIETLY, ASK_RUN, ASK_TOKEN, Question};
use serde_json::{Value, json};

use crate::team_cmd;

/// As long as a sign-in may take.
const PATIENCE: Duration = Duration::from_secs(600);

/// Asks what `ssh` gave as its only argument. When it ends with an error,
/// `ssh` goes on as if nothing had been typed.
pub async fn run(host: &str) -> ExitCode {
    let var = |n| std::env::var(n).unwrap_or_default();
    let prompt = std::env::args().nth(1).unwrap_or_default();
    let hint = std::env::var("SSH_ASKPASS_PROMPT").ok();
    let body = json!({
        "token": var(ASK_TOKEN),
        "host": host,
        "run": var(ASK_RUN),
        "quietly": std::env::var_os(ASK_QUIETLY).is_some(),
        "question": Question::of(&prompt, hint.as_deref()),
        "prompt": prompt,
    });
    // For something to do, this lasts until `ssh` ends it.
    let said = team_cmd::tell_for("/ssh/ask", &body, PATIENCE).await;
    let answer = said
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| Some(v["answer"].as_str()?.to_owned()));
    match answer {
        Some(a) => {
            println!("{a}");
            ExitCode::SUCCESS
        }
        None => ExitCode::FAILURE,
    }
}
