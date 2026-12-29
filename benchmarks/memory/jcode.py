"""The same work with jcode (https://github.com/1jehuang/jcode), measured the
same way, to compare with `measure.py`.

    python benchmarks/memory/jcode.py path/to/jcode --counts 1 5 10 20

jcode runs its sessions inside one daemon, so there is one process. It is
started in an empty home with the scripted model, and on macOS in a sandbox
that reaches nothing but this computer and writes only to that home. Its
sessions are made over its debug socket, as its own benchmarks do it.
"""

from __future__ import annotations

import argparse
import json
import os
import shutil
import signal
import socket
import statistics
import subprocess
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parent))
import measure  # noqa: E402
import processes  # noqa: E402
import scripted  # noqa: E402

SANDBOX = """(version 1)(allow default)
(deny network*)
(allow network* (local ip "localhost:*") (remote ip "localhost:*") (remote unix-socket) (local unix-socket))
(deny file-write*)
(allow file-write* (subpath "{work}") (subpath "/dev"))"""


def command(path: Path, text: str, session: str | None = None, timeout: float = 120) -> str:
    """One command over the debug socket: a line of JSON, answered by one."""
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
        s.settimeout(timeout)
        s.connect(str(path))
        ask = {"type": "debug_command", "id": 1, "command": text} | ({"session_id": session} if session else {})
        s.sendall((json.dumps(ask) + "\n").encode())
        for line in s.makefile("rb"):
            answer = json.loads(line)
            if answer.get("type") == "debug_response":
                if not answer.get("ok"):
                    raise RuntimeError(f"{text[:60]}: {answer.get('error') or answer.get('output')}")
                return answer.get("output", "")
    raise RuntimeError(f"{text[:60]}: no answer")


def run(exe: Path, count: int, turns: int) -> dict[str, Any]:
    work = Path(tempfile.mkdtemp(prefix="jc-mem-", dir="/tmp")).resolve()
    model = scripted.Model()
    for name in ("home", "run", "user", "repo"):
        (work / name).mkdir()
    env = {
        "PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "HOME": str(work / "user"), "TMPDIR": str(work), "LANG": "en_US.UTF-8",
        "JCODE_HOME": str(work / "home"), "JCODE_RUNTIME_DIR": str(work / "run"), "JCODE_TEMP_SERVER": "1",
        "JCODE_SERVER_OWNER_PID": str(os.getpid()), "JCODE_NO_TELEMETRY": "1", "JCODE_DEBUG_CONTROL": "1",
        "JCODE_MEMORY_ENABLED": "0", "JCODE_TEST_SESSION": "1", "ANTHROPIC_API_KEY": "not-a-key",
        "ANTHROPIC_BASE_URL": model.url,
    }
    args = [str(exe), "--no-update", "--no-selfdev", "serve", "--socket", str(work / "run" / "s.sock")]
    if sys.platform == "darwin":
        args = ["/usr/bin/sandbox-exec", "-p", SANDBOX.format(work=work), *args]
    log = open(work / "log", "wb")
    p = subprocess.Popen(args, cwd=work / "repo", env=env, stdin=subprocess.DEVNULL, stdout=log, stderr=log, start_new_session=True)
    try:
        debug = work / "run" / "s-debug.sock"

        def ready() -> bool:
            if p.poll() is not None:
                raise RuntimeError(f"jcode ended: {(work / 'log').read_text()[-2000:]}")
            return debug.exists()

        measure.until("jcode's socket", ready, 30)
        if count == 0:
            time.sleep(5)
            return measure.numbers(processes.sample(p.pid, exe.name))
        sessions = []
        for i in range(count):
            repo = work / "repo" / f"p{i}"
            repo.mkdir()
            line = "The quick brown fox jumps over the lazy dog, line {:05}.\n"
            for f in range(40):
                text = "".join(line.format(f * 1000 + n) for n in range(measure.FILE_BYTES // len(line.format(0))))
                (repo / f"part{f}.txt").write_text(text)
            s = json.loads(command(debug, f"create_session:{repo}"))["session_id"]
            command(debug, "set_model:claude-sonnet-4-6", s)
            sessions.append(s)
        task = "message:" + scripted.TASK.format(turns=turns)
        talks = [threading.Thread(target=lambda s=s: quiet(debug, task, s), daemon=True) for s in sessions]
        for t in talks:
            t.start()
        model.wait_for(count, 40 + turns / 4)
        time.sleep(measure.SETTLE)
        return measure.numbers(processes.sample(p.pid, exe.name)) | {"largest_request": model.largest}
    except Exception as e:
        raise RuntimeError(f"{e}\n{(work / 'log').read_text()[-2000:]}") from e
    finally:
        model.close()
        if p.poll() is None:
            os.killpg(p.pid, signal.SIGKILL)
            p.wait()
        log.close()
        shutil.rmtree(work, ignore_errors=True)


def quiet(debug: Path, text: str, session: str) -> None:
    """The answer comes after the measurement, or not at all."""
    try:
        command(debug, text, session, 600)
    except (OSError, RuntimeError, ValueError):
        pass


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("jcode", type=Path)
    p.add_argument("--counts", type=int, nargs="+", default=list(measure.COUNTS))
    p.add_argument("--long", type=int, nargs="*", default=[], help="turns of one long session each")
    p.add_argument("--turns", type=int, default=measure.TURNS)
    p.add_argument("--repeats", type=int, default=1)
    p.add_argument("--jobs", type=int, default=4)
    p.add_argument("--out", type=Path)
    a = p.parse_args()
    exe = a.jcode.resolve()
    work = [("idle", 0, a.turns)] + [(f"agents-{n}", n, a.turns) for n in a.counts] + [(f"long-{t}", 1, t) for t in a.long]
    with ThreadPoolExecutor(max_workers=a.jobs) as pool:
        runs = {name: [pool.submit(run, exe, n, t) for _ in range(a.repeats)] for name, n, t in work}
        every = {name: [r.result() for r in rs] for name, rs in runs.items()}
    results = {name: measure.middle(rows) for name, rows in every.items()}
    print(measure.table(results))
    held = {n: statistics.median(r["held"] for r in every[f"agents-{n}"]) for n in a.counts}
    if len(held) > 1:
        low, high = min(held), max(held)
        print(f"\nEach further session: {(held[high] - held[low]) / (high - low):.2f} MB")
    if a.out:
        a.out.write_text(json.dumps({"results": results, "every": every}, indent=1) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
