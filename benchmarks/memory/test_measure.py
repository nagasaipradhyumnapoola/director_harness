"""Tests of the measuring itself. Run: python -m pytest benchmarks/memory"""

from __future__ import annotations

import json
import os
import subprocess
import sys
import time
import urllib.request

import pytest

import measure
import processes
import scripted


def row(held: float, **more: float) -> dict[str, float]:
    return {"held": held, "server": held, "rss": held, "processes": 1, "others": 0.0} | more


def test_the_middle_of_several_runs_is_told_with_the_least_and_the_most():
    r = measure.middle([row(9.0), row(5.0), row(6.0)])
    assert (r["held"], r["least"], r["most"]) == (6.0, 5.0, 9.0)


def test_only_what_is_over_its_limit_is_named():
    results = {"idle": row(10.0), "chats-1": row(20.0, asleep=12.0)}
    limits = {"idle": 10, "chats-1": 25, "chats-1.asleep": 11, "agents-10": 1}
    assert measure.over(results, limits) == ["chats-1.asleep holds 12.0 MB, more than its limit of 11 MB"]


def test_every_limit_is_of_a_workload_that_is_measured():
    known = {f"{kind}-{size}" if size else kind for kind, size, _ in measure.plan(None, measure.COUNTS, 1)}
    for system, limits in json.loads((measure.HERE / "limits.json").read_text()).items():
        assert limits, system
        assert {k.partition(".")[0] for k in limits} <= known


def test_a_workload_nobody_knows_is_refused():
    with pytest.raises(SystemExit, match="no workload agent"):
        measure.plan(["agent"], (1,), 1)


@pytest.mark.skipif(sys.platform not in ("darwin", "linux"), reason="no way to ask there")
def test_what_a_process_and_its_children_hold_is_counted():
    size = 40 * measure.MB
    child = f"import time; b = bytearray(b'x') * {size}; print('ready', flush=True); time.sleep(60)"
    parent = f"import subprocess, sys; subprocess.run([sys.executable, '-c', {child!r}])"
    p = subprocess.Popen([sys.executable, "-c", parent], stdout=subprocess.PIPE, start_new_session=True)
    try:
        assert p.stdout and p.stdout.readline() == b"ready\n"
        s = processes.sample(p.pid, "no such name")
        # The one that was started is ours, and its child is another's.
        assert s.held < size < s.held_by_others < 3 * size
    finally:
        os.killpg(p.pid, 9)
        p.wait()


def test_the_model_has_files_read_and_then_waits():
    m = scripted.Model()
    try:
        def ask(messages: list[dict[str, object]]) -> dict[str, object]:
            body = json.dumps({"model": "m", "messages": messages, "tools": [
                {"type": "function", "function": {"name": "read_file"}}]}).encode()
            r = urllib.request.Request(f"{m.url}/v1/chat/completions", body, {"content-type": "application/json"})
            with urllib.request.urlopen(r, timeout=10) as answer:
                return json.load(answer)["choices"][0]["message"]

        task = {"role": "user", "content": scripted.TASK.format(turns=1)}
        first = ask([task])
        assert first["tool_calls"]
        m.release()
        began = time.monotonic()
        last = ask([task, first, {"role": "tool", "tool_call_id": "1", "content": "text"}])
        assert not last.get("tool_calls") and time.monotonic() - began < 5
    finally:
        m.close()


def test_whole_answers_of_the_messages_protocol_carry_sealed_thinking() -> None:
    m = scripted.message("m", "tool", ("read_file", {"path": "a"}))
    assert [b["type"] for b in m["content"]] == ["thinking", "tool_use"]
    assert len(m["content"][0]["signature"]) == scripted.THOUGHT
