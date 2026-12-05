# Evals & Experiments

## Model (`lf eval`)

Three composable pieces, built on Loopflow skills and configs:

- **Eval (`.lf/evals/<id>/eval.yaml`)** — a reusable **Task** (skill or `graph:<name>`, unhinted `prompt.md`, `base_commit`, optional `reference_commit`, hidden `holdout/`) plus a **Judge Skill** (default builtin `eval-judge`), optional `scale` (`unit` = `[0, 1]` default, `unbounded` = `[0, ∞)`), and optional fixed `base_config`. Knows nothing about candidate configs.
- **Config** — a Loopflow configuration overlay (`settings` such as `skills.implement.agent`, `soul`, `overlay_files`, `wave`/memory, optional `task_override` or `lf_bin`).
- **Experiment (`.lf/evals/experiments/<name>.yaml`)** — one or more Evals + candidate Configs + optional held-constant `base_config` + `win_rule`. At run time, `effective = merge(eval.base_config, experiment.base_config, candidate)`. When a candidate wins, `lf eval apply` installs only the winning candidate's delta into the repository (and `--publish` opens the PR with the scorecard).

Mine new systems-design evals from any repo's session history, git/PR history, and open Tasks with the `add-evals` builtin skill (`lf add-evals`).

```bash
# Zero-LLM validation: prove every eval fails at base_commit and passes at reference_commit
lf eval validate --evals .lf/evals

# Inspect an experiment (zero spend)
lf eval list --experiment .lf/evals/experiments/skill-agent-routing.yaml

# Run isolated replicates
lf eval run \
  --experiment .lf/evals/experiments/skill-agent-routing.yaml \
  --repo . --out /tmp/lf-eval-out

# Grade anonymized outputs with each eval's Judge Skill (`lf -b skill eval-judge`)
lf eval grade \
  --experiment .lf/evals/experiments/skill-agent-routing.yaml --out /tmp/lf-eval-out

# Render Markdown scorecard
lf eval report --out /tmp/lf-eval-out

# Install the winning Config into the repo (add --publish to open a PR via `lf publish`)
lf eval apply \
  --experiment .lf/evals/experiments/skill-agent-routing.yaml \
  --out /tmp/lf-eval-out --repo . --commit
```

Unit tests: `cargo test -p loopflow --lib lf::commands::eval::`.

## Instruction decisions (`instruction_levels.py`)

```bash
cargo build -p loopflow --bin lf-prompt
uv run python scripts/evals/instruction_levels.py render --output /tmp/lf-level-inputs
uv run python scripts/evals/instruction_levels.py score --responses /tmp/lf-level-responses
```

Unit tests: `uv run pytest python/tests/test_instruction_levels.py`.
