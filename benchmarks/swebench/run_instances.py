"""Run Octopus on SWE-bench instances and write `predictions.jsonl`.

Each instance runs in its own SWE-bench instance container by default:
the official image already holds the repository at ``/testbed`` on the
instance's base commit, with its test environment installed. A static Linux
``octopus`` binary is mounted read-only into the container, Octopus works
on ``/testbed``, and the resulting ``git diff`` becomes the prediction.

Fairness rules, enforced here:

* The agent sees only the issue text (``problem_statement``). Hints are off
  unless ``--with-hints`` is given, and are then reported in the run config.
* Hidden tests (``FAIL_TO_PASS``, ``PASS_TO_PASS``, ``test_patch``) are never
  read, so they can never leak into a prompt or an acceptance check.
* Every configuration in one comparison uses the same model and budgets.

Outputs, under ``<out>/<run-id>/``:

* ``predictions.jsonl``: the SWE-bench prediction format.
* ``results.jsonl``: Octopus's own outcome per instance (state, usage, time).
* ``logs/<instance_id>.log``: Octopus's JSON event stream and stderr.
* ``config.json``: the exact settings, for the results table.

Runs are resumable: instances that came to an end are skipped. One that broke
off, because of a refused key, used-up credit or the network, is run again.
"""

from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time
from concurrent.futures import ThreadPoolExecutor, as_completed
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any, Iterable

DATASETS = {
    "verified": "SWE-bench/SWE-bench_Verified",
    "lite": "SWE-bench/SWE-bench_Lite",
    "full": "SWE-bench/SWE-bench",
}

# Ablation configurations (docs/IMPLEMENTATION_PLAN.md). A and C use the same
# native model; only Octopus's machinery differs.
# Fixed, never `auto`: a benchmark compares configurations under the same
# scaffolding on every instance.
PROFILES = {"A": "bare", "C": "standard"}

# Fields of an instance the adapter may read. Anything else (notably the
# hidden tests) is dropped on load, so no later code can touch it by mistake.
VISIBLE_FIELDS = (
    "instance_id",
    "repo",
    "base_commit",
    "problem_statement",
    "hints_text",
    "version",
)
HIDDEN_FIELDS = ("FAIL_TO_PASS", "PASS_TO_PASS", "test_patch", "patch")

CONTAINER_REPO = "/testbed"
CONTAINER_TASK = "/tmp/octopus-task.md"
CONTAINER_BIN = "/usr/local/bin/octopus"


@dataclass
class RunConfig:
    config: str
    model: str | None
    agent: str | None
    agent_model: str | None
    runtime: str
    max_calls: int
    max_minutes: int
    max_repairs: int
    max_cost_usd: float | None
    price_in: float | None
    price_out: float | None
    price_cached: float | None
    with_hints: bool
    octopus_bin: str
    image_namespace: str
    pass_env: list[str] = field(default_factory=list)

    @property
    def backend(self) -> str:
        return self.model or f"agent/{self.agent}"

    @property
    def model_name(self) -> str:
        """Name used in predictions; SWE-bench uses it in report file names."""
        return re.sub(r"[^A-Za-z0-9._-]+", "--", f"octopus-{self.config}-{self.backend}")


@dataclass
class InstanceResult:
    instance_id: str
    state: str
    patch_bytes: int
    duration_s: float
    attempts: int | None = None
    usage: dict[str, Any] | None = None
    gate: dict[str, Any] | None = None
    exit_code: int | None = None
    error: str | None = None
    # How the work ended, in Octopus's words: "error" when a model call failed.
    ended: str | None = None


def finished(row: dict[str, Any]) -> bool:
    """Whether a row of ``results.jsonl`` stands. What broke off does not."""
    return row["state"] != "ERROR" and row.get("ended") not in ("error", "cancelled")


# ---------------------------------------------------------------- instances


def visible(instance: dict[str, Any]) -> dict[str, Any]:
    """Keeps only the fields an agent is allowed to see."""
    return {k: instance[k] for k in VISIBLE_FIELDS if k in instance}


