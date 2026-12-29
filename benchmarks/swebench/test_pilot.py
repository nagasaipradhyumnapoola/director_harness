"""Offline tests for the pilot and for what keeps it from paying twice."""

from __future__ import annotations

import json
import subprocess
from pathlib import Path
from typing import Any

import pytest

import pilot
import run_instances as ri

PLAN = json.loads(pilot.PLAN.read_text(encoding="utf-8"))
KEY = "sk-ant-not-a-real-key"


def result(iid: str, ended: str = "done", cost: float = 0.4, error: str | None = None) -> ri.InstanceResult:
    return ri.InstanceResult(iid, "FAILED" if ended == "error" else "COMPLETED_WITH_LIMITATIONS", 10, 1.0,
                             usage={"cost_usd_estimate": cost}, ended=ended, error=error)


def a_pilot(tmp_path: Path, monkeypatch: pytest.MonkeyPatch, answer: Any, total: float = 100.0) -> tuple[Any, list[str]]:
    ran: list[str] = []

    def run(inst: dict[str, Any], cfg: ri.RunConfig, run_id: str, log: Path) -> tuple[ri.InstanceResult, str]:
        ran.append(f"{cfg.config} {inst['instance_id']}")
        return answer(inst["instance_id"]), "patch"

    monkeypatch.setattr(ri, "run_docker", run)
    return pilot.Pilot(PLAN, tmp_path, total), ran


TASKS = [{"instance_id": i} for i in PLAN["instances"][:4]]


def test_the_plan_is_complete_and_the_rule_sees_only_names() -> None:
    assert len(PLAN["instances"]) == len(set(PLAN["instances"])) == PLAN["count"] == 25
    assert set(PLAN["images"]) == set(PLAN["instances"])
    ids = [f"a__b-{n}" for n in range(100)]
    assert pilot.pick(ids, "s", 5) == pilot.pick(reversed(ids), "s", 5)
    assert pilot.pick(ids, "s", 5) != pilot.pick(ids, "t", 5)


def test_both_setups_differ_only_in_the_profile_and_carry_the_cap() -> None:
    a, c = (ri.octopus_args(pilot.config(PLAN, s), "t", "r") for s in ("A", "C"))
    assert [x for x in a if x not in c] == ["bare"] and [x for x in c if x not in a] == ["standard"]
    assert a[a.index("--max-cost-usd") + 1] == "1.0" and a[a.index("--price-in") + 1] == "2.0"


def test_the_first_tasks_are_those_of_the_rule_and_the_same_each_time() -> None:
    assert pilot.first(PLAN, 25) != PLAN["instances"] and sorted(pilot.first(PLAN, 25)) == PLAN["instances"]
    assert pilot.first(PLAN, 1) == pilot.first(PLAN, 3)[:1]


def test_it_says_how_much_came_from_the_cache() -> None:
    assert pilot.cached({"tokens_in": 2000, "tokens_cached": 1500}).startswith("75% of 2000")
    assert pilot.cached({}) == "no tokens"


def test_a_second_start_runs_only_what_is_left(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    broke = TASKS[1]["instance_id"]
    p, ran = a_pilot(tmp_path, monkeypatch, lambda i: result(i, "error", 0.1, "HTTP 529") if i == broke else result(i))
    assert p.run(TASKS, 2) == 1 and len(ran) == 8
    p, ran = a_pilot(tmp_path, monkeypatch, result)
    assert p.run(TASKS, 2) == 0 and sorted(ran) == [f"A {broke}", f"C {broke}"]
    assert p.spent() == pytest.approx(6 * 0.4 + 2 * 0.1 + 2 * 0.4)
    p, ran = a_pilot(tmp_path, monkeypatch, result)
    assert p.run(TASKS, 2) == 0 and ran == []


def test_a_refused_key_stops_the_pilot_at_once(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    p, ran = a_pilot(tmp_path, monkeypatch, lambda i: result(i, "error", 0.0, "provider returned HTTP 401: no"))
    assert p.run(TASKS, 1) == 1 and len(ran) == 1


def test_no_run_is_started_that_could_pass_the_total(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    p, ran = a_pilot(tmp_path, monkeypatch, result, total=2.0)
    p.run(TASKS, 1)
    assert len(ran) == 3 and p.spent() < 2.0


def test_an_interrupted_run_counts_as_its_whole_cap(tmp_path: Path) -> None:
    (tmp_path / "begun.jsonl").write_text('{"instance_id": "a"}\n{"instance_id": "b"}\n')
    (tmp_path / "results.jsonl").write_text('{"instance_id": "a", "usage": {"cost_usd_estimate": 0.25}}\n')
    assert pilot.spent(tmp_path, 1.0) == 1.25


def test_it_does_not_start_without_a_key_nor_take_one_that_lies_about(monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv(pilot.KEY, KEY)
    monkeypatch.setattr("sys.stdin", open("/dev/null"))
    with pytest.raises(SystemExit, match="typed in"):
        pilot.ask_key()
    assert pilot.KEY not in pilot.os.environ


def test_the_key_reaches_octopus_by_name_and_no_file(tmp_path: Path, monkeypatch: pytest.MonkeyPatch) -> None:
    monkeypatch.setenv(pilot.KEY, KEY)
    calls: list[list[str]] = []

    def run(cmd: list[str], timeout: float | None = None, input_text: str | None = None) -> Any:
        calls.append(cmd)
        said = {"type": "result", "result": {"state": "FAILED", "summary": KEY, "ended": "error"}}
        out = json.dumps(said) if ri.CONTAINER_BIN in cmd else f"+{KEY}"
        return subprocess.CompletedProcess(cmd, 0, out, KEY)

    monkeypatch.setattr(ri, "run_cmd", run)
    log = tmp_path / "a.log"
    inst = {"instance_id": "a__b-1", "problem_statement": "x"}
    got, patch = ri.run_docker(inst, pilot.config(PLAN, "C"), "r", log)
    assert KEY not in log.read_text() + patch + str(got) and "[ANTHROPIC_API_KEY]" in patch
    assert KEY not in str(calls)
    given = [c for c in calls if pilot.KEY in c]
    assert len(given) == 1 and given[0][1] == "exec" and ri.CONTAINER_BIN in given[0]
    assert calls[0][:3] == ["docker", "rm", "-f"]
