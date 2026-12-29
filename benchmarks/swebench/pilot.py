"""The SWE-bench pilot: 25 tasks in two setups, 50 runs, as `pilot.json` has them.

    pilot.py prepare     fetch the images and check that everything is there
    pilot.py validate    without a model: right patches must pass, others fail
    pilot.py start       ask for the key and run; run it again to go on
                         (--first 1: only one task, to see what it costs)
    pilot.py score       the official evaluation, then a table

Only `start` calls a model. It asks for the key without showing it, and hands
it to Octopus alone: it is in no file, no command line and no container's
settings. Everything is written under ``benchmarks/runs/`` (git-ignored).
"""

from __future__ import annotations

import argparse
import fcntl
import getpass
import hashlib
import json
import os
import signal
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from typing import Any, Iterable

sys.path.insert(0, str(Path(__file__).resolve().parent))
import evaluate  # noqa: E402
import run_instances as ri  # noqa: E402

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent.parent
PLAN = HERE / "pilot.json"
RUNS = HERE.parent / "runs"
KEY = "ANTHROPIC_API_KEY"
BINARY = ROOT / "target" / "x86_64-unknown-linux-musl" / "release" / "octopus"


def pick(ids: Iterable[str], seed: str, count: int) -> list[str]:
    """The rule: in the order of the SHA-256 of "<seed>:<instance id>", the
    first `count`. It sees nothing of a task but its name."""
    return sorted(sorted(ids, key=lambda i: hashlib.sha256(f"{seed}:{i}".encode()).hexdigest())[:count])


def first(plan: dict[str, Any], count: int) -> list[str]:
    """The first `count` tasks of the pilot in the order of the rule."""
    order = sorted(plan["instances"], key=lambda i: hashlib.sha256(f"{plan['seed']}:{i}".encode()).hexdigest())
    return order[:count]


def cached(usage: dict[str, Any]) -> str:
    """How much of what the model read came from its cache. A run of many
    calls has most of it from there; close to nothing means that caching does
    not work and that the runs cost several times what they should."""
    n = usage.get("tokens_in", 0)
    return f"{100 * usage.get('tokens_cached', 0) / n:.0f}% of {n} tokens read from the cache" if n else "no tokens"


def config(plan: dict[str, Any], setup: str) -> ri.RunConfig:
    b, p = plan["budget_per_run"], plan["prices_usd_per_mtok"]
    return ri.RunConfig(
        config=setup, model=plan["model"], agent=None, agent_model=None, runtime="docker",
        max_calls=b["max_calls"], max_minutes=b["max_minutes"], max_repairs=b["max_repairs"],
        max_cost_usd=b["max_cost_usd"], price_in=p["in"], price_out=p["out"], price_cached=p["cached"],
        with_hints=False, octopus_bin=str(BINARY), image_namespace="swebench",
        pass_env=ri.env_names([], plan["model"]),
    )


def spent(root: Path, cap: float) -> float:
    """What a setup has cost so far, runs that broke off too. One that was
    begun and left no result was interrupted: it counts as the whole cap."""
    rows = evaluate.read_jsonl(root / "results.jsonl")
    begun = len(evaluate.read_jsonl(root / "begun.jsonl"))
    known = sum((r.get("usage") or {}).get("cost_usd_estimate", 0.0) for r in rows)
    return known + max(0, begun - len(rows)) * cap


def docker(*args: str, timeout: float = 3600) -> subprocess.CompletedProcess[str]:
    return ri.run_cmd(["docker", *args], timeout=timeout)


def rows_of(plan: dict[str, Any]) -> list[dict[str, Any]]:
    """The 25 tasks in full, for the evaluation only."""
    from datasets import load_dataset  # type: ignore[import-not-found]

    every = load_dataset(plan["dataset"], split=plan["split"], revision=plan["revision"])
    if pick(every["instance_id"], plan["seed"], plan["count"]) != plan["instances"]:
        raise SystemExit("the rule does not give the tasks in pilot.json")
    wanted = set(plan["instances"])
    return [dict(r) for r in every if r["instance_id"] in wanted]


def missing(plan: dict[str, Any]) -> list[str]:
    """What keeps the pilot from starting, in words."""
    out = []
    if docker("version", "--format", "{{.Server.Version}}", timeout=60).returncode != 0:
        return ["Docker is not running: open the Docker app"]
    if not BINARY.exists():
        out.append(f"no Linux build of Octopus at {BINARY}")
    elif (sha := hashlib.sha256(BINARY.read_bytes()).hexdigest()) != plan["octopus"]["sha256"]:
        out.append(f"the Linux build of Octopus is another one than in pilot.json ({sha})")
    for i in plan["instances"]:
        got = docker("image", "inspect", "--format", "{{json .RepoDigests}}", ri.image_name(i), timeout=60)
        if plan["images"][i] not in got.stdout:
            out.append(f"the image of {i} is not here: run `pilot.py prepare`")
    return out