def load_instances(
    dataset: str, split: str, instances_file: Path | None, revision: str | None = None
) -> list[dict[str, Any]]:
    if instances_file is not None:
        rows: Iterable[dict[str, Any]]
        text = instances_file.read_text(encoding="utf-8")
        if instances_file.suffix == ".json":
            rows = json.loads(text)
        else:
            rows = (json.loads(line) for line in text.splitlines() if line.strip())
        return [visible(r) for r in rows]
    try:
        from datasets import load_dataset  # type: ignore[import-not-found]
    except ImportError as e:  # pragma: no cover - depends on the environment
        raise SystemExit("install `datasets` or pass --instances-file") from e
    name = DATASETS.get(dataset, dataset)
    return [visible(dict(r)) for r in load_dataset(name, split=split, revision=revision)]


def select(
    instances: list[dict[str, Any]],
    ids: list[str] | None,
    shard: tuple[int, int] | None,
    limit: int | None,
) -> list[dict[str, Any]]:
    chosen = sorted(instances, key=lambda i: i["instance_id"])
    if ids:
        wanted = set(ids)
        missing = wanted - {i["instance_id"] for i in chosen}
        if missing:
            raise SystemExit(f"unknown instance ids: {', '.join(sorted(missing))}")
        chosen = [i for i in chosen if i["instance_id"] in wanted]
    if shard is not None:
        index, count = shard
        chosen = chosen[index::count]
    if limit is not None:
        chosen = chosen[:limit]
    return chosen


def parse_shard(raw: str) -> tuple[int, int]:
    m = re.fullmatch(r"(\d+)/(\d+)", raw)
    if not m or int(m[2]) == 0 or int(m[1]) >= int(m[2]):
        raise argparse.ArgumentTypeError("shard must look like 0/4 (index/count)")
    return int(m[1]), int(m[2])


def task_text(instance: dict[str, Any], with_hints: bool) -> str:
    text = instance["problem_statement"].strip()
    hints = (instance.get("hints_text") or "").strip()
    if with_hints and hints:
        text += "\n\nHints from the issue discussion:\n" + hints
    return (
        "Resolve the following GitHub issue in this repository. Change the "
        "source code so the issue is fixed; keep the change minimal.\n\n"
        f"<issue>\n{text}\n</issue>\n"
    )


def image_name(instance_id: str, namespace: str = "swebench", arch: str = "x86_64") -> str:
    """Docker Hub name of the official SWE-bench instance image."""
    return f"{namespace}/sweb.eval.{arch}.{instance_id.replace('__', '_1776_')}:latest".lower()


# ------------------------------------------------------------- octopus run

Outcome = tuple["InstanceResult", str]


def failed(iid: str, started: float, error: str) -> Outcome:
    return InstanceResult(iid, "ERROR", 0, time.monotonic() - started, error=error[-500:]), ""


def octopus_args(cfg: RunConfig, task_file: str, repo: str) -> list[str]:
    """Command line for one run. Never contains any test information."""
    args = ["run", "--json", "--repo", repo, "--task-file", task_file]
    if cfg.model:
        args += ["--model", cfg.model, "--profile", PROFILES[cfg.config], "--max-repairs", str(cfg.max_repairs)]
        for flag, value in (("--price-in", cfg.price_in), ("--price-out", cfg.price_out), ("--price-cached", cfg.price_cached)):
            if value is not None:
                args += [flag, str(value)]
    else:
        args += ["--agent", str(cfg.agent), "--agent-permissions", "full", "--profile", "standard"]
        if cfg.agent_model:
            args += ["--agent-model", cfg.agent_model]
    args += ["--max-calls", str(cfg.max_calls), "--max-minutes", str(cfg.max_minutes)]
    if cfg.max_cost_usd is not None:
        args += ["--max-cost-usd", str(cfg.max_cost_usd)]
    return args


