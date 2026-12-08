"""Score Director runs with the official SWE-bench harness and tabulate them.

    python evaluate.py eval runs/<run-id> [--dataset verified] [--workers 8]
    python evaluate.py table runs/<run-a> runs/<run-c> [--markdown out.md]

`eval` calls ``swebench.harness.run_evaluation`` (needs ``pip install
swebench`` and Docker) on the run's ``predictions.jsonl`` and saves the report
as ``report.json`` in the run directory.

`table` joins each run's ``report.json`` with Director's own
``results.jsonl``: resolve rate, spend, tokens, time, and how often
Director's Completion Gate agreed with the hidden tests.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path
from typing import Any

DATASETS = {
    "verified": "princeton-nlp/SWE-bench_Verified",
    "lite": "princeton-nlp/SWE-bench_Lite",
    "full": "princeton-nlp/SWE-bench",
}


def read_jsonl(path: Path) -> list[dict[str, Any]]:
    if not path.exists():
        return []
    return [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines() if line.strip()]


def latest_by_id(rows: list[dict[str, Any]]) -> dict[str, dict[str, Any]]:
    """A resumed run may append an instance twice; the last row wins."""
    return {r["instance_id"]: r for r in rows}


def evaluate(run: Path, dataset: str, workers: int, timeout: int) -> int:
    preds = run / "predictions.jsonl"
    rows = list(latest_by_id(read_jsonl(preds)).values())
    if not rows:
        print(f"no predictions in {preds}", file=sys.stderr)
        return 2
    dedup = run / "predictions.eval.jsonl"
    dedup.write_text("".join(json.dumps(r) + "\n" for r in rows), encoding="utf-8")
    model = rows[0]["model_name_or_path"]
    run_id = run.name
    cmd = [
        sys.executable, "-m", "swebench.harness.run_evaluation",
        "--dataset_name", DATASETS.get(dataset, dataset),
        "--predictions_path", str(dedup.resolve()),
        "--max_workers", str(workers),
        "--timeout", str(timeout),
        "--run_id", run_id,
    ]
    print(" ".join(cmd), file=sys.stderr)
    code = subprocess.call(cmd, cwd=run)
    # The harness writes `<model with / as __>.<run_id>.json` into its cwd.
    report = run / f"{model.replace('/', '__')}.{run_id}.json"
    if report.exists():
        report.replace(run / "report.json")
        print(f"report: {run / 'report.json'}", file=sys.stderr)
    elif code == 0:
        print(f"harness finished but {report.name} was not found", file=sys.stderr)
        return 1
    return code


def summarize(run: Path) -> dict[str, Any]:
    results = latest_by_id(read_jsonl(run / "results.jsonl"))
    cfg = json.loads((run / "config.json").read_text(encoding="utf-8")) if (run / "config.json").exists() else {}
    report_path = run / "report.json"
    report = json.loads(report_path.read_text(encoding="utf-8")) if report_path.exists() else None
    resolved = set(report.get("resolved_ids", [])) if report else set()

    n = len(results)
    usage = [r.get("usage") or {} for r in results.values()]
    cost = sum(u.get("cost_usd_estimate", 0.0) for u in usage)
    tokens = sum(u.get("tokens_in", 0) + u.get("tokens_out", 0) for u in usage)
    verified = {i for i, r in results.items() if r.get("state") == "VERIFIED"}
    return {
        "run": run.name,
        "config": cfg.get("config", "?"),
        "backend": cfg.get("model") or f"agent/{cfg.get('agent')}",
        "instances": n,
        "evaluated": report is not None,
        "resolved": len(resolved & set(results)) if report else None,
        "resolve_rate": (len(resolved & set(results)) / n) if report and n else None,
        "empty_patches": sum(1 for r in results.values() if r.get("patch_bytes", 0) == 0),
        "errors": sum(1 for r in results.values() if r.get("state") == "ERROR"),
        "cost_usd": cost,
        "cost_per_resolved": (cost / len(resolved)) if report and resolved else None,
        "tokens": tokens,
        "mean_minutes": (sum(r.get("duration_s", 0.0) for r in results.values()) / n / 60) if n else 0.0,
        # Precision of Director's own VERIFIED state against the hidden tests.
        # Only meaningful when runs carry their own acceptance checks.
        "gate_verified": len(verified),
        "gate_verified_and_resolved": len(verified & resolved) if report else None,
    }


def fmt(v: Any, pct: bool = False) -> str:
    if v is None:
        return "-"
    if pct:
        return f"{v * 100:.1f}%"
    if isinstance(v, float):
        return f"{v:.2f}"
    return str(v)


def table(runs: list[Path], markdown: Path | None) -> int:
    rows = [summarize(r) for r in runs]
    head = ["run", "config", "backend", "n", "resolved", "rate", "empty", "errors",
            "cost $", "$/resolved", "tokens", "min/task"]
    lines = ["| " + " | ".join(head) + " |", "|" + "---|" * len(head)]
    for s in rows:
        cells = [s["run"], s["config"], s["backend"], s["instances"], s["resolved"],
                 fmt(s["resolve_rate"], pct=True), s["empty_patches"], s["errors"],
                 fmt(s["cost_usd"]), fmt(s["cost_per_resolved"]), s["tokens"], fmt(s["mean_minutes"])]
        lines.append("| " + " | ".join(fmt(c) if not isinstance(c, str) else c for c in cells) + " |")
    text = "\n".join(lines) + "\n"
    print(text)
    if markdown:
        markdown.write_text(text, encoding="utf-8")
    for r, s in zip(runs, rows):
        (r / "summary.json").write_text(json.dumps(s, indent=2), encoding="utf-8")
    return 0


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    e = sub.add_parser("eval", help="run the official harness on one run")
    e.add_argument("run", type=Path)
    e.add_argument("--dataset", default="verified")
    e.add_argument("--workers", type=int, default=4)
    e.add_argument("--timeout", type=int, default=1800, help="per-instance test timeout, seconds")
    t = sub.add_parser("table", help="compare runs")
    t.add_argument("runs", type=Path, nargs="+")
    t.add_argument("--markdown", type=Path)
    a = p.parse_args(argv)
    if a.cmd == "eval":
        return evaluate(a.run, a.dataset, a.workers, a.timeout)
    return table(a.runs, a.markdown)


if __name__ == "__main__":
    sys.exit(main())
