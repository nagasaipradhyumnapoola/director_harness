//! One turn at a time on a file that several change: the server, the app's
//! requests and a command each read it, change it and write it back. Without
//! a turn, one writes over what another just wrote.

use std::path::Path;

/// Keeps all others, in this program and in others, waiting. It is let go
/// when the value is dropped, so not over anything that takes long.
#[must_use = "it is let go when it is dropped"]
pub struct Held {
    _file: std::fs::File,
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
    Ok(Held { _file: f })
}