def parse_result(stdout: str) -> dict[str, Any] | None:
    """The last `{"type": "result"}` line of `octopus run --json`."""
    for line in reversed(stdout.splitlines()):
        line = line.strip()
        if not line.startswith("{"):
            continue
        try:
            obj = json.loads(line)
        except json.JSONDecodeError:
            continue
        if obj.get("type") == "result":
            return obj.get("result")
    return None


def exclude_patterns(untracked: Iterable[str]) -> str:
    """`.git/info/exclude` lines that pin pre-existing untracked files, so
    build artifacts already in the image never leak into the patch."""
    out = []
    for path in untracked:
        path = path.strip()
        if path:
            out.append("/" + re.sub(r"([\\*?\[\]!#])", r"\\\1", path))
    return "\n".join(out) + ("\n" if out else "")


# Shell steps run inside the repository, before and after Octopus.
PREPARE = (
    "git config --global --add safe.directory '*' && "
    "git ls-files --others --exclude-standard > /tmp/octopus-untracked.txt"
)
COLLECT = "git add -A >/dev/null 2>&1 && git diff --cached --binary HEAD"


def run_cmd(cmd: list[str], timeout: float | None = None, input_text: str | None = None) -> subprocess.CompletedProcess[str]:
    return subprocess.run(
        cmd,
        input=input_text,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        timeout=timeout,
        check=False,
    )


# Key variables per provider preset (mirrors octopus-providers presets.rs).
PRESET_KEYS = {
    "anthropic": ["ANTHROPIC_API_KEY"], "openai": ["OPENAI_API_KEY"],
    "gemini": ["GEMINI_API_KEY", "GOOGLE_API_KEY"], "openrouter": ["OPENROUTER_API_KEY"],
    "groq": ["GROQ_API_KEY"], "deepseek": ["DEEPSEEK_API_KEY"], "xai": ["XAI_API_KEY"],
    "mistral": ["MISTRAL_API_KEY"], "together": ["TOGETHER_API_KEY"],
    "fireworks": ["FIREWORKS_API_KEY"], "cerebras": ["CEREBRAS_API_KEY"],
    "moonshot": ["MOONSHOT_API_KEY"], "dashscope": ["DASHSCOPE_API_KEY"], "zai": ["ZAI_API_KEY"],
    "minimax": ["MINIMAX_API_KEY"], "vllm": ["VLLM_API_KEY"],
    "openai-compatible": ["OPENAI_COMPATIBLE_API_KEY"],
}


def env_names(explicit: list[str], model: str | None) -> list[str]:
    """Names of host variables passed into containers: only what the chosen
    model preset needs, plus names listed with --pass-env. Nothing is picked
    up by scanning the environment. Only names go on the command line
    (`docker run -e NAME`); Docker reads values from the environment."""
    names = set(explicit)
    if model and "/" in model:
        preset = model.split("/", 1)[0].lower()
        names.update(k for k in PRESET_KEYS.get(preset, []) if k in os.environ)
        base = f"OCTOPUS_{preset.upper().replace('-', '_')}_BASE_URL"
        if base in os.environ:
            names.add(base)
    return sorted(names)


def scrub(text: str, names: Iterable[str]) -> str:
    """`text` without the values of these variables. The model's commands run
    beside Octopus and could print its key; it must not get into a file."""
    for name in names:
        value = os.environ.get(name, "")
        if len(value) >= 8:
            text = text.replace(value, f"[{name}]")
    return text


