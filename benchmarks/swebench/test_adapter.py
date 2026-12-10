"""Offline tests for the SWE-bench adapter. Run: python -m pytest benchmarks/swebench"""

from __future__ import annotations

import json
from pathlib import Path

import pytest

import evaluate
import run_instances as ri

SECRET = "HIDDEN-TEST-SENTINEL"

INSTANCE = {
    "instance_id": "astropy__astropy-12907",
    "repo": "astropy/astropy",
    "base_commit": "d16bfe05a744909de4b27f5875fe0d4ed41ce607",
    "problem_statement": "Separability matrix is wrong for nested models.",
    "hints_text": "Look at _cstack.",
    "version": "4.3",
    "FAIL_TO_PASS": json.dumps([SECRET]),
    "PASS_TO_PASS": json.dumps([SECRET]),
    "test_patch": f"diff --git a/t.py b/t.py\n+{SECRET}",
    "patch": f"gold {SECRET}",
}


def cfg(**kw: object) -> ri.RunConfig:
    base = dict(
        config="C", model="anthropic/claude-sonnet-4-5", agent=None, agent_model=None,
        runtime="docker", max_calls=150, max_minutes=45, max_repairs=2, max_cost_usd=None,
        price_in=None, price_out=None, price_cached=None, with_hints=False,
        director_bin="director", image_namespace="swebench",
    )
    base.update(kw)
    return ri.RunConfig(**base)  # type: ignore[arg-type]


def test_hidden_fields_are_dropped_on_load(tmp_path: Path) -> None:
    f = tmp_path / "i.jsonl"
    f.write_text(json.dumps(INSTANCE) + "\n", encoding="utf-8")
    [inst] = ri.load_instances("verified", "test", f)
    assert not set(ri.HIDDEN_FIELDS) & set(inst)
    assert SECRET not in json.dumps(inst)


def test_prompt_and_command_never_contain_tests() -> None:
    inst = ri.visible(INSTANCE)
    for hints in (False, True):
        c = cfg(with_hints=hints)
        text = ri.task_text(inst, hints)
        args = " ".join(ri.director_args(c, ri.CONTAINER_TASK, ri.CONTAINER_REPO))
        assert SECRET not in text and SECRET not in args
        assert "--check" not in args
    assert "_cstack" not in ri.task_text(inst, False)
    assert "_cstack" in ri.task_text(inst, True)


def test_configs_differ_only_in_profile() -> None:
    a = ri.director_args(cfg(config="A"), "t", "r")
    c = ri.director_args(cfg(config="C"), "t", "r")
    diff = [(x, y) for x, y in zip(a, c) if x != y]
    assert diff == [("bare", "standard")]


def test_agent_backend_args() -> None:
    args = ri.director_args(cfg(model=None, agent="claude", agent_model="sonnet"), "t", "r")
    assert args[args.index("--agent") + 1] == "claude"
    assert args[args.index("--profile") + 1] == "standard"
    assert "--price-in" not in args


def test_image_name_matches_swebench_convention() -> None:
    assert ri.image_name("django__django-11099") == "swebench/sweb.eval.x86_64.django_1776_django-11099:latest"


def test_select_shards_cover_everything_once() -> None:
    insts = [{"instance_id": f"r__r-{i}"} for i in range(10)]
    parts = [ri.select(insts, None, (i, 3), None) for i in range(3)]
    ids = sorted(x["instance_id"] for p in parts for x in p)
    assert ids == sorted(x["instance_id"] for x in insts)
    with pytest.raises(SystemExit):
        ri.select(insts, ["nope"], None, None)


def test_parse_result_takes_the_last_result_line() -> None:
    out = "\n".join([
        '{"type":"event","event":{}}',
        "not json",
        '{"type":"result","result":{"state":"FAILED"}}',
        '{"type":"result","result":{"state":"VERIFIED","attempts":2}}',
    ])
    assert ri.parse_result(out) == {"state": "VERIFIED", "attempts": 2}
    assert ri.parse_result("nothing") is None


def test_exclude_patterns_are_anchored_and_escaped() -> None:
    got = ri.exclude_patterns(["build/x.so", "weird[1].txt", ""])
    assert got == "/build/x.so\n/weird\\[1\\].txt\n"
    assert ri.exclude_patterns([]) == ""


def test_env_names_forward_only_the_backend_key(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv("ANTHROPIC_API_KEY", "sk-should-not-appear")
    monkeypatch.setenv("OPENAI_API_KEY", "sk-other")
    monkeypatch.setenv("DIRECTOR_ANTHROPIC_BASE_URL", "http://x")
    names = ri.env_names(["EXTRA"], "anthropic/claude-sonnet-4-5")
    assert names == ["ANTHROPIC_API_KEY", "DIRECTOR_ANTHROPIC_BASE_URL", "EXTRA"]
    assert ri.env_names([], None) == []


def test_model_name_is_file_safe() -> None:
    assert ri.RunConfig.model_name.fget(cfg()) == "director-C-anthropic--claude-sonnet-4-5"  # type: ignore[attr-defined]


def test_host_runtime_needs_explicit_opt_in() -> None:
    assert ri.main(["--model", "m/x", "--runtime", "host", "--instances-file", "x.jsonl"]) == 2


def test_table_joins_report_and_results(tmp_path: Path) -> None:
    run = tmp_path / "run1"
    run.mkdir()
    (run / "config.json").write_text(json.dumps({"config": "C", "model": "m/x"}), encoding="utf-8")
    rows = [
        {"instance_id": "a", "state": "VERIFIED", "patch_bytes": 10, "duration_s": 60,
         "usage": {"cost_usd_estimate": 0.5, "tokens_in": 100, "tokens_out": 10}},
        {"instance_id": "b", "state": "FAILED", "patch_bytes": 0, "duration_s": 120,
         "usage": {"cost_usd_estimate": 0.25, "tokens_in": 50, "tokens_out": 5}},
    ]
    (run / "results.jsonl").write_text("".join(json.dumps(r) + "\n" for r in rows), encoding="utf-8")
    (run / "report.json").write_text(json.dumps({"resolved_ids": ["a"]}), encoding="utf-8")
    s = evaluate.summarize(run)
    assert (s["resolved"], s["resolve_rate"], s["empty_patches"]) == (1, 0.5, 1)
    assert s["cost_per_resolved"] == pytest.approx(0.75)
    assert s["gate_verified_and_resolved"] == 1
    assert evaluate.table([run], tmp_path / "t.md") == 0
    assert "50.0%" in (tmp_path / "t.md").read_text(encoding="utf-8")
