# Evals & Experiments

## Model (`lf eval`)

Three composable pieces, built on Loopflow configs and skills:

- **Eval (`.lf/evals/<id>/eval.yaml`)** — the problem and how to score it: unhinted `prompt.md`, `base_commit`, optional `reference_commit`, hidden `holdout/` + `probe_cmd`, `scale` (`unit` = `[0, 1]` default, `unbounded` = `[0, ∞)`), and optional `judge` skill (`eval-judge` default for `unit`, `none` default for `unbounded`). Never specifies how to solve it. Shared `cache_paths` / `symlink_paths` live once in `.lf/evals/defaults.yaml`.
- **Config** — a Loopflow configuration (`settings` such as `graph`, `agent`, `skills.implement.agent`, `overlay_files` such as `.lf/SOUL.md` or `.lf/graphs/*.yaml`, optional `skill` for single-skill evals, optional `wave`/memory). Maps 1:1 to `lf eval apply`.
- **Experiment (`.lf/evals/experiments/<name>.yaml`)** — named eval IDs + candidate Configs + optional held-constant `base_config` + `win_rule`. At run time, `effective = merge(eval.base_config, experiment.base_config, candidate)`.

Mine new systems-design evals from any repo's session history, git/PR history, and open Tasks with `lf add-evals`.

```bash
# Browse evals and experiments (add --json for machine output)
lf eval list
lf eval show skill-agent-routing

# Zero-LLM validation: prove holdouts fail at base_commit and pass at reference_commit
lf eval validate
lf eval validate session_hot_scan

# Run one eval against your current repo config (honors -a / --setting / --graph / --skill)
lf eval run session_hot_scan
lf eval run session_hot_scan -a codex --skill implement

# Compare your branch's .lf/ edits against main (no experiment YAML needed)
lf eval run session_hot_scan --vs main

# Run a named experiment (auto-grades unless --no-grade; stores runs in $LF_HOME/eval-runs/)
lf eval run skill-agent-routing

# Inspect, re-probe, re-grade, or install the winner from the latest run (or pass a run ID)
lf eval report
lf eval reprobe
lf eval grade
lf eval apply --commit
```

Unit tests: `cargo test -p loopflow --lib lf::commands::eval::`.

## Instruction decisions (`instruction_levels.py`)

```bash
cargo build -p loopflow --bin lf-prompt
uv run python scripts/evals/instruction_levels.py render --output /tmp/lf-level-inputs
uv run python scripts/evals/instruction_levels.py score --responses /tmp/lf-level-responses
```

Unit tests: `uv run pytest python/tests/test_instruction_levels.py`.
