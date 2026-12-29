"""How much memory Octopus needs, on this computer.

    python benchmarks/memory/measure.py                       # every workload, 1 and 10 at once
    python benchmarks/memory/measure.py --counts 1 5 10 20 --repeats 3    # all of docs/MEMORY_USE.md
    python benchmarks/memory/measure.py --only idle agents    # some of them
    python benchmarks/memory/measure.py --check               # against limits.json
    python benchmarks/memory/measure.py --out before.json

Runs the real release build of `octopus` in a home of its own that is
removed afterwards. The model is a script (`scripted.py`), so nothing is
spent and nothing leaves the computer; the server, the runs, the tools, the
terminals and the chats are the real ones. Workloads run side by side, each
with a server of its own: what a process holds does not depend on its
neighbours, as its time would. See docs/MEMORY_USE.md for what
the numbers mean.
"""

from __future__ import annotations

import argparse
import json
import os
import platform
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from typing import Any, Callable

sys.path.insert(0, str(Path(__file__).resolve().parent))
import processes  # noqa: E402
import scripted  # noqa: E402

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
MB = 1024 * 1024
COUNTS = (1, 10)
# What every agent reads before it is measured: files of 12 KB, one a turn.
TURNS = 5
FILE_BYTES = 12_000
# Time for what was started to come to rest: a model takes this long to answer.
SETTLE = 7.0


def until(what: str, ready: Callable[[], Any], timeout: float = 60) -> Any:
    end = time.monotonic() + timeout
    while time.monotonic() < end:
        if found := ready():
            return found
        time.sleep(0.05)
    raise TimeoutError(what)


