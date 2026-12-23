//! The Orchestrator, RSI and other agents open one project's versions at
//! the same moment, each in a process of its own. None may be refused for
//! it, and none may start a history that the others cannot read.

use std::sync::{Arc, Barrier};

use director_vcs::Vcs;
use director_vcs::refs::{Lock, Refs};

const WHO: usize = 8;

fn all_at_once<T: Send + 'static>(f: impl Fn(usize) -> T + Send + Sync + 'static) -> Vec<T> {
    let (f, gate) = (Arc::new(f), Arc::new(Barrier::new(WHO)));
    let who: Vec<_> = (0..WHO)
        .map(|n| {
            let (f, gate) = (f.clone(), gate.clone());
            std::thread::spawn(move || {
                gate.wait();
                f(n)
            })
        })
        .collect();
    who.into_iter().map(|t| t.join().expect("thread")).collect()
}

#[test]
fn the_first_to_come_starts_the_history_for_all() {
    for _ in 0..20 {
        let tmp = tempfile::tempdir().expect("tmp");
        let dir = tmp.path().join("vcs");
        let mut seen = all_at_once(move |_| {
            let v = Vcs::init(&dir).expect("init");
            v.identity().expect("identity")
        });
        seen.sort();
        seen.dedup();
        assert_eq!(seen.len(), 1, "they do not share one history");
    }
}

#[test]
fn whoever_looks_does_not_stop_whoever_writes() {
    let tmp = tempfile::tempdir().expect("tmp");
    let refs = tmp.path().join("refs.json");
    Refs::default().save(&refs).expect("save");
    let done = all_at_once(move |n| {
        for _ in 0..40 {
            if n % 2 == 0 {
                Refs::default().save(&refs).map_err(|e| e.to_string())?;
            } else {
                Refs::load(&refs).map_err(|e| e.to_string())?;
            }
        }
        Ok::<_, String>(())
    });
    for d in done {
        d.expect("refused");
    }
}

#[test]
fn a_lock_that_is_let_go_can_be_taken() {
    let tmp = tempfile::tempdir().expect("tmp");
    let lock = tmp.path().join("lock");
    let done = all_at_once(move |_| {
        for _ in 0..10 {
            drop(Lock::acquire(&lock).map_err(|e| e.to_string())?);
        }
        Ok::<_, String>(())
    });
    for d in done {
        d.expect("refused");
    }
}