def run_docker(inst: dict[str, Any], cfg: RunConfig, run_id: str, log: Path) -> Outcome:
    iid = inst["instance_id"]
    name = re.sub(r"[^a-zA-Z0-9_.-]", "-", f"octopus-{run_id}-{iid}")[:120]
    started = time.monotonic()
    image = image_name(iid, cfg.image_namespace)
    envs = [x for n in cfg.pass_env for x in ("-e", n)]
    # One that an interrupted run left behind would still be at work, and paid for.
    run_cmd(["docker", "rm", "-f", name], timeout=300)
    up = run_cmd(
        ["docker", "run", "-d", "--platform", "linux/amd64", "--name", name,
         "-v", f"{Path(cfg.octopus_bin).resolve()}:{CONTAINER_BIN}:ro",
         "-w", CONTAINER_REPO, image, "sleep", "infinity"],
        timeout=1800,
    )
    if up.returncode != 0:
        return failed(iid, started, f"docker run: {up.stderr.strip()}")
    try:
        prep = run_cmd(["docker", "exec", name, "sh", "-c",
                        PREPARE + " && cat /tmp/octopus-untracked.txt"], timeout=300)
        if prep.returncode != 0:
            raise RuntimeError(f"prepare: {prep.stderr.strip()[-500:]}")
        excl = exclude_patterns(prep.stdout.splitlines())
        if excl:
            run_cmd(["docker", "exec", "-i", name, "sh", "-c", "cat >> .git/info/exclude"], 120, excl)
        cp = run_cmd(["docker", "exec", "-i", name, "sh", "-c", f"cat > {CONTAINER_TASK}"],
                     120, task_text(inst, cfg.with_hints))
        if cp.returncode != 0:
            raise RuntimeError(f"task file: {cp.stderr.strip()[-500:]}")

        args = octopus_args(cfg, CONTAINER_TASK, CONTAINER_REPO)
        # Given to this one program, not to the container, whose settings Docker keeps.
        run = run_cmd(["docker", "exec", *envs, name, CONTAINER_BIN, *args], timeout=cfg.max_minutes * 60 + 900)
        run.stdout, run.stderr = scrub(run.stdout, cfg.pass_env), scrub(run.stderr, cfg.pass_env)
        log.write_text(run.stdout + "\n--- stderr ---\n" + run.stderr, encoding="utf-8")

        diff = run_cmd(["docker", "exec", name, "sh", "-c", COLLECT], timeout=300)
        patch = scrub(diff.stdout, cfg.pass_env) if diff.returncode == 0 else ""
        return finish(iid, run, patch, started)
    except (RuntimeError, subprocess.TimeoutExpired) as e:
        return failed(iid, started, scrub(str(e), cfg.pass_env))
    finally:
        run_cmd(["docker", "rm", "-f", name], timeout=300)


def run_host(inst: dict[str, Any], cfg: RunConfig, work: Path, log: Path) -> Outcome:
    """Unsandboxed: the model's commands run with your own permissions."""
    iid = inst["instance_id"]
    started = time.monotonic()
    mirror = work / "repos" / (inst["repo"].replace("/", "__") + ".git")
    with _mirror_lock(mirror):
        if not mirror.exists():
            mirror.parent.mkdir(parents=True, exist_ok=True)
            got = run_cmd(["git", "clone", "--bare", f"https://github.com/{inst['repo']}.git", str(mirror)], timeout=3600)
            if got.returncode != 0:
                return failed(iid, started, got.stderr)
    checkout = Path(tempfile.mkdtemp(prefix=f"octopus-{iid}-", dir=work))
    try:
        with _mirror_lock(mirror):
            add = run_cmd(["git", "-C", str(mirror), "worktree", "add", "--detach", str(checkout), inst["base_commit"]], timeout=600)
        if add.returncode != 0:
            raise RuntimeError(f"worktree: {add.stderr.strip()[-500:]}")
        task = checkout.parent / f"{checkout.name}.task.md"
        task.write_text(task_text(inst, cfg.with_hints), encoding="utf-8")
        run = run_cmd([cfg.octopus_bin, *octopus_args(cfg, str(task), str(checkout))], timeout=cfg.max_minutes * 60 + 900)
        log.write_text(run.stdout + "\n--- stderr ---\n" + run.stderr, encoding="utf-8")
        run_cmd(["git", "-C", str(checkout), "add", "-A"], timeout=300)
        diff = run_cmd(["git", "-C", str(checkout), "diff", "--cached", "--binary", inst["base_commit"]], timeout=300)
        return finish(iid, run, diff.stdout if diff.returncode == 0 else "", started)
    except (RuntimeError, subprocess.TimeoutExpired) as e:
        return failed(iid, started, str(e))
    finally:
        with _mirror_lock(mirror):
            run_cmd(["git", "-C", str(mirror), "worktree", "remove", "--force", str(checkout)], timeout=600)
        shutil.rmtree(checkout, ignore_errors=True)
        (checkout.parent / f"{checkout.name}.task.md").unlink(missing_ok=True)


