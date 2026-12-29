//! Where a run's words go. A run that has a process to itself prints them.
//! Runs that share one (ADR-107) each have a log of their own, and what is
//! said while a run is worked on goes to that run's log.

use std::{
    fmt::Arguments,
    fs::File,
    future::Future,
    io::Write,
    path::Path,
    sync::{Arc, Mutex},
};

/// The log of one run. What cannot be written is lost, as it is when the
/// disk is full and a program prints.
#[derive(Debug, Clone)]
pub struct Log(Arc<Mutex<Option<File>>>);

tokio::task_local! {
    static HERE: Log;
}

impl Log {
    /// Adds to the end of `file`.
    pub fn to(file: &Path) -> Self {
        let f = File::options().create(true).append(true).open(file);
        Self(Arc::new(Mutex::new(f.ok())))
    }

    pub fn line(&self, what: Arguments<'_>) {
        // One write for each line, so lines of parts of a run do not mix.
        let line = format!("{what}\n");
        if let Ok(mut f) = self.0.lock()
            && let Some(f) = f.as_mut()
        {
            let _ = f.write_all(line.as_bytes());
        }
    }

    /// Does `work`, whose words go to this log.
    pub async fn of<F: Future>(self, work: F) -> F::Output {
        HERE.scope(self, work).await
    }
}

/// Does `work`, which is about to become a task of its own, with its words
/// going where they go now.
pub fn along<F: Future>(work: F) -> impl Future<Output = F::Output> {
    let log = HERE.try_with(Clone::clone).ok();
    async move {
        match log {
            Some(l) => l.of(work).await,
            None => work.await,
        }
    }
}

/// A line of the result, on stdout.
pub fn out(what: Arguments<'_>) {
    if HERE.try_with(|l| l.line(what)).is_err() {
        println!("{what}");
    }
}

/// A line about how it goes, on stderr.
pub fn err(what: Arguments<'_>) {
    if HERE.try_with(|l| l.line(what)).is_err() {
        eprintln!("{what}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn runs_side_by_side_each_write_their_own_log() {
        let tmp = tempfile::tempdir().expect("tmp");
        let run = |name: &'static str| {
            let log = Log::to(&tmp.path().join(name));
            tokio::spawn(log.of(async move {
                for n in 0..50 {
                    out(format_args!("{name} {n}"));
                    tokio::task::yield_now().await;
                }
                // A task that a run starts belongs to the run.
                tokio::spawn(along(async move { err(format_args!("{name} part")) }))
                    .await
                    .expect("part");
            }))
        };
        let (a, b) = tokio::join!(run("a"), run("b"));
        a.and(b).expect("both");
        for name in ["a", "b"] {
            let text = std::fs::read_to_string(tmp.path().join(name)).expect("log");
            let lines: Vec<&str> = text.lines().collect();
            assert_eq!(lines.len(), 51, "{text}");
            assert!(lines.iter().all(|l| l.starts_with(name)), "{text}");
            assert_eq!(lines[50], format!("{name} part"));
        }
    }
}
