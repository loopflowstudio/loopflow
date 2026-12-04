---
requires: a number to establish, or a change to compare against one
produces: a vetted measurement with its result and limiter
action_style: procedural
---
Get a number you can trust, and say what limits it.

Write the exact claim you want to test ("export is 30% faster at p50 on 60k rows"). Use the existing benchmark harness first (or build the smallest one printing metric, error count, and work done on a real workload — never artificial load). Freeze the harness once a comparison starts; changing it starts a new baseline.

Verify every check from real runs, never code reading:
1. **Limiter:** profile a separate run and map the hot spot to source (an unexplained gap is inconclusive).
2. **Fairness:** match build, flags, data, versions, and cache state to production on both sides.
3. **Arithmetic:** confirm the gain fits Amdahl's limit.
4. **Correctness:** count errors and compare outputs/digests (fast rejections or altered behavior invalidate speed).
5. **Reproducibility:** run each side ≥ 5 times alternating; report median and range (gaps inside run-to-run noise are no measurable difference).
6. **Impact & scope:** confirm work ran inside the timed region and state micro gains as their share of the path someone waits on.

Lead with the result (better, worse, no measurable difference, or inconclusive) plus number, unit, run count, range, and limiter (missing runs are missing, never zero; for inconclusive, say what would settle it).

## Comparing a change

Build and compare against the last kept commit. Keep only when it clears noise and behavior holds (equal speed with less code is a keep; tiny gains adding real complexity are not); otherwise revert the commit and anything it motivated. Append a row (`commit, value, result, hypothesis, limiter`) to `.lf/scratch/measure.html` (one self-contained page with the latest result above the table, borrowing the repo's visual language if it has one).