_locks: dict[Path, threading.Lock] = {}
_locks_guard = threading.Lock()


def _mirror_lock(path: Path) -> threading.Lock:
    with _locks_guard:
        return _locks.setdefault(path, threading.Lock())


def finish(iid: str, run: subprocess.CompletedProcess[str], patch: str, started: float) -> Outcome:
    result = parse_result(run.stdout)
    duration = time.monotonic() - started
    if result is None:
        return InstanceResult(iid, "ERROR", len(patch.encode()), duration, exit_code=run.returncode,
                              error=run.stderr.strip()[-500:] or "no result line"), patch
    return InstanceResult(
        iid,
        str(result.get("state")),
        len(patch.encode()),
        duration,
        attempts=result.get("attempts"),
        usage=result.get("usage"),
        gate=result.get("gate"),
        exit_code=run.returncode,
        error=str(result.get("summary"))[-500:] if result.get("ended") == "error" else None,
        ended=result.get("ended"),
    ), patch


# --------------------------------------------------------------------- main


class Output:
    """Append-only result files, safe across worker threads."""

    def __init__(self, root: Path, cfg: RunConfig) -> None:
        self.root = root
        self.logs = root / "logs"
        self.logs.mkdir(parents=True, exist_ok=True)
        self.predictions = root / "predictions.jsonl"
        self.results = root / "results.jsonl"
        self.cfg = cfg
        self.lock = threading.Lock()

    def done(self) -> set[str]:
        if not self.results.exists():
            return set()
        rows = [json.loads(line) for line in self.results.read_text(encoding="utf-8").splitlines() if line.strip()]
        return {row["instance_id"] for row in rows if finished(row)}

    def record(self, result: InstanceResult, patch: str) -> None:
        pred = {"instance_id": result.instance_id, "model_name_or_path": self.cfg.model_name, "model_patch": patch}
        with self.lock:
            with self.predictions.open("a", encoding="utf-8") as f:
                f.write(json.dumps(pred) + "\n")
            with self.results.open("a", encoding="utf-8") as f:
                f.write(json.dumps(asdict(result)) + "\n")


def build_parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    src = p.add_argument_group("instances")
    src.add_argument("--dataset", default="verified", help="verified, lite, full, or a Hugging Face name")
    src.add_argument("--split", default="test")
    src.add_argument("--revision", help="commit of the dataset on Hugging Face; the newest when left out")
    src.add_argument("--instances-file", type=Path, help="local .json or .jsonl instead of Hugging Face")
    src.add_argument("--instance-ids", nargs="+")
    src.add_argument("--shard", type=parse_shard, help="index/count, e.g. 0/4")
    src.add_argument("--limit", type=int)

    be = p.add_argument_group("backend (one of --model or --agent)")
    who = be.add_mutually_exclusive_group(required=True)
    who.add_argument("--model", help="native loop, `preset/model`")
    who.add_argument("--agent", help="external agent CLI id, e.g. claude")
    be.add_argument("--config", choices=sorted(PROFILES), default="C",
                    help="A = bare baseline loop, C = full Octopus (native model only)")
    be.add_argument("--agent-model")
    be.add_argument("--with-hints", action="store_true", help="append hints_text (not the default protocol)")

    bud = p.add_argument_group("budgets (keep identical across compared configs)")
    bud.add_argument("--max-calls", type=int, default=150)
    bud.add_argument("--max-minutes", type=int, default=45)
    bud.add_argument("--max-repairs", type=int, default=2)
    bud.add_argument("--max-cost-usd", type=float)
    bud.add_argument("--price-in", type=float, help="USD per million input tokens")
    bud.add_argument("--price-out", type=float, help="USD per million output tokens")
    bud.add_argument("--price-cached", type=float, help="USD per million cache-read tokens")

    rt = p.add_argument_group("runtime")
    rt.add_argument("--runtime", choices=["docker", "host"], default="docker")
    rt.add_argument("--allow-host", action="store_true",
                    help="required for --runtime host: model commands then run unsandboxed")
    rt.add_argument("--octopus-bin", help="static Linux binary for docker; native binary for host")
    rt.add_argument("--image-namespace", default="swebench")
    rt.add_argument("--pass-env", nargs="*", default=[], help="extra env var names for the container")
    rt.add_argument("--workers", type=int, default=1)
    rt.add_argument("--out", type=Path, default=Path(__file__).resolve().parent.parent / "runs")
    rt.add_argument("--run-id", help="defaults to <config>-<backend>-<date>")
    rt.add_argument("--dry-run", action="store_true", help="print the plan and the first command line, run nothing")
    return p


