//! The skill that teaches agents Director's commands names only commands and
//! options that there are.

use std::path::Path;
use std::process::Command;

fn director(home: &Path, args: &[&str]) -> (bool, String) {
    let bin = std::env::var_os("DIRECTOR_TEST_BIN")
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_director").into());
    let out = Command::new(bin)
        .args(args)
        .env("DIRECTOR_HOME", home)
        .output()
        .expect("director");
    let said = [out.stdout, out.stderr].concat();
    (
        out.status.success(),
        String::from_utf8_lossy(&said).into_owned(),
    )
}

/// Every command in the text: the lines of its examples, and what it names
/// in a sentence.
fn commands(text: &str) -> Vec<Vec<String>> {
    let blocks = text.lines().filter(|l| l.starts_with("director "));
    let named = text
        .split('`')
        .skip(1)
        .step_by(2)
        .filter(|c| c.starts_with("director ") && !c.contains('\n'));
    let words = |l: &str| l.split_whitespace().skip(1).map(str::to_owned).collect();
    blocks.chain(named).map(words).collect()
}

#[test]
fn the_skill_for_agents_says_what_is_so() {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../skills/director");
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
        let (_, top) = director(&home, &[&line[0], "--help"]);
        let top = top.replace('\r', "");
        let inner = line[1..]
            .iter()
            .find(|w| top.contains(&format!("\n  {w}  ")) || top.contains(&format!("alias: {w}]")));
        let mut ask = vec![line[0].as_str()];
        ask.extend(inner.map(String::as_str));
        ask.push("--help");
        let (ok, help) = director(&home, &ask);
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
    // And Director's own agents can have it.
    let file = file.canonicalize().expect("path");
    let (ok, said) = director(&home, &["skills", "import", &file.display().to_string()]);
    assert!(ok && said.contains("director"), "{said}");
}