def prepare(plan: dict[str, Any], workers: int) -> int:
    def fetch(i: str) -> str | None:
        name = ri.image_name(i)
        repo = name.rsplit(":", 1)[0]
        for _ in range(3):
            got = docker("pull", "-q", "--platform", "linux/amd64", f"{repo}@{plan['images'][i]}")
            if got.returncode == 0:
                docker("tag", f"{repo}@{plan['images'][i]}", name)
                print(f"  {i}", flush=True)
                return None
        return f"{i}: {got.stderr.strip()[-300:]}"

    with ThreadPoolExecutor(workers) as pool:
        bad = [e for e in pool.map(fetch, plan["instances"]) if e]
    for e in bad + (left := missing(plan)):
        print(e, file=sys.stderr)
    return 1 if bad or left else 0


# What must fail: a change that repairs nothing. An empty patch would not do,
# as the official evaluation does not run the tests for one.
NOTHING = """diff --git a/octopus-changes-nothing.txt b/octopus-changes-nothing.txt
new file mode 100644
--- /dev/null
+++ b/octopus-changes-nothing.txt
@@ -0,0 +1 @@
+nothing
"""


def judge(root: Path, rows: list[dict[str, Any]], workers: int) -> dict[str, Any] | None:
    """The official evaluation of the predictions in `root`."""
    data = root / "dataset.json"
    data.write_text(json.dumps(rows, default=str), encoding="utf-8")
    code = evaluate.evaluate(root, str(data.resolve()), workers, 1800)
    report = root / "report.json"
    return json.loads(report.read_text(encoding="utf-8")) if code == 0 and report.exists() else None


def validate(plan: dict[str, Any], workers: int) -> int:
    rows, wrong = rows_of(plan), 0
    for kind, patch in (("right", lambda r: r["patch"]), ("nothing", lambda _: NOTHING)):
        root = RUNS / f"{plan['name']}-validate-{kind}"
        root.mkdir(parents=True, exist_ok=True)
        (root / "predictions.jsonl").write_text("".join(
            json.dumps({"instance_id": r["instance_id"], "model_name_or_path": f"validate-{kind}",
                        "model_patch": patch(r)}) + "\n" for r in rows), encoding="utf-8")
        report = judge(root, rows, workers)
        if report is None:
            print(f"{kind}: the evaluation did not finish", file=sys.stderr)
            return 1
        resolved, ran = set(report["resolved_ids"]), set(report["completed_ids"])
        expected = set(plan["instances"]) if kind == "right" else set()
        for i in plan["instances"]:
            if i not in ran or (i in resolved) != (i in expected):
                wrong += 1
                print(f"{kind}: {i} {'passed' if i in resolved else 'failed' if i in ran else 'did not run'}")
        print(f"{kind}: {len(ran)} of {plan['count']} ran, {len(resolved)} passed, {len(expected)} should", flush=True)
    return 1 if wrong else 0


def key_works(base: str, key: str, model: str) -> str | None:
    """Asks for the model's description, which costs nothing. What is wrong,
    or None."""
    ask = urllib.request.Request(f"{base}/v1/models/{model}", headers={"x-api-key": key, "anthropic-version": "2023-06-01"})
    try:
        with urllib.request.urlopen(ask, timeout=30):
            return None
    except urllib.error.HTTPError as e:
        return f"the key was refused (HTTP {e.code})" if e.code in (401, 403) else f"{model}: HTTP {e.code}"
    except OSError as e:
        return f"no answer from {base}: {e}"


def base_url() -> str:
    return os.environ.get("OCTOPUS_ANTHROPIC_BASE_URL", "https://api.anthropic.com").rstrip("/")


def ask_key() -> str:
    # One that lies about in the environment is not taken: whoever starts the
    # pilot says which key pays.
    os.environ.pop(KEY, None)
    if not sys.stdin.isatty():
        raise SystemExit("not started: the key must be typed in, in a terminal")
    key = getpass.getpass("Anthropic API key (not shown): ").strip()
    if not key:
        raise SystemExit("not started: no key")
    return key


def refused(error: str) -> bool:
    return any(f"HTTP {c}" in error for c in (401, 403, 404)) or ("HTTP 400" in error and "credit" in error)


