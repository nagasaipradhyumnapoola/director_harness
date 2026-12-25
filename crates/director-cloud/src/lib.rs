//! Director beyond one machine (spec Part X, §66-77): storage adapters,
//! Push to Cloud and Catch Up, jobs for remote compute with leases and
//! fencing, and the self-hostable relay.
//!
//! Storage, compute, connectivity, inference and synchronisation stay
//! separate (§66). Everything runs on infrastructure the user owns or
//! hosts; Director operates no service of its own. Every value is
//! encrypted on the device before it leaves ([`seal`]).

pub mod browse;
pub mod catalog;
pub mod folder;
pub mod forecast;
pub mod host;
pub mod jobs;
pub mod live;
pub mod load;
pub mod provision;
pub mod push;
pub mod relay;
pub mod runtime;
pub mod s3;
pub mod seal;
pub mod signin;
pub mod store;
pub mod sync;

/// Runs `f` while no other program of this user is in the same part for the
/// same `name`, for files that are read, changed and written back.
pub(crate) fn alone<T>(
    home: &std::path::Path,
    name: &str,
    f: impl FnOnce() -> T,
) -> std::io::Result<T> {
    std::fs::create_dir_all(home)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(home.join(format!("{name}.lock")))?;
    lock.lock()?;
    // Closing the file ends the lock, also when this program dies.
    Ok(f())
}

pub use folder::FolderStore;
pub use jobs::{Job, JobResult, JobView, Lease, Message, Queued, new_id};
pub use push::{Notice, Told};
pub use relay::{Invite, Pairing, Relay, RelayStore};
pub use runtime::{Budget, Runtime, RuntimeConfig, RuntimeStatus};
pub use s3::{Credentials, S3Config, S3Store};
pub use store::{Etag, ObjectStore, Put, StoreError};
pub use sync::{CatchUp, Cloud, CloudError, Fence, Head, PushPlan, PushReport};
