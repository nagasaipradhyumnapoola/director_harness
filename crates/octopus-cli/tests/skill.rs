//! The skill that teaches agents Octopus's commands names only commands and
//! options that there are.

use std::path::Path;
use std::process::Command;

fn octopus(home: &Path, args: &[&str]) -> (bool, String) {
    let bin = std::env::var_os("OCTOPUS_TEST_BIN")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_octopus").into());
    let out = Command::new(bin)
        .args(args)
        .env("OCTOPUS_HOME", home)
        .output()
        .expect("octopus");
    let said = [out.stdout, out.stderr].concat();
    (
        out.status.success(),
        String::from_utf8_lossy(&said).into_owned(),
    )
}

/// Every command in the text: the lines of its examples, and what it names
/// in a sentence.
fn commands(text: &str) -> Vec<Vec<String>> {
    let blocks = text.lines().filter(|l| l.starts_with("octopus "));
    let named = text
        .split('`')
        .skip(1)
        .step_by(2)
        .filter(|c| c.starts_with("octopus ") && !c.contains('\n'));
    let words = |l: &str| l.split_whitespace().skip(1).map(str::to_owned).collect();
    blocks.chain(named).map(words).collect()
}

#[test]
fn the_skill_for_agents_says_what_is_so() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/octopus");
    let Ok(text) = std::fs::read_to_string(file.join("SKILL.md")) else {
        eprintln!("skipped: the sources are not here");
        return;
    };
    let tmp = tempfile::tempdir().expect("tmp");
    let home = tmp.path().join("home");
    let all = commands(&text);
    assert!(all.len() > 30, "{}", all.len());
    for line in &all {
        // The command, then the one in it: `computer --app X read`.
        let (_, top) = octopus(&home, &[&line[0], "--help"]);
        let top = top.replace('\r', "");
        let inner = line[1..]
            .iter()
            .find(|w| top.contains(&format!("\n  {w}  ")) || top.contains(&format!("alias: {w}]")));
        let mut ask = vec![line[0].as_str()];
        ask.extend(inner.map(String::as_str));
        ask.push("--help");
        let (ok, help) = octopus(&home, &ask);
        assert!(ok, "{line:?}: {help}");
        if top.contains("Commands:") && line.len() > 1 {
            assert!(inner.is_some(), "no command in {line:?}");
        }
        for o in line.iter().take_while(|w| *w != "--") {
            if o.starts_with("--") {
                assert!(help.contains(o.as_str()), "{line:?} has no {o}: {help}");
            }
        }
    }
    // And Octopus's own agents can have it.
    let file = file.canonicalize().expect("path");
    let (ok, said) = octopus(&home, &["skills", "import", &file.display().to_string()]);
    assert!(ok && said.contains("octopus"), "{said}");
}

#[test]
fn shells_are_told_the_commands() {
    let tmp = tempfile::tempdir().expect("tmp");
    for shell in ["bash", "zsh", "fish", "powershell"] {
        let (ok, text) = octopus(tmp.path(), &["completions", shell]);
        assert!(ok && text.contains("orchestrate"), "{shell}: {text}");
    }
}
