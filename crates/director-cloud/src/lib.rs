//! Director beyond one machine (spec Part X, §66-77): storage adapters,
//! Push to Cloud and Catch Up, jobs for remote compute with leases and
//! fencing, and the self-hostable relay.
//!
//! Storage, compute, connectivity, inference and synchronisation stay
//! separate (§66). Everything runs on infrastructure the user owns or
//! hosts; Director operates no service of its own. Every value is
//! encrypted on the device before it leaves ([`seal`]).

pub mod catalog;
pub mod folder;
pub mod forecast;
pub mod host;
pub mod jobs;
pub mod provision;
pub mod relay;
pub mod runtime;
pub mod s3;
pub mod seal;
pub mod store;
pub mod sync;

pub use folder::FolderStore;
pub use jobs::{Job, JobResult, JobView, Lease, Message, Queued, new_id};
pub use relay::{Invite, Pairing, Relay, RelayStore};
pub use runtime::{Budget, Runtime, RuntimeConfig, RuntimeStatus};
pub use s3::{Credentials, S3Config, S3Store};
pub use store::{Etag, ObjectStore, Put, StoreError};
pub use sync::{CatchUp, Cloud, CloudError, Fence, Head, PushPlan, PushReport};
