# Benchmarks

Director's north star is the SWE-bench leaderboards. This folder holds the adapters and the ablation protocol used to measure it. Results go in `benchmarks/runs/` (git-ignored).

## SWE-bench

Three parts:

1. `swebench/run_instances.py` runs Director on each instance and writes `predictions.jsonl`.
2. `swebench/evaluate.py eval` scores those predictions with the official harness.
3. `swebench/evaluate.py table` compares runs.

### How a run works

By default every instance runs in its own official SWE-bench instance container (`swebench/sweb.eval.x86_64.<id>`). Each image already has the repository at `/testbed` on the base commit, with its test environment installed. Steps per instance:

1. Start the container and mount a static Linux `director` read-only.
2. Pin files that are already untracked (build artifacts), so they never leak into the patch.
3. Write the issue text to a file and run `director run --task-file ...`.
4. Collect `git diff` of every change, new files included, as the prediction.
5. Remove the container.

The model's commands therefore never run on your machine. `--runtime host` exists for quick local work. It refuses to start without `--allow-host` because commands would then run unsandboxed.

### Fairness rules (enforced in code, covered by tests)

- The agent sees only `problem_statement`. `hints_text` is off unless `--with-hints` is given, and is then recorded in `config.json`.
- Hidden tests (`FAIL_TO_PASS`, `PASS_TO_PASS`, `test_patch`) and the gold `patch` are dropped when instances load. They cannot reach a prompt or an acceptance check.
- Configurations in one comparison use the same model, the same budgets and the same dataset slice.
- API keys go into containers by name only (`docker run -e NAME`). Inside, Director's environment allowlist keeps them away from model-run commands.

### Ablation configurations

| Config | What runs | Flag |
|---|---|---|
| A | Bare loop: one shell tool, minimal prompt, no masking, no repair rounds | `--config A` |
| C | Full Director: all tools, observation masking, verify and repair | `--config C` (default) |
| Agent | An external agent CLI driven by Director (`claude`, `codex`, ...) | `--agent <id>` |

A against C on the same model measures what the harness adds. The SWE-bench numbers people quote also depend heavily on the scaffold, so always report A next to C.

### Commands

```bash
# 1. Static Linux binary (or download the `director-x86_64-linux-musl` CI artifact)
benchmarks/swebench/build_linux.sh

# 2. Ten instances of Verified, config A then C, same model and budgets
python benchmarks/swebench/run_instances.py --model anthropic/claude-sonnet-4-5 \
    --config A --limit 10 --run-id a-sonnet --price-in 3 --price-out 15
python benchmarks/swebench/run_instances.py --model anthropic/claude-sonnet-4-5 \
    --config C --limit 10 --run-id c-sonnet --price-in 3 --price-out 15

# 3. Score with the official harness (pip install swebench; needs Docker)
python benchmarks/swebench/evaluate.py eval benchmarks/runs/a-sonnet
python benchmarks/swebench/evaluate.py eval benchmarks/runs/c-sonnet

# 4. Compare
python benchmarks/swebench/evaluate.py table benchmarks/runs/a-sonnet benchmarks/runs/c-sonnet
```

Useful options:

- `--shard 0/4` splits a run across machines.
- `--workers N` runs N instances at once.
- `--instance-ids ...` picks specific instances.
- `--instances-file` uses a local JSON or JSONL file instead of Hugging Face.
- `--dry-run` prints the plan.

Runs resume: instances already in `results.jsonl` are skipped.

### What gets reported

`evaluate.py table` prints, per run:

- Resolve rate.
- Empty patches and errors.
- Estimated spend and spend per resolved instance (needs `--price-in`/`--price-out`).
- Tokens and minutes per task.

It also counts how often Director's own `VERIFIED` state agreed with the hidden tests. That number only means something once runs carry their own acceptance checks. On SWE-bench the gate has no checks by default, because the hidden tests are off limits.

### Not yet done

- Agent-authored reproduction tests as acceptance checks (lets the gate verify and repair on SWE-bench without touching hidden tests).
- Terminal-Bench adapter.
- A results table in this README, filled from real runs.

### Tests

```bash
python -m pytest -q benchmarks/swebench
```