class Octopus:
    """`octopus serve` in a home of its own, with a scripted model."""

    def __init__(self, exe: Path, work: Path, model: scripted.Model) -> None:
        self.exe, self.work, self.home = exe, work, work / "home"
        programs = work / "bin"
        programs.mkdir(exist_ok=True)
        shim = programs / "opencode"
        shim.write_text(f'#!/bin/sh\nexec "{sys.executable}" -I "{HERE / "fake_agent.py"}"\n')
        shim.chmod(0o755)
        # Nothing of the user's: no keys, no accounts, no settings.
        user = work / "user"
        user.mkdir(exist_ok=True)
        self.env = {
            "PATH": f"{programs}:/usr/bin:/bin:/usr/sbin:/sbin",
            "HOME": str(user),
            "SHELL": "/bin/sh",
            "TERM": "xterm-256color",
            "TMPDIR": str(work),
            "LANG": "en_US.UTF-8",
            "OCTOPUS_HOME": str(self.home),
            "OCTOPUS_OPENAI_COMPATIBLE_BASE_URL": f"{model.url}/v1",
            "OCTOPUS_ANTHROPIC_BASE_URL": model.url,
            "ANTHROPIC_API_KEY": "not-a-key",
            "GIT_CONFIG_GLOBAL": os.devnull,
        } | {k: v for k, v in os.environ.items() if k.startswith(("OCTOPUS_MEMORY_", "Malloc"))}
        self.start()

    def start(self) -> None:
        info = self.home / "server" / "server.json"
        info.unlink(missing_ok=True)
        self.log = open(self.work / "serve.log", "ab")
        self.process = subprocess.Popen(
            [self.exe, "serve", "--port", "0"], env=self.env, stdin=subprocess.DEVNULL,
            stdout=self.log, stderr=self.log, start_new_session=True,
        )

        def ready() -> dict[str, Any] | None:
            if self.process.poll() is not None:
                raise RuntimeError(f"octopus serve ended: {(self.work / 'serve.log').read_text()}")
            try:
                return json.loads(info.read_text())
            except (OSError, ValueError):
                return None

        self.base = f"http://127.0.0.1:{until('the server', ready)['port']}/api/v1"
        self.token = (self.home / "server" / "token").read_text().strip()

    def ask(self, path: str, body: Any = None) -> Any:
        r = urllib.request.Request(
            self.base + path,
            data=None if body is None else json.dumps(body).encode(),
            headers={"Authorization": f"Bearer {self.token}", "Content-Type": "application/json"},
        )
        try:
            with urllib.request.urlopen(r, timeout=60) as answer:
                return json.loads(answer.read() or b"null")
        except urllib.error.HTTPError as e:
            raise RuntimeError(f"{path}: {e.code} {e.read().decode(errors='replace')}") from e

    def project(self, name: str) -> str:
        """A repository with 40 files for agents to read."""
        repo = self.work / "repos" / name
        repo.mkdir(parents=True)
        line = "The quick brown fox jumps over the lazy dog, line {:05}.\n"
        for i in range(40):
            text = "".join(line.format(i * 1000 + n) for n in range(FILE_BYTES // len(line.format(0))))
            (repo / f"part{i}.txt").write_text(text)
        git = ["git", "-C", str(repo), "-c", "user.name=t", "-c", "user.email=t@example.invalid"]
        for args in (["init", "-q", "-b", "main"], ["add", "-A"], ["commit", "-q", "-m", "start"]):
            subprocess.run([*git, *args], check=True, env=self.env)
        return self.ask("/projects", {"repo": str(repo)})["id"]

    def sample(self) -> processes.Sample:
        return processes.sample(self.process.pid, self.exe.name)

    def stop(self) -> None:
        if self.process.poll() is None:
            self.process.send_signal(signal.SIGTERM)
            try:
                self.process.wait(20)
            except subprocess.TimeoutExpired:
                os.killpg(self.process.pid, signal.SIGKILL)
                self.process.wait()
        self.log.close()


def numbers(s: processes.Sample) -> dict[str, Any]:
    """In MB, the unit of every number that is told."""
    return {
        "held": round(s.held / MB, 2),
        "server": round(s.root.held / MB, 2),
        "rss": round(s.rss / MB, 2),
        "processes": len(s.ours),
        "others": round(s.held_by_others / MB, 2),
        "peak": round(max(m.peak for m in s.ours) / MB, 2),
    }


# --------------------------------------------------------------- workloads

Bench = Callable[["Place"], dict[str, Any]]

# With --thinking, one whose sealed thinking is kept and sent back.
MODEL = "openai-compatible/scripted"


class Place:
    """Where one workload runs, and what it starts there."""

    def __init__(self, exe: Path, counts: tuple[int, ...], turns: int) -> None:
        self.exe, self.counts, self.turns = exe, counts, turns
        # Short: the path of a Unix socket is at most 104 bytes on macOS.
        self.work = Path(tempfile.mkdtemp(prefix="oct-mem-", dir="/tmp" if os.path.isdir("/tmp") else None)).resolve()
        self.model = scripted.Model()
        self.octopus = Octopus(exe, self.work, self.model)

    def end(self) -> None:
        self.model.release()
        self.octopus.stop()
        self.model.close()
        shutil.rmtree(self.work, ignore_errors=True)


def idle(p: Place) -> dict[str, Any]:
    """The server, with nothing to do."""
    time.sleep(5)
    return {"0": numbers(p.octopus.sample())}


def ended(o: Octopus, ids: list[str]) -> bool:
    return all(r["status"] != "running" for i in ids for r in o.ask(f"/projects/{i}/runs"))


def agents(p: Place, count: int, turns: int) -> dict[str, Any]:
    """`count` native agents, each in a project of its own, mid-task."""
    o = p.octopus
    ids = [o.project(f"p{i}") for i in range(count)]
    for i in ids:
        o.ask(f"/projects/{i}/runs", {"task": scripted.TASK.format(turns=turns), "model": MODEL})
    try:
        p.model.wait_for(count, 60 + turns, lambda: ended(o, ids))
    except TimeoutError as e:
        logs = [log.read_text()[-600:] for log in o.home.glob("projects/*/runs/*.log")]
        raise TimeoutError(f"{e}\n" + "\n".join(logs)) from e
    time.sleep(SETTLE)
    during = numbers(o.sample())
    p.model.release()

    until("the runs to end", lambda: ended(o, ids), 60)
    time.sleep(SETTLE)
    return during | {"after": numbers(o.sample())["held"], "largest_request": p.model.largest}


def orchestrator(p: Place, count: int) -> dict[str, Any]:
    """One orchestration with `count` workers at work at once."""
    o = p.octopus
    i = o.project("team")
    o.ask(f"/projects/{i}/orchestrator/settings",
          {"model": MODEL, "worker_model": MODEL, "max_workers": count})
    o.ask(f"/projects/{i}/orchestrator/start", {"goal": scripted.GOAL.format(workers=count, turns=p.turns)})
    p.model.wait_for(count, 60)
    time.sleep(SETTLE)
    return numbers(o.sample())


def terminals(p: Place, count: int) -> dict[str, Any]:
    """`count` terminals that each printed 4 MB."""
    o = p.octopus
    i = o.project("shells")
    line = "x" * 99
    o.ask(f"/projects/{i}/commands", {"name": "flood", "command": f"yes {line} | head -c 4000000; echo; sleep 600"})
    for _ in range(count):
        o.ask(f"/projects/{i}/terminals", {"command": "flood", "cols": 120, "rows": 40})
    time.sleep(SETTLE + count * 0.3)
    return numbers(o.sample())


def _chat(o: Octopus, project: str, kilobytes: int) -> None:
    chat = o.ask(f"/projects/{project}/chats", {"agent": "opencode", "prompt": f"say {kilobytes}", "permissions": "ask"})
    chat = chat.get("chat", chat)["id"]

    def settled() -> bool:
        c = next(c for c in o.ask(f"/projects/{project}/chats") if c["id"] == chat)
        if c["status"] in ("failed", "needs_sign_in"):
            raise RuntimeError(f"the chat did not start: {c['problem']}")
        return c["status"] == "idle" and c["done_at"] is not None

    until("the chat's turn", settled, 60)


def chats(p: Place, count: int) -> dict[str, Any]:
    """`count` open chats of 512 KB each with an agent of another vendor."""
    o = p.octopus
    i = o.project("talk")
    for _ in range(count):
        _chat(o, i, 512)
    time.sleep(SETTLE)
    during = numbers(o.sample())
    # The same chats after a restart, asleep: none has a program.
    o.stop()
    o.start()
    time.sleep(SETTLE + 1)
    return during | {"asleep": numbers(o.sample())["held"]}


def long(p: Place, turns: int) -> dict[str, Any]:
    """One agent after many turns, each of which read a file. From the
    command line, where the user may allow so many model calls."""
    o = p.octopus
    o.project("long")
    o.stop()
    run = subprocess.Popen(
        [p.exe, "run", "--json", "--repo", str(p.work / "repos" / "long"), "--model", MODEL,
         "--max-calls", str(turns + 10), "--task", scripted.TASK.format(turns=turns)],
        env=o.env, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE,
    )
    try:
        p.model.wait_for(1, 60 + turns, lambda: run.poll() is not None)
        time.sleep(SETTLE)
        return numbers(processes.sample(run.pid, p.exe.name)) | {"largest_request": p.model.largest}
    finally:
        p.model.release()
        _, said = run.communicate(timeout=60)
        if run.returncode not in (0, 1):
            print(said.decode(errors="replace")[-1000:], file=sys.stderr)


# -------------------------------------------------------------------- main

LONG = (10, 40, 400)


def plan(only: list[str] | None, counts: tuple[int, ...], turns: int) -> list[tuple[str, str, Bench]]:
    work: list[tuple[str, str, Bench]] = [("idle", "", lambda p: idle(p)["0"])]
    work += [("agents", str(n), lambda p, n=n: agents(p, n, turns)) for n in counts]
    work += [("orchestrator", str(n), lambda p, n=n: orchestrator(p, n)) for n in counts if n <= 16]
    work += [("terminals", str(n), lambda p, n=n: terminals(p, n)) for n in counts]
    work += [("chats", str(n), lambda p, n=n: chats(p, n)) for n in counts]
    work += [("long", str(n), lambda p, n=n: long(p, n)) for n in LONG]
    names = {w[0] for w in work}
    if unknown := set(only or ()) - names:
        raise SystemExit(f"no workload {', '.join(sorted(unknown))}; there are {', '.join(sorted(names))}")
    return [w for w in work if not only or w[0] in only]


def middle(rows: list[dict[str, Any]]) -> dict[str, Any]:
    """The median of every number, with the least and the most held."""
    held = [r["held"] for r in rows]
    return {k: statistics.median(r[k] for r in rows) for k in rows[0]} | {"least": min(held), "most": max(held)}


def over(results: dict[str, Any], limits: dict[str, float]) -> list[str]:
    """What holds more than it may, in words."""
    out = []
    for key, limit in limits.items():
        name, _, field = key.partition(".")
        if name not in results:
            continue
        got = results[name][field or "held"]
        if got > limit:
            out.append(f"{key} holds {got:.1f} MB, more than its limit of {limit:g} MB")
    return out


def table(results: dict[str, Any]) -> str:
    lines = ["| Workload | Held (MB) | Server (MB) | Resident (MB) | Our processes | Other programs (MB) |", "|:--|--:|--:|--:|--:|--:|"]
    for name, r in results.items():
        lines.append(f"| {name} | {r['held']:.1f} | {r['server']:.1f} | {r['rss']:.1f} | {r['processes']:g} | {r['others']:.1f} |")
    return "\n".join(lines)


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--octopus-bin", type=Path, default=ROOT / "target" / "release" / "octopus")
    p.add_argument("--only", nargs="+", metavar="WORKLOAD")
    p.add_argument("--counts", type=int, nargs="+", default=list(COUNTS), help="how many agents, terminals or chats at once")
    p.add_argument("--turns", type=int, default=TURNS, help="files every agent reads before it is measured")
    p.add_argument("--repeats", type=int, default=1)
    p.add_argument("--jobs", type=int, default=4, help="workloads at a time")
    p.add_argument("--out", type=Path, help="write every number as JSON")
    p.add_argument("--check", action="store_true", help="fail when a number is over its limit in limits.json")
    p.add_argument("--thinking", action="store_true", help="a model that thinks before every call, as Claude does")
    a = p.parse_args(argv)
    if a.thinking:
        global MODEL
        MODEL = "anthropic/scripted"
    exe = a.octopus_bin.resolve()
    if not exe.exists():
        print(f"{exe} is not there: cargo build --release -p octopus-cli", file=sys.stderr)
        return 2
    work = plan(a.only, tuple(a.counts), a.turns)

    def once(bench: Bench) -> dict[str, Any]:
        place = Place(exe, tuple(a.counts), a.turns)
        try:
            return bench(place)
        finally:
            place.end()

    results: dict[str, Any] = {}
    every: dict[str, Any] = {}
    with ThreadPoolExecutor(max_workers=max(1, a.jobs)) as pool:
        # The largest first, so that none is left to run alone at the end.
        order = sorted(range(len(work)), key=lambda i: -int(work[i][1] or 0))
        runs = {i: [pool.submit(once, work[i][2]) for _ in range(a.repeats)] for i in order}
        for i, (kind, size, _) in enumerate(work):
            name = f"{kind}-{size}" if size else kind
            every[name] = [r.result() for r in runs[i]]
            results[name] = middle(every[name])
    print(table(results))
    if a.out:
        about = {"system": platform.platform(), "machine": platform.machine(), "processors": os.cpu_count(),
                 "octopus_bytes": exe.stat().st_size, "repeats": a.repeats, "turns": a.turns}
        a.out.write_text(json.dumps({"about": about, "results": results, "every": every}, indent=1) + "\n")
    if a.check:
        limits = json.loads((HERE / "limits.json").read_text())[sys.platform]
        if bad := over(results, limits):
            print("\n".join(bad), file=sys.stderr)
            return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
