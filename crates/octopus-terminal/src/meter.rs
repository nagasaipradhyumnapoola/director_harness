//! What the programs in terminals use: memory and processor time of each
//! program together with everything it started.
//!
//! One look at the computer's processes serves every terminal. Processor
//! use is what was used since the look before, so the first look shows none.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

/// What one terminal's programs use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize)]
pub struct Usage {
    /// Bytes in memory.
    pub memory: u64,
    /// Percent of the whole computer: 100 is every core busy.
    pub cpu: f32,
    /// The program and those it started.
    pub processes: u32,
}

/// The memory of this computer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Computer {
    pub memory_total: u64,
    pub memory_used: u64,
}

/// Running terminals on this computer, by id, and the computer itself.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Load {
    pub terminals: BTreeMap<String, Usage>,
    pub computer: Computer,
}

#[derive(Default)]
pub(crate) struct Meter {
    system: Option<System>,
}

impl Meter {
    /// Looks at every process. Nothing where the platform cannot be read.
    pub(crate) fn look(&mut self) -> Option<&System> {
        if self.system.is_none() {
            self.system = System::new().ok();
        }
        let s = self.system.as_mut()?;
        s.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing().with_memory().with_cpu(),
        );
        s.refresh_memory();
        Some(s)
    }
}

/// The process `root` and all it started, as far as that is known. A child
/// is one that names it as parent and did not start before it: a number of
/// a process that ended can be used again.
pub(crate) fn tree(s: &System, root: u32) -> Vec<Pid> {
    let mut children: HashMap<Pid, Vec<Pid>> = HashMap::new();
    for (pid, p) in s.processes() {
        if let Some(parent) = p.parent()
            && let Some(q) = s.process(parent)
            && p.start_time() >= q.start_time()
        {
            children.entry(parent).or_default().push(*pid);
        }
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let mut todo = vec![Pid::from_u32(root)];
    while let Some(pid) = todo.pop() {
        if !seen.insert(pid) || s.process(pid).is_none() {
            continue;
        }
        out.push(pid);
        todo.extend(children.get(&pid).into_iter().flatten());
    }
    out
}

pub(crate) fn usage(s: &System, pids: &[Pid]) -> Usage {
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    let mut u = Usage::default();
    for p in pids.iter().filter_map(|p| s.process(*p)) {
        u.memory += p.memory();
        u.cpu += p.cpu_usage();
        u.processes += 1;
    }
    u.cpu /= cores as f32;
    u
}

pub(crate) fn computer(s: &System) -> Computer {
    Computer {
        memory_total: s.total_memory(),
        memory_used: s.used_memory(),
    }
}
