# Memory use

How much memory (RAM) Octopus holds, how [jcode](https://github.com/1jehuang/jcode) keeps it low, and what of that is here. The agent's long-term memory is another matter: see [ARCHITECTURE.md](ARCHITECTURE.md). The decisions are in [ADR-107](ARCHITECTURE_DECISIONS.md).

## Results

MB held on a Mac (macOS 26.6, Apple silicon, 10 processors, 24 GB), the median of three runs, 2026-12-28. "Before" is `d455c37`. What each word means is under [How it is measured](#how-it-is-measured).

| Workload | Octopus before | Octopus now | jcode | Resident before / now / jcode |
|:--|--:|--:|--:|--:|
| Server or daemon at rest | 31.3 | **4.4** | 39.7 | 43 / 20 / 67 |
| 1 agent at work | 39.0 | **8.8** | 42.0 | 70 / 49 / 77 |
| 5 agents at work | 70.6 | **11.6** | 46.1 | 164 / 59 / 81 |
| 10 agents at work | 110.3 | **13.9** | 50.2 | 281 / 67 / 85 |
| 20 agents at work | 189.5 | **20.9** | 58.8 | 516 / 85 / 94 |
| Orchestrator with 1 worker | 40.5 | **8.9** | – | 74 / 52 / – |
| Orchestrator with 5 workers | 45.2 | **10.1** | – | 79 / 56 / – |
| Orchestrator with 10 workers | 51.0 | **11.2** | – | 85 / 60 / – |
| 1 terminal | 36.3 | **6.5** | – | 53 / 28 / – |
| 5 terminals | 47.5 | **12.1** | – | 64 / 40 / – |
| 10 terminals | 62.9 | **22.5** | – | 79 / 52 / – |
| 20 terminals | 90.3 | **37.3** | – | 107 / 78 / – |
| 1 chat with an agent of another vendor | 32.4 | **4.9** | – | 50 / 28 / – |
| 5 chats with an agent of another vendor | 35.7 | **6.8** | – | 53 / 31 / – |
| 10 chats with an agent of another vendor | 37.6 | **9.5** | – | 55 / 34 / – |
| 20 chats with an agent of another vendor | 44.0 | **13.8** | – | 61 / 40 / – |
| One run of 10 turns on the command line | 8.1 | **4.0** | 43.0 | 24 / 23 / 78 |
| One run of 40 turns on the command line | 9.9 | **5.0** | 50.5 | 25 / 25 / 85 |
| One run of 400 turns on the command line | 23.4 | **13.4** | – | 39 / 37 / – |

- **Each further agent** takes 0.6 MB; it took 7.9. With jcode it is 0.9.
- **jcode is a rough neighbour, not a race.** It was measured on a Mac, where the part of it that gives memory back does nothing; its authors tune it on Linux. Its daemon also does things ours does not. A dash is a workload it was not given. Its long session is one session of its daemon; ours is one run of its own.
- **The programs of others are not in the table:** 20 shells hold 44 MB, and the 20 stand-ins for agents of other vendors 144 MB. A real one holds far more than a stand-in.

The desktop app at rest, with its window open and no server, the median of three. Both were built without link-time optimisation, to save time, so a released app may differ a little:

| | Before | Now |
|:--|--:|--:|
| Our own process | 56.4 | **21.5** |
| The window, drawn by WebKit in processes of its own | 102.7 | 103.1 |
| All | 159.0 | **124.4** |

**Not measured:** Linux and Windows. All but the allocator's mode applies there too, but there are no numbers and no limits for them.

## How it is measured

```bash
cargo build --release -p octopus-cli
python3 benchmarks/memory/measure.py --counts 1 5 10 20 --repeats 3   # the table above, about 4 minutes
python3 benchmarks/memory/measure.py --check                          # against limits.json, as CI does
python3 benchmarks/memory/jcode.py path/to/jcode --counts 1 5 10 20 --long 10 40
python3 benchmarks/memory/desktop.py path/to/octopus-desktop          # only on a Mac
```

- **Held** is what the computer would get back if the process ended: the physical footprint on a Mac, which Activity Monitor calls "Memory", and the proportional share (PSS) on Linux. **Resident** counts the program's own code in full for every process, so it says too much of several processes of one program.
- **The program is the real one**, in a home of its own that is removed. Only the model is a script: every agent reads five files of 12 KB, one a turn, and is measured seven seconds into waiting for its next answer, as agents spend most of their time.
- **Octopus is told apart from what it starts.** Shells and the agents of other vendors are under "other programs". They are not ours to make smaller: twenty shells hold 44 MB.
- **jcode is measured the same way**, with the same model, files and wait, in a sandbox that reaches only this computer. It was built from source at commit `3cfcccc` (version 1.12.0) with optimisation level 3; its own releases use level 1 and are smaller on disk.
- **Noise:** three runs were within about 10% of each other, and those of terminals within 20%. The limits in `limits.json` are half as much again as the most of three runs, and at least 3 MB more. The old version fails them.

## How jcode does it

Read from its source at `3cfcccc` (MIT). Its published numbers are its own, from Linux, and were not repeated here: 56.1 MiB for one session without a terminal and 0.67 MiB for each further one ([session-pss-2026-12-20.md](https://github.com/1jehuang/jcode/blob/3cfcccca63d7eb20ec082931964bf35c00a71dd2/docs/benchmarks/session-pss-2026-12-20.md)).

| What it does | Where | Here |
|:--|:--|:--|
| One daemon has all sessions as tasks; a terminal is a thin client | `docs/SERVER_ARCHITECTURE.md`, `crates/jcode-app-core/src/server/` | **Taken over** for runs: they share a process. It is not the server, so runs still outlive it |
| Frees heap that is no longer used: `malloc_trim` on glibc, a purge with jemalloc, by a watchdog when 64 MiB (8 for short-lived servers) could go | `crates/jcode-base/src/process_memory.rs:492-660`, `crates/jcode-app-core/src/server.rs:507-521` | **Done in another way.** On macOS it does nothing. We use a mode of the system's allocator there. Nothing yet on Linux and Windows, where we have not measured |
| Writes a request from borrowed data and lets go of it before waiting for the network; tool lists are shared | `docs/MEMORY_BUDGET.md` | **Taken over** for the request: it is written once, and the tree it is written from is dropped before the wait. The list of tools is still copied, 24 KB for each agent |
| Limits on every tool's output: 30,000 characters of a command, 40,000 of a page | `crates/jcode-app-core/src/`: `tool/bash.rs:27`, `tool/webfetch.rs:12`, `agent/tools.rs:5` | **Was here** for what a model sees (16 KB). What a command prints was read whole before that; now 4 MB of its start and of its end are kept |
| Caches that can be made again are dropped after 30 minutes at rest; transcripts stay | `docs/SESSION_HIBERNATION.md` | **Taken over in kind:** database connections, our largest such cache, are closed after three seconds. Transcripts stay here too |
| At most four worker threads for clients | `src/cli/startup.rs:17` | **Left out.** A resting thread holds 16 to 32 KB, and the server and the runs need all processors at times |
| Sessions are files: a snapshot and a journal that is added to | `crates/jcode-base/src/session/persistence.rs` | **Was here:** the journal is SQLite |
| Size limits on every cache of its terminal interface, and reuse of the last frame | `crates/jcode-tui-messages/src/cache.rs:76`, `crates/jcode-tui-mermaid/src/lib.rs:464-716` | **Does not apply:** our interface is a web page. The buffer of a terminal now never takes more than the 2 MB it is to keep |
| The model for embeddings is optional, and unloaded at rest | `Cargo.toml:236`, `crates/jcode-app-core/src/server.rs` near 1070 | **Does not apply:** Octopus has none |
| Small programs: optimisation level 1, one unit for `regex-syntax` | `Cargo.toml` | **Left out.** Code is read from its file and is not in what is held |

No code of jcode was copied.

## What it was

Found by profiling (`heap`, `vmmap` and `malloc_history`), the largest first. They were fixed one after the other and measured after each, some of them only once, so the steps are less exact than the table above.

| Cause | Change | Effect |
|:--|:--|:--|
| One pattern that finds keys in logs knew the letters of every language, although keys are ASCII. The server used it once and kept 14 MB, and as much again in holes | The pattern is ASCII; an address is only looked for where there is an `@` | Idle server 31.1 → 8.4 MB |
| A process for each run: 8 MB each, 32 MB resident | Runs share one process | 20 agents about 168 → 62 MB |
| Four database connections for each project, kept while an agent waits | They are closed after three seconds at rest | 62 → 57 MB held, and 15 of 26 MB less in use |
| macOS keeps freed memory for each processor: 25 of 33 MB of the shared process | The allocator's sparing mode | 57 → 20 MB; idle server 8.7 → 4.4 MB |
| Request bodies as a tree of JSON, held for as long as the model answers | Written once, and let go of before the wait | 1.5 MB of 26 MB in use with 20 agents |
| The buffer of a terminal could take twice what it keeps | It makes room first | 20 terminals 90 → 37 MB, with the mode above |
| What a command prints was read whole before it was cut | 4 MB of each end are kept | Bounded, where it was not |

What was left as it is:

- **Transcripts of sleeping chats** stay in memory: 0.5 MB for a chat of 512 KB. They are shown at once when the chat is opened, and jcode keeps them too.
- **A long run keeps its whole conversation,** although old tool output is masked for the model: a later attempt may be allowed to see it.
- **A model that thinks adds its sealed thinking to that** (ADR-108). With 3,200 characters at every call, 10 agents at work held 14 MB as before, and a run of 400 turns stayed under the 12 MB of one without thinking (`measure.py --thinking`).
- **The page of the desktop app** is most of what the app holds now, and is drawn by WebKit.
