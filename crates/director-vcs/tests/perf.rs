//! How long the version store takes on a large project (spec §129,
//! performance). Ignored by default; run in release to measure:
//! `cargo test --release -p director-vcs --test perf -- --ignored --nocapture`.
//! The bounds are loose enough for a slow CI machine and catch only a
//! regression by an order of magnitude, such as losing the stat cache.

use std::path::Path;
use std::time::{Duration, Instant};

use director_tools::Workspace;
use director_vcs::{Checkpoint, CheckpointKind, Vcs};

const FILES: usize = 10_000;

fn tree(root: &Path) {
    for i in 0..FILES {
        let dir = root.join(format!("src/m{:03}", i / 100));
        std::fs::create_dir_all(&dir).expect("mkdir");
        let body = format!("pub fn f{i}() -> usize {{ {i} }}\n").repeat(20);
        std::fs::write(dir.join(format!("f{i}.rs")), body).expect("write");
    }
}

fn timed<T>(what: &str, f: impl FnOnce() -> T) -> (T, Duration) {
    let t = Instant::now();
    let v = f();
    let d = t.elapsed();
    println!("{what}: {:.0} ms", d.as_secs_f64() * 1000.0);
    (v, d)
}

#[test]
#[ignore = "a measurement; run in release with --ignored"]
fn checkpoints_and_status_on_ten_thousand_files() {
    let tmp = tempfile::tempdir().expect("tmp");
    let root = tmp.path().join("p");
    tree(&root);
    let vcs = Vcs::init(&tmp.path().join("state/vcs")).expect("init");
    let ws = Workspace::new(&root).expect("ws");
    let cp = |what: &str| {
        vcs.checkpoint(&ws, Checkpoint::new(CheckpointKind::User, what))
            .expect("checkpoint")
    };
    let (_, first) = timed("first checkpoint (hash and store every file)", || {
        cp("first")
    });
    let (_, status) = timed("status, nothing changed", || {
        vcs.status(&ws).expect("status")
    });
    std::fs::write(root.join("src/m000/f0.rs"), "changed\n").expect("write");
    let (changes, one) = timed("status, one file changed", || {
        vcs.status(&ws).expect("status")
    });
    assert_eq!(changes.modified.len(), 1);
    let (_, second) = timed("checkpoint of one change", || cp("second"));
    // Unchanged files are not read again: the second pass is far cheaper.
    assert!(
        status * 3 < first + Duration::from_millis(300),
        "{status:?} vs {first:?}"
    );
    assert!(
        second < first + Duration::from_millis(300),
        "{second:?} vs {first:?}"
    );
    assert!(one < Duration::from_secs(20) && second < Duration::from_secs(30));
}