def main(argv: list[str] | None = None) -> int:
    a = build_parser().parse_args(argv)
    if a.runtime == "host" and not a.allow_host:
        print("refusing --runtime host without --allow-host: the model's commands would run "
              "unsandboxed with your permissions", file=sys.stderr)
        return 2
    if a.agent and a.config != "C":
        print("--config A applies to native models only", file=sys.stderr)
        return 2
    default_bin = "target/x86_64-unknown-linux-musl/release/octopus" if a.runtime == "docker" else "target/release/octopus"
    cfg = RunConfig(
        config=a.config, model=a.model, agent=a.agent, agent_model=a.agent_model, runtime=a.runtime,
        max_calls=a.max_calls, max_minutes=a.max_minutes, max_repairs=a.max_repairs,
        max_cost_usd=a.max_cost_usd, price_in=a.price_in, price_out=a.price_out, price_cached=a.price_cached,
        with_hints=a.with_hints, octopus_bin=a.octopus_bin or default_bin,
        image_namespace=a.image_namespace,
        pass_env=env_names(a.pass_env, a.model) if a.runtime == "docker" else [],
    )
    instances = select(load_instances(a.dataset, a.split, a.instances_file, a.revision), a.instance_ids, a.shard, a.limit)
    run_id = a.run_id or f"{cfg.model_name}-{time.strftime('%Y%m%d-%H%M%S')}"
    out = Output(a.out / run_id, cfg)
    todo = [i for i in instances if i["instance_id"] not in out.done()]

    print(f"run {run_id}: {len(todo)} to do, {len(instances) - len(todo)} already done", file=sys.stderr)
    if a.dry_run:
        if todo:
            print(" ".join([cfg.octopus_bin, *octopus_args(cfg, CONTAINER_TASK, CONTAINER_REPO)]))
            print(image_name(todo[0]["instance_id"], cfg.image_namespace))
        print("env passed by name:", ", ".join(cfg.pass_env) or "(none)", file=sys.stderr)
        return 0
    if not Path(cfg.octopus_bin).exists():
        print(f"octopus binary not found: {cfg.octopus_bin} (see benchmarks/README.md)", file=sys.stderr)
        return 2
    (out.root / "config.json").write_text(
        json.dumps({**asdict(cfg), "dataset": a.dataset, "split": a.split, "revision": a.revision, "run_id": run_id}, indent=2),
        encoding="utf-8",
    )

    work = out.root / "work"
    def one(inst: dict[str, Any]) -> InstanceResult:
        log = out.logs / f"{inst['instance_id']}.log"
        if cfg.runtime == "docker":
            result, patch = run_docker(inst, cfg, run_id, log)
        else:
            result, patch = run_host(inst, cfg, work, log)
        out.record(result, patch)
        return result

    with ThreadPoolExecutor(max_workers=max(1, a.workers)) as pool:
        futures = [pool.submit(one, i) for i in todo]
        for n, fut in enumerate(as_completed(futures), 1):
            r = fut.result()
            print(f"[{n}/{len(todo)}] {r.instance_id}: {r.state} patch={r.patch_bytes}B "
                  f"{r.duration_s:.0f}s{' ' + r.error if r.error else ''}", file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
