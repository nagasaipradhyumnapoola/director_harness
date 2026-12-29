"""How much memory the desktop app needs, on a Mac.

    python benchmarks/memory/desktop.py apps/desktop/src-tauri/target/release/octopus-desktop

Opens the app's windows for some seconds, in a home of its own that is
removed afterwards. The pages of the app are drawn by processes that the
system starts for it, not the app; they are found by whom the system holds
responsible for them.
"""

from __future__ import annotations

import argparse
import ctypes
import json
import os
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path
from typing import Any

sys.path.insert(0, str(Path(__file__).resolve().parent))
import measure  # noqa: E402
import processes  # noqa: E402


def helpers() -> dict[int, str]:
    """The processes of WebKit, by what they do."""
    out = subprocess.run(["ps", "-axo", "pid=,comm="], capture_output=True, text=True, check=True).stdout
    rows = (line.split(None, 1) for line in out.splitlines())
    return {int(r[0]): r[1].rsplit(".", 1)[-1] for r in rows if len(r) == 2 and "com.apple.WebKit." in r[1]}


def responsible(pid: int) -> int:
    return ctypes.CDLL(None).responsibility_get_pid_responsible_for_pid(pid)


def run(exe: Path, rest: float) -> dict[str, Any]:
    with tempfile.TemporaryDirectory(prefix="oct-app-", dir="/tmp", ignore_cleanup_errors=True) as work:
        user = Path(work).resolve() / "user"
        user.mkdir()
        env = {
            "PATH": "/usr/bin:/bin:/usr/sbin:/sbin", "SHELL": "/bin/sh", "LANG": "en_US.UTF-8", "TMPDIR": work,
            "HOME": str(user), "CFFIXED_USER_HOME": str(user), "OCTOPUS_HOME": str(user / "octopus"),
        } | {k: v for k, v in os.environ.items() if k.startswith("Malloc")}
        before = helpers()
        app = subprocess.Popen([exe], env=env, cwd=user, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        try:
            time.sleep(rest)
            if app.poll() is not None:
                raise RuntimeError(f"the app ended with {app.returncode}")
            who = responsible(app.pid)
            parts = {"app": [app.pid]}
            for pid, what in helpers().items():
                if pid not in before and responsible(pid) == who:
                    parts.setdefault(what, []).append(pid)
            told = {what: [processes.memory(pid) for pid in pids] for what, pids in parts.items()}
            return {what: sorted((round(m.held / measure.MB, 1) for m in ms if m), reverse=True) for what, ms in told.items()}
        finally:
            app.send_signal(signal.SIGTERM)
            try:
                app.wait(10)
            except subprocess.TimeoutExpired:
                app.kill()
                app.wait()


def main() -> int:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("app", type=Path)
    p.add_argument("--rest", type=float, default=15, help="seconds before it is measured")
    p.add_argument("--repeats", type=int, default=1)
    p.add_argument("--out", type=Path)
    a = p.parse_args()
    if sys.platform != "darwin":
        print("this asks macOS which processes belong to the app", file=sys.stderr)
        return 2
    rows = [run(a.app.resolve(), a.rest) for _ in range(a.repeats)]
    for r in rows:
        print(f"{sum(map(sum, r.values())):.1f} MB in all: " + ", ".join(f"{k} {' + '.join(map(str, v))}" for k, v in r.items()))
    if a.out:
        a.out.write_text(json.dumps(rows, indent=1) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
