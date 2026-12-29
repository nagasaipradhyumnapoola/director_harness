"""How much memory a tree of processes holds.

One number is compared everywhere, `held`: what the computer would get back
if the process ended.

* macOS: the physical footprint, which Activity Monitor calls "Memory". It
  counts memory that was compressed, and leaves out pages of files that can
  be read again.
* Linux: the proportional set size (PSS), where a page shared by several
  processes is divided among them.

The resident size (RSS) is told beside it. It counts a program's own code in
full for every process that runs it, so it says too much of many processes
of one program.
"""

from __future__ import annotations

import ctypes
import os
import subprocess
import sys
from dataclasses import dataclass


@dataclass(frozen=True)
class Memory:
    held: int
    rss: int
    # The most it ever held. Zero where the system does not tell.
    peak: int = 0


class _Usage(ctypes.Structure):
    """`rusage_info_v4` of macOS's <sys/resource.h>."""

    _fields_ = [("uuid", ctypes.c_uint8 * 16)] + [
        (name, ctypes.c_uint64)
        for name in (
            "user_time", "system_time", "pkg_idle_wkups", "interrupt_wkups", "pageins",
            "wired_size", "resident_size", "phys_footprint", "proc_start_abstime",
            "proc_exit_abstime", "child_user_time", "child_system_time", "child_pkg_idle_wkups",
            "child_interrupt_wkups", "child_pageins", "child_elapsed_abstime",
            "diskio_bytesread", "diskio_byteswritten", "cpu_time_qos_default",
            "cpu_time_qos_maintenance", "cpu_time_qos_background", "cpu_time_qos_utility",
            "cpu_time_qos_legacy", "cpu_time_qos_user_initiated",
            "cpu_time_qos_user_interactive", "billed_system_time", "serviced_system_time",
            "logical_writes", "lifetime_max_phys_footprint", "instructions", "cycles",
            "billed_energy", "serviced_energy", "interval_max_phys_footprint",
            "runnable_time",
        )
    ]


def memory(pid: int) -> Memory | None:
    """What one process holds; `None` when it is gone or not ours to ask."""
    if sys.platform == "darwin":
        lib = ctypes.CDLL("/usr/lib/libproc.dylib", use_errno=True)
        usage = _Usage()
        if lib.proc_pid_rusage(pid, 4, ctypes.byref(usage)) != 0:
            return None
        return Memory(usage.phys_footprint, usage.resident_size, usage.lifetime_max_phys_footprint)
    try:
        with open(f"/proc/{pid}/smaps_rollup", encoding="ascii") as f:
            next(f, None)  # The range of addresses; the amounts follow.
            found = {line.split()[0]: int(line.split()[1]) * 1024 for line in f}
        return Memory(found["Pss:"], found["Rss:"])
    except (OSError, KeyError):
        return None


@dataclass(frozen=True)
class Process:
    pid: int
    parent: int
    command: str


def processes() -> dict[int, Process]:
    out = subprocess.run(["ps", "-axo", "pid=,ppid=,comm="], capture_output=True, text=True, check=True)
    found = {}
    for line in out.stdout.splitlines():
        pid, parent, command = line.split(None, 2)
        found[int(pid)] = Process(int(pid), int(parent), command)
    return found


def tree(root: int, all_: dict[int, Process] | None = None) -> list[Process]:
    """`root` and everything it started, directly or not."""
    all_ = processes() if all_ is None else all_
    children: dict[int, list[int]] = {}
    for p in all_.values():
        children.setdefault(p.parent, []).append(p.pid)
    out, todo, seen = [], [root], set()
    while todo:
        pid = todo.pop()
        if pid in all_ and pid not in seen:
            seen.add(pid)
            out.append(all_[pid])
            todo += children.get(pid, [])
    return out


@dataclass
class Sample:
    """The memory of a tree, ours apart from that of other programs."""

    root: Memory
    ours: list[Memory]
    others: list[Memory]

    @property
    def held(self) -> int:
        return sum(m.held for m in self.ours)

    @property
    def rss(self) -> int:
        return sum(m.rss for m in self.ours)

    @property
    def held_by_others(self) -> int:
        return sum(m.held for m in self.others)


def sample(root: int, name: str) -> Sample:
    """Processes whose program is called `name` are ours."""
    ours, others = [], []
    first = memory(root)
    if first is None:
        raise RuntimeError(f"process {root} is gone")
    for p in tree(root):
        m = first if p.pid == root else memory(p.pid)
        if m is not None:
            same = p.pid == root or os.path.basename(p.command) == name
            (ours if same else others).append(m)
    return Sample(first, ours, others)
