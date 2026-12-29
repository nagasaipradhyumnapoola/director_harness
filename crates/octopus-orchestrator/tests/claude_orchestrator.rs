//! The Orchestrator with Claude's thinking and its cache (ADR-108), against
//! the strict stand-in for the API that `octopus-core` is tested with.

#[path = "../../octopus-core/tests/strict_claude/mod.rs"]
mod strict_claude;

use octopus_orchestrator::{
    agent::{AgentEnv, invoke},
    board::Board,
    settings::Settings,
};
use octopus_providers::Message;
use octopus_vcs::Vcs;
use serde_json::json;
use strict_claude::{StrictClaude, thought, uses};

#[tokio::test]
async fn a_long_orchestration_keeps_its_thinking_over_restarts_until_it_is_cut() {
    let tmp = tempfile::tempdir().expect("tmp");
    let (repo, state) = (tmp.path().join("repo"), tmp.path().join("state"));
    std::fs::create_dir_all(&repo).expect("mkdir");
    std::fs::create_dir_all(&state).expect("mkdir");
    std::fs::write(repo.join("big.txt"), "a line of the file\n".repeat(1_500)).expect("write");
    // Each event is answered with three looks and a word.
    let claude = StrictClaude::start(|n, _| {
        if n % 4 == 3 {
            let word = json!({"type": "text", "text": "Nothing to do yet."});
            (vec![thought(), word], "end_turn")
        } else {
            let look = uses(format!("c{n}"), "read_file", json!({"path": "big.txt"}));
            (vec![thought(), look], "tool_use")
        }
    });
    let board = Board::open(&state).await.expect("board");
    let vcs = Vcs::init(&tmp.path().join("versions")).expect("versions");
    let settings = Settings::default();
    let env = AgentEnv {
        board: &board,
        repo: &repo,
        state_dir: &state,
        vcs: &vcs,
        settings: &settings,
    };
    let mut talk: Vec<Message> = Vec::new();
    for event in 0..12 {
        let p = claude.provider("claude-sonnet-5-6");
        let turn = invoke(&p, &mut talk, &format!("event {event}"), &env, u64::MAX).await;
        assert_eq!(
            (turn.stopped, turn.text.as_str()),
            (None, "Nothing to do yet.")
        );
        // As the supervisor keeps it over a restart.
        let kept = serde_json::to_vec(&talk).expect("json");
        talk = serde_json::from_slice(&kept).expect("json");
    }
    let s = claude.seen.lock().expect("lock");
    assert_eq!(s.refused, Vec::<String>::new());
    assert_eq!(s.thinking[..8], [0, 1, 2, 3, 4, 5, 6, 7]);
    let cuts = s.thinking.windows(2).filter(|w| w[1] < w[0]).count();
    assert!(
        (1..=4).contains(&cuts),
        "cut {cuts} times: {:?}",
        s.thinking
    );
    let again = s.tokens.windows(2).filter(|w| w[1].0 < w[0].0 + w[0].1);
    assert_eq!(again.count(), cuts, "the cache is missed only then");
}
