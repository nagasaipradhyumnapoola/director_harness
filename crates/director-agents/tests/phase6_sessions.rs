//! Spec §142: import a Claude Code and a Codex session, resume each with
//! its original harness and model, and flag when exact continuation is
//! impossible.

use std::path::{Path, PathBuf};

use director_agents::sessions::{
    self, Continuation, Harness, RECONSTRUCTED, plan, read_session, reconstruct,
};

/// A stand-in CLI that writes its arguments next to itself.
fn fake_cli(dir: &Path, name: &str) -> PathBuf {
    if cfg!(windows) {
        let p = dir.join(format!("{name}.cmd"));
        std::fs::write(&p, "@echo off\r\necho %*> \"%~dp0args.txt\"\r\n").expect("write");
        p
    } else {
        let p = dir.join(name);
        std::fs::write(
            &p,
            "#!/bin/sh\necho \"$@\" > \"$(dirname \"$0\")/args.txt\"\n",
        )
        .expect("write");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).expect("chmod");
        }
        p
    }
}

fn json_str(p: &Path) -> String {
    serde_json::to_string(&p.display().to_string()).expect("json")
}

fn claude_fixture(dir: &Path, work: &Path) -> PathBuf {
    let id = "0f3c2a10-1111-4222-8333-944455556666";
    let p = dir.join(format!("{id}.jsonl"));
    let cwd = json_str(work);
    std::fs::write(
        &p,
        format!(
            r#"{{"type":"user","message":{{"role":"user","content":"Fix the login redirect"}},"timestamp":"2026-12-01T10:00:01Z","cwd":{cwd},"sessionId":"{id}"}}
{{"type":"assistant","message":{{"model":"claude-opus-5-5","role":"assistant","content":[{{"type":"text","text":"Done."}}]}},"timestamp":"2026-12-01T10:00:05Z","cwd":{cwd},"sessionId":"{id}"}}
"#
        ),
    )
    .expect("write");
    p
}

fn codex_fixture(dir: &Path, work: &Path) -> PathBuf {
    let id = "019a1b2c-3d4e-7f00-8111-222233334444";
    let p = dir.join(format!("rollout-2026-12-02T09-00-00-{id}.jsonl"));
    let cwd = json_str(work);
    std::fs::write(
        &p,
        format!(
            r#"{{"timestamp":"2026-12-02T09:00:00Z","type":"session_meta","payload":{{"id":"{id}","cwd":{cwd}}}}}
{{"timestamp":"2026-12-02T09:00:01Z","type":"turn_context","payload":{{"model":"gpt-5.5-codex","effort":"high","cwd":{cwd}}}}}
{{"timestamp":"2026-12-02T09:00:03Z","type":"response_item","payload":{{"type":"message","role":"user","content":[{{"type":"input_text","text":"Add pagination"}}]}}}}
{{"timestamp":"2026-12-02T09:00:07Z","type":"response_item","payload":{{"type":"message","role":"assistant","content":[{{"type":"output_text","text":"Added."}}]}}}}
"#
        ),
    )
    .expect("write");
    p
}

async fn run_and_read_args(c: &Continuation, bin: &Path) -> String {
    let status = sessions::command(c)
        .expect("native")
        .status()
        .await
        .expect("run fake cli");
    assert!(status.success());
    std::fs::read_to_string(bin.join("args.txt"))
        .expect("args")
        .trim()
        // cmd.exe quotes arguments that contain `=`; the program sees them
        // without the quotes.
        .replace('"', "")
}

#[tokio::test]
async fn both_harnesses_resume_natively_with_their_original_model() {
    let tmp = tempfile::tempdir().expect("tmp");
    let work = tmp.path().join("work");
    std::fs::create_dir_all(&work).expect("mkdir");

    // Claude Code: the session is imported, then resumed in its folder.
    let cbin = tmp.path().join("cbin");
    std::fs::create_dir_all(&cbin).expect("mkdir");
    let claude = fake_cli(&cbin, "claude");
    let s = read_session(Harness::ClaudeCode, &claude_fixture(tmp.path(), &work)).expect("read");
    let home = tmp.path().join("home");
    sessions::import(&home, &s).expect("import");
    assert_eq!(sessions::imported(&home), std::slice::from_ref(&s));
    let c = plan(&s.summary, Some(claude), Some("continue"));
    let Continuation::Native { model_pinned, .. } = &c else {
        panic!("expected native resume: {c:?}");
    };
    assert!(model_pinned);
    let args = run_and_read_args(&c, &cbin).await;
    assert_eq!(
        args,
        "-p continue --resume 0f3c2a10-1111-4222-8333-944455556666 --model claude-opus-5-5"
    );

    // Codex: model and reasoning effort are pinned through config overrides.
    let xbin = tmp.path().join("xbin");
    std::fs::create_dir_all(&xbin).expect("mkdir");
    let codex = fake_cli(&xbin, "codex");
    let s = read_session(Harness::Codex, &codex_fixture(tmp.path(), &work)).expect("read");
    let c = plan(&s.summary, Some(codex), Some("continue"));
    let args = run_and_read_args(&c, &xbin).await;
    assert_eq!(
        args,
        "-c model=gpt-5.5-codex -c model_reasoning_effort=high exec resume \
         019a1b2c-3d4e-7f00-8111-222233334444 continue"
    );
}

#[test]
fn an_impossible_exact_continuation_is_flagged_and_reconstruction_is_labelled() {
    let tmp = tempfile::tempdir().expect("tmp");
    let work = tmp.path().join("work");
    std::fs::create_dir_all(&work).expect("mkdir");
    let file = codex_fixture(tmp.path(), &work);
    let s = read_session(Harness::Codex, &file).expect("read");

    // No CLI installed.
    let c = plan(&s.summary, None, None);
    assert!(
        matches!(&c, Continuation::Reconstructed { reason } if reason.contains("not installed")),
        "{c:?}"
    );
    // The CLI is there but its session file is gone.
    let bin = tmp.path().join("bin");
    std::fs::create_dir_all(&bin).expect("mkdir");
    let exe = fake_cli(&bin, "codex");
    std::fs::remove_file(&file).expect("rm");
    let c = plan(&s.summary, Some(exe.clone()), None);
    assert!(
        matches!(&c, Continuation::Reconstructed { reason } if reason.contains("gone")),
        "{c:?}"
    );
    // The folder it ran in is gone.
    let file = codex_fixture(tmp.path(), &work);
    let s2 = read_session(Harness::Codex, &file).expect("read");
    std::fs::remove_dir_all(&work).expect("rm");
    let c = plan(&s2.summary, Some(exe), None);
    assert!(
        matches!(&c, Continuation::Reconstructed { reason } if reason.contains("no longer exists")),
        "{c:?}"
    );
    // What is offered instead says what it is and what it lacks.
    let p = reconstruct(&s, "Now add tests", 4000);
    assert!(p.starts_with(RECONSTRUCTED));
    assert!(p.contains("Original model: gpt-5.5-codex"));
    assert!(p.contains("hidden state"));
}
