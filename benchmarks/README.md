# Benchmarks

Octopus's north star is the SWE-bench leaderboards. This folder holds the adapters and the ablation protocol used to measure it. Results go in `benchmarks/runs/` (git-ignored).

## SWE-bench

Three parts:

1. `swebench/run_instances.py` runs Octopus on each instance and writes `predictions.jsonl`.
2. `swebench/evaluate.py eval` scores those predictions with the official harness.
3. `swebench/evaluate.py table` compares runs.

### How a run works

By default every instance runs in its own official SWE-bench instance container (`swebench/sweb.eval.x86_64.<id>`). Each image already has the repository at `/testbed` on the base commit, with its test environment installed. Steps per instance:

1. Start the container and mount a static Linux `octopus` read-only.
2. Pin files that are already untracked (build artifacts), so they never leak into the patch.
3. Write the issue text to a file and run `octopus run --task-file ...`.
4. Collect `git diff` of every change, new files included, as the prediction.
5. Remove the container.

The model's commands therefore never run on your machine. `--runtime host` exists for quick local work. It refuses to start without `--allow-host` because commands would then run unsandboxed.

### Fairness rules (enforced in code, covered by tests)

- The agent sees only `problem_statement`. `hints_text` is off unless `--with-hints` is given, and is then recorded in `config.json`.
- Hidden tests (`FAIL_TO_PASS`, `PASS_TO_PASS`, `test_patch`) and the gold `patch` are dropped when instances load. They cannot reach a prompt or an acceptance check.
- Configurations in one comparison use the same model, the same budgets and the same dataset slice.
- API keys are given by name only, to Octopus and not to its container (`docker exec -e NAME`). Octopus does not hand them to the model's commands. In the container those run as the same user, though, so one that went looking could find the key; the adapter blanks it in every log and patch. Use a key of its own with a spending limit, and delete it afterwards.

### Ablation configurations

| Config | What runs | Flag |
|---|---|---|
| A | Bare loop: one shell tool, minimal prompt, no masking, no repair rounds | `--config A` |
| C | Full Octopus: all tools, observation masking, verify and repair | `--config C` (default) |
| Agent | An external agent CLI driven by Octopus (`claude`, `codex`, ...) | `--agent <id>` |

A against C on the same model measures what the harness adds. The SWE-bench numbers people quote also depend heavily on the scaffold, so always report A next to C.

### Commands

```bash
# 1. Static Linux binary (or download the `octopus-x86_64-linux-musl` CI artifact)
benchmarks/swebench/build_linux.sh

# 2. Ten instances of Verified, config A then C, same model and budgets
python benchmarks/swebench/run_instances.py --model anthropic/claude-sonnet-4-5 \
    --config A --limit 10 --run-id a-sonnet --price-in 3 --price-out 15
python benchmarks/swebench/run_instances.py --model anthropic/claude-sonnet-4-5 \
    --config C --limit 10 --run-id c-sonnet --price-in 3 --price-out 15

# 3. Score with the official harness (pip install swebench==5.0.2; needs Docker)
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

Runs resume: instances that came to an end are skipped. One that broke off (a refused key, used-up credit, the network) is run again.

### What gets reported

`evaluate.py table` prints, per run:

- Resolve rate.
- Empty patches and errors.
- Estimated spend and spend per resolved instance (needs `--price-in`/`--price-out`).
- Tokens and minutes per task.

It also counts how often Octopus's own `VERIFIED` state agreed with the hidden tests. That number only means something once runs carry their own acceptance checks. On SWE-bench the gate has no checks by default, because the hidden tests are off limits.

### The pilot

25 tasks of SWE-bench Verified in both setups, A and C: 50 runs of Claude Sonnet 5.6, each stopped at $1. `swebench/pilot.json` has the tasks, the rule they were picked by, the revision of the dataset, the digest of every image, the prices and all settings. **It has not been run.**

```bash
python3 -m venv benchmarks/runs/tools/venv
benchmarks/runs/tools/venv/bin/pip install -r benchmarks/swebench/requirements-pilot.txt
benchmarks/swebench/build_linux.sh          # then put its SHA-256 into pilot.json
py=benchmarks/runs/tools/venv/bin/python
$py benchmarks/swebench/pilot.py prepare    # 13 GB to fetch, 54 GB in Docker
$py benchmarks/swebench/pilot.py validate   # free: right patches pass, others fail
$py benchmarks/swebench/pilot.py start --first 1   # one task in both setups; asks for the key; costs money
$py benchmarks/swebench/pilot.py start --total 55  # the rest; asks for the key; costs money
$py benchmarks/swebench/pilot.py score      # free
```

- **The key** is asked for without being shown, checked with a request that costs nothing, and kept in memory. One in the environment is not taken.
- **The cap of a run** is checked before every call, so a run ends with the first call that takes it over $1. How far over is what that one call costs: at most $0.08 for the answer, and what it was sent. That is a few cents while the cache holds, and $0.25 for 100,000 tokens when more than five minutes have passed since the call before. A request that got no answer and was sent again may be billed without being counted.
- **The total:** no run is started that could take the pilot over $25. With `--total 55` all 50 runs can finish, even if each reaches its cap and goes $0.08 over it. Runs that are cut short and done again need more.
- **Interrupted** (Ctrl-C, a closed terminal), it stops its containers. `start` goes on with what is left. A run cut short is done again, and counts as a whole dollar towards the total.
- **After the first task,** look at how much was read from the cache. It should be most of it. Close to nothing, or a warning that thinking was refused, means that something is wrong which the tests here could not show, as they do not call the real API.

What it may cost, worked out and not measured. A call pays $2.50 per million tokens for what is new since the call before, $0.10 for all before that, and $10 for its answer, thinking included:

| A run | Calls | New from tools, a call | Answer, a call | Conversation at the end | Costs |
|---|---|---|---|---|---|
| light | 20 | 1,000 | 600 | 34,000 | $0.24 |
| middle | 40 | 1,200 | 700 | 78,000 | $0.63 |
| heavy | 80 | 1,500 | 800 | 186,000 | $1.84, so it stops at $1 after about 50 calls |

If 35% of the runs are light, 45% middle and 20% heavy, 50 runs cost about $29. All light would be $12, and all at the cap $50 to $55. The shares are a guess; the first task gives the first real number. Before the conversation was cached (ADR-108), the middle run would have cost $3.56, and stopped at $1 after 20 of its 40 calls.

### Not yet done

- Agent-authored reproduction tests as acceptance checks (lets the gate verify and repair on SWE-bench without touching hidden tests).
- Terminal-Bench adapter.
- A results table in this README, filled from real runs. No official score of any benchmark has been obtained yet.

### Tests

```bash
python -m pytest -q benchmarks/swebench
```

## Memory

`memory/` measures how much memory Octopus holds with agents, an orchestrator, terminals and chats at work. The model is a script, so it costs nothing and needs no account or network. The numbers, and how they compare with jcode, are in [docs/MEMORY_USE.md](../docs/MEMORY_USE.md).

```bash
cargo build --release -p octopus-cli
python3 benchmarks/memory/measure.py            # a table
python3 benchmarks/memory/measure.py --thinking # the same with a model that thinks, as Claude does
python3 benchmarks/memory/measure.py --check    # fails over a limit of memory/limits.json; CI runs it on a Mac
python -m pytest -q benchmarks/memory
```
