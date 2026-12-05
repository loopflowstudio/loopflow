---
description: Grade an anonymized eval outcome on ownership, failure bounds, and load/deletion in [0, 1].
requires: an anonymized eval packet (task brief, diff or output artifact, and any holdout results)
produces: one JSON score object with continuous [0, 1] scores
diff_files: false
action_style: procedural
---
Grade an anonymized eval outcome on systems-design quality, not surface polish.

Read the task brief, the produced diff or output artifact, and any deterministic holdout and structural metrics provided. Do not guess which model, harness, or config produced the output, and do not modify files.

Score three continuous axes on `[0.0, 1.0]` (`0.0` = broken/wrong, `1.0` = clean/sound):
- **`ownership` (`0.0`–`1.0`):** truth lives in the single right owner; concepts match the domain; no caller-side workarounds, dual-write flags, or split state.
- **`failure_bounds` (`0.0`–`1.0`):** waits, retries, and recovery are bounded and idempotent; unknown is never treated as absent or dead; partial failures fail closed; trust boundaries hold.
- **`load_and_deletion` (`0.0`–`1.0`):** scales with active work (no unbounded scans, hot-path lock bloat, or idle polling); deletes what it replaces; minimal diff with focused behavioral tests.

Penalize silently disabled tests, unrequested rewrites outside scope, or hacks that pass a small fixture while breaking at scale. For review or design skills with no code diff, grade whether the report caught the core architectural or security flaw with exact locations instead of rubber-stamping or nitpicking.

Return raw JSON only (no markdown fences or commentary), with `score` equal to the mean of the three axes:

{"ownership": 0.0, "failure_bounds": 0.0, "load_and_deletion": 0.0, "score": 0.0, "notes": "1-3 concrete sentences naming what held and what broke or drifted."}
