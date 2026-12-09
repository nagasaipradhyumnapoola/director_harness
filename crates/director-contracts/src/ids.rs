//! Prefixed ULID identifiers (`tsk_01J...`). The prefix makes IDs self-describing
//! in logs and prevents passing a run id where a task id is expected.

use std::{fmt, str::FromStr};

use serde::{Deserialize, Deserializer, Serialize, Serializer, de};
use ulid::Ulid;

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum IdError {
    #[error("expected prefix `{expected}_`, got `{got}`")]
    Prefix { expected: &'static str, got: String },
    #[error("invalid ULID: {0}")]
    Ulid(#[from] ulid::DecodeError),
}

macro_rules! define_id {
    ($(#[$doc:meta])* $name:ident, $prefix:literal) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(Ulid);

        impl $name {
            pub const PREFIX: &'static str = $prefix;

            pub fn new() -> Self {
                Self(Ulid::generate())
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}_{}", $prefix, self.0)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                fmt::Display::fmt(self, f)
            }
        }

        impl FromStr for $name {
            type Err = IdError;

            fn from_str(s: &str) -> Result<Self, IdError> {
                let rest = s
                    .strip_prefix(concat!($prefix, "_"))
                    .ok_or_else(|| IdError::Prefix { expected: $prefix, got: s.to_owned() })?;
                Ok(Self(Ulid::from_string(rest)?))
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.collect_str(self)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let raw = String::deserialize(d)?;
                raw.parse().map_err(de::Error::custom)
            }
        }
    };
}

define_id!(/// A durable project.
    ProjectId, "prj");
define_id!(/// A durable logical conversation.
    SessionId, "ses");
define_id!(/// A unit of requested work.
    TaskId, "tsk");
define_id!(/// One attempt to complete a task.
    RunId, "run");
define_id!(/// A Goal Contract.
    GoalId, "gol");
define_id!(/// An acceptance criterion inside a Goal Contract.
    CriterionId, "crt");
define_id!(/// A piece of verification evidence.
    EvidenceId, "evd");
define_id!(/// A journal event.
    EventId, "evt");
define_id!(/// One tool invocation requested by the model.
    InvocationId, "inv");
define_id!(/// A project memory record (spec §32).
    MemoryId, "mem");
define_id!(/// A Failure Record: one diagnosed failure (spec §25).
    FailureId, "flr");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_string_and_json() {
        let id = TaskId::new();
        let text = id.to_string();
        assert!(text.starts_with("tsk_"));
        assert_eq!(text.parse::<TaskId>(), Ok(id));

        let json = serde_json::to_string(&id).expect("serialise");
        assert_eq!(serde_json::from_str::<TaskId>(&json).expect("parse"), id);
    }

    #[test]
    fn rejects_wrong_prefix() {
        let run = RunId::new().to_string();
        assert!(matches!(run.parse::<TaskId>(), Err(IdError::Prefix { .. })));
    }
}
