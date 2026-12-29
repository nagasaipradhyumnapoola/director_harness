//! Octopus's own programs give memory back as soon as they are done with it
//! (ADR-107).
//!
//! macOS keeps what a program let go for its next use, separately for each
//! processor. With twenty agents that was 25 MB beside the 8 MB in use. Its
//! allocator has a mode that gives it back, which a variable turns on at the
//! start of a program and nothing can later. A system that does not know the
//! variable ignores it.

/// The variable and its value, where there is one.
pub const SPARING: Option<(&str, &str)> = if cfg!(target_os = "macos") {
    Some(("MallocSpaceEfficient", "1"))
} else {
    None
};

/// Goes on as the same program in that mode, when it is not in it yet. The
/// process stays the same one. Where it cannot be done, nothing changes.
pub fn go_sparing() {
    #[cfg(unix)]
    if let Some((name, value)) = SPARING
        && std::env::var_os(name).is_none()
        && let Ok(exe) = std::env::current_exe()
    {
        use std::os::unix::process::CommandExt;
        let _ = std::process::Command::new(exe)
            .args(std::env::args_os().skip(1))
            .env(name, value)
            .exec();
    }
}
