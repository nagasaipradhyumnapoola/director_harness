//! One turn at a time on a file that several change: the server, the app's
//! requests and a command each read it, change it and write it back. Without
//! a turn, one writes over what another just wrote.

use std::path::Path;

/// Keeps all others, in this program and in others, waiting. It is let go
/// when the value is dropped, so not over anything that takes long.
#[must_use = "it is let go when it is dropped"]
pub struct Held {
    file: std::fs::File,
}

impl Held {
    /// Of a file that is locked.
    pub(crate) const fn of(file: std::fs::File) -> Self {
        Self { file }
    }
}

/// Closing the file is not enough: a program that is being started in
/// another thread has a copy of it for a moment, and the lock with it.
impl Drop for Held {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// Waits for the turn called `name` in this folder.
pub fn hold(folder: &Path, name: &str) -> Result<Held, String> {
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    let at = folder.join(name);
    let f = std::fs::File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(&at)
        .map_err(|e| format!("{}: {e}", at.display()))?;
    f.lock().map_err(|e| format!("{}: {e}", at.display()))?;
    Ok(Held::of(f))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_is_let_go_although_a_program_that_starts_has_a_copy() {
        let d = tempfile::tempdir().expect("tmp");
        let held = hold(d.path(), "a.lock").expect("hold");
        let copy = held.file.try_clone().expect("copy");
        let other = std::fs::File::options()
            .write(true)
            .open(d.path().join("a.lock"))
            .expect("open");
        assert!(other.try_lock().is_err(), "it is held");
        drop(held);
        assert!(other.try_lock().is_ok(), "it is let go");
        drop(copy);
    }
}