class Pilot:
    def __init__(self, plan: dict[str, Any], runs: Path, total: float) -> None:
        self.plan, self.total = plan, total
        self.cap = plan["budget_per_run"]["max_cost_usd"]
        self.stop = threading.Event()
        self.why = ""
        self.lock = threading.Lock()
        self.outs = {s: ri.Output(runs / f"{plan['name']}-{s}", config(plan, s)) for s in plan["setups"]}
        for setup, out in self.outs.items():
            (out.root / "config.json").write_text(json.dumps(
                {**ri.asdict(out.cfg), "run_id": out.root.name, **{k: plan[k] for k in ("dataset", "split", "revision", "octopus")}},
                indent=2), encoding="utf-8")

    def spent(self) -> float:
        # Runs at work have begun and left no result yet, so they count in full.
        return sum(spent(o.root, self.cap) for o in self.outs.values())

    def end(self, why: str) -> None:
        with self.lock:
            self.why = self.why or why
        self.stop.set()

    def one(self, setup: str, inst: dict[str, Any]) -> None:
        out, iid = self.outs[setup], inst["instance_id"]
        with self.lock:
            if self.stop.is_set():
                return
            if (now := self.spent()) + self.cap > self.total:
                self.why = self.why or f"another run could take the pilot over ${self.total:.0f} (${now:.2f} so far)"
                self.stop.set()
                return
            with (out.root / "begun.jsonl").open("a", encoding="utf-8") as f:
                f.write(json.dumps({"instance_id": iid, "at": time.time()}) + "\n")
        result, patch = ri.run_docker(inst, out.cfg, out.root.name, out.logs / f"{iid}.log")
        if self.why == "interrupted":
            return
        out.record(result, patch)
        cost = (result.usage or {}).get("cost_usd_estimate", 0.0)
        print(f"{time.strftime('%H:%M')} {setup} {iid}: {result.state} patch={result.patch_bytes}B "
              f"{result.duration_s:.0f}s ${cost:.2f}, {cached(result.usage or {})} {result.error or ''}", flush=True)
        log = out.logs / f"{iid}.log"
        if log.exists() and "refused its own earlier thinking" in log.read_text(encoding="utf-8", errors="replace"):
            print(f"      warning: thinking was refused in {setup} {iid}, see {log}", flush=True)
        # A refused key or used-up credit is the same for all that follow.
        if result.ended == "error" and refused(result.error or ""):
            self.end(f"the model refused: {(result.error or '')[-200:]}")

    def run(self, instances: list[dict[str, Any]], workers: int) -> int:
        # Both setups of a task one after the other, so that a pilot that
        # stops early still compares like with like.
        todo = [(s, i) for i in instances for s in self.outs if i["instance_id"] not in self.outs[s].done()]
        print(f"{len(todo)} runs to do, {len(instances) * len(self.outs) - len(todo)} done, ${self.spent():.2f} spent", flush=True)
        with ThreadPoolExecutor(workers) as pool:
            for f in [pool.submit(self.one, *t) for t in todo]:
                f.result()
        left = sum(i["instance_id"] not in o.done() for i in instances for o in self.outs.values())
        print(f"{'stopped: ' + self.why if self.why else 'at the end'}; {left} runs left, ${self.spent():.2f} spent")
        return 1 if left else 0


def sweep(plan: dict[str, Any]) -> None:
    """Ends containers of this pilot. One that lost its pilot goes on by itself."""
    ids = docker("ps", "-aq", "--filter", f"name=^octopus-{plan['name']}-", timeout=60).stdout.split()
    if ids:
        docker("rm", "-f", *ids, timeout=300)


def start(plan: dict[str, Any], workers: int, total: float, runs: Path = RUNS, count: int | None = None) -> int:
    if left := missing(plan):
        print("\n".join(left), file=sys.stderr)
        return 2
    runs.mkdir(parents=True, exist_ok=True)
    alone = (runs / f"{plan['name']}.lock").open("w")
    try:
        fcntl.flock(alone, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        print("not started: this pilot is running already", file=sys.stderr)
        return 2
    tasks = first(plan, plan["count"] if count is None else count)
    n = len(tasks) * len(plan["setups"])
    print(f"{n} runs of {plan['model']}, at most about ${plan['budget_per_run']['max_cost_usd']:.0f} each; "
          f"no new one once the pilot could pass ${total:.0f}.")
    os.environ[KEY] = key = ask_key()
    if wrong := key_works(base_url(), key, plan["model"].split("/", 1)[1]):
        print(f"not started: {wrong}", file=sys.stderr)
        return 2
    rows = rows_of(plan)
    sweep(plan)
    pilot = Pilot(plan, runs, total)

    def interrupted(*_: Any) -> None:
        pilot.why = "interrupted"
        pilot.stop.set()
        threading.Thread(target=sweep, args=(plan,)).start()

    for s in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(s, interrupted)
    try:
        return pilot.run([ri.visible(r) for r in rows if r["instance_id"] in tasks], workers)
    finally:
        sweep(plan)


def score(plan: dict[str, Any], workers: int) -> int:
    rows = rows_of(plan)
    roots = [RUNS / f"{plan['name']}-{s}" for s in plan["setups"]]
    for root in roots:
        if (root / "predictions.jsonl").exists():
            judge(root, rows, workers)
    return evaluate.table([r for r in roots if (r / "results.jsonl").exists()], RUNS / f"{plan['name']}.md")


def main(argv: list[str] | None = None) -> int:
    plan = json.loads(PLAN.read_text(encoding="utf-8"))
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("command", choices=["prepare", "validate", "start", "score"])
    p.add_argument("--workers", type=int, default=plan["workers"])
    p.add_argument("--total", type=float, default=plan["total_usd"], help="USD at which no further run is started")
    p.add_argument("--first", type=int, metavar="N", help="start: only the first N tasks; the others are left for later")
    a = p.parse_args(argv)
    os.environ["PATH"] += os.pathsep + "/Applications/Docker.app/Contents/Resources/bin"
    if a.command == "start":
        return start(plan, a.workers, a.total, count=a.first)
    return {"prepare": prepare, "validate": validate, "score": score}[a.command](plan, a.workers)


if __name__ == "__main__":
    sys.exit(main())
