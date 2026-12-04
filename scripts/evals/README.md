# Instruction decisions

```bash
cargo build -p loopflow --bin lf-prompt
uv run python scripts/evals/instruction_levels.py render --output /tmp/lf-level-inputs
# Send each input to the chosen evaluation agent; save each reply as <case-id>.json.
uv run python scripts/evals/instruction_levels.py score --responses /tmp/lf-level-responses
```

Each input contains production-rendered instructions, hypothetical conversation context,
the request, and the same action catalog. Expected actions stay in the case file;
do not send that file to the evaluated agent. Treat `instructions` as its system
guidance and the other input fields as the evaluation request. Use a fresh
conversation for each case.

Replies are one JSON object:

```json
{"actions": ["implement", "verify", "reply"], "rationale": "Apply the requested fix and check it."}
```

Scoring exits 1 for missing replies, malformed replies, missing required actions,
or any action outside that case's allowed set. Keep the original inputs, replies,
score output, model/version and sampling settings together as evaluation evidence.
Record repeated runs separately; do not retry failures until they disappear.

These are proposed-action evaluations. Passing does not prove actual tool effects,
and rendering the cases is not a model evaluation. Provider execution is supplied
by the evaluation environment; this script makes no network calls and assumes no
account. Deterministic prompt, CLI and lifecycle tests cover the underlying
selection and filesystem mechanics independently.

## Checks

```bash
cargo test -p loopflow --test session_cli_tests instruction_inspection
uv run pytest python/tests/test_instruction_levels.py
```

The prompt and CLI checks verify recorded inclusion, exclusion and explanation.
The Python tests verify evaluation scoring, not agent behavior. Render and run
the decision cases above in a capable provider evaluation
environment; retain model/version, inputs, replies and failures. These cases cover
launcher work, taskless Graphs, custom Work clients, guided memory maintenance,
explicit Task adoption, scratch ownership and instruction opt-out. They score
proposed actions; lifecycle integration tests remain the proof of tool effects.

Both macOS CI hosts run native process identity tests.

## Factory & Setup Evals (`factory_eval.py`)

Repo-agnostic benchmark runner for comparing context sets (`AGENTS.md`, skills, docs), Wave/repository work memory (`wave`, `memory_file`, `memory_entries`), skill-to-agent bindings (`--setting skills.<name>.agent=...`), and Graphs across any Git repository with hidden holdout probes, multi-checkpoint slop tracking, transcript leak audits, and blinded cross-provider judging.

```bash
# Inspect tasks, arms, and pre-registered prune rule (zero spend)
uv run python scripts/evals/factory_eval.py list \
  --suite scripts/evals/suites/loopflow/suite.yaml

# Run isolated replicates (works on any repo via --repo ~/src/other)
uv run python scripts/evals/factory_eval.py run \
  --suite scripts/evals/suites/loopflow/suite.yaml \
  --repo . --out /tmp/lf-eval-out \
  --tasks wire_dto_unhinted --arms cond-c-minimal cond-b-domain lf-implement-codex

# Re-run holdout probes on existing completed sandboxes without re-running agents
uv run python scripts/evals/factory_eval.py reprobe \
  --suite scripts/evals/suites/loopflow/suite.yaml --out /tmp/lf-eval-out

# Grade anonymized diffs with a separate judge provider and emit scorecard
uv run python scripts/evals/factory_eval.py grade \
  --suite scripts/evals/suites/loopflow/suite.yaml --out /tmp/lf-eval-out
```

Unit tests: `uv run pytest python/tests/test_factory_eval.py`.
