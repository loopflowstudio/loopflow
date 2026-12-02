# LOO-1185: Build Graph reviews the compressed change, not each pass

"lets take concept review out of the inner loop and add a other way of loop
outside of it w compress then concept review" (Jack, 2026-12-02).

On LOO-1145 the old build loop ran 22 passes overnight: each concept-review
graded the uncompressed pass just built, found gaps mostly in plumbing the
previous pass added, and realign turned them into the next pass (14.5k lines,
~3.5k of unrequested sync-transport hardening). Reviewing after compress means
the review grades the simplified whole change, so plumbing compress would cut
never becomes a finding.

## Outcome

`lf graph show build` prints (today it prints compress after realign):

```
cmd: sync
implement
compress
concept-review
realign
qa
pr-publish
```

and a Task run on `code`, `feature`, `pursue` or `redesign` (all reach build
through `graph: build`) runs compress before concept-review in every outer
pass. `qa` and `pr-publish` still run once after the loop settles.

## Design

`rust/loopflow-definitions/src/builtins/task/graph/build.yaml`:

```yaml
description: Build the plan pass by pass, simplify and review the whole change, then try it.
steps:
- loop:
    - loop:
        - cmd: sync
        - implement         # decides: another planned pass, or ready for review
    - compress              # simplify what the passes built
    - concept-review        # read-only: reviews the compressed change, writes scratch/concept-review.html
    - realign               # iterate if implementation work remains
- qa
- pr-publish
```

The graph file is the source of truth; the engine compiles it generically, so
no runner code changes. Compress now runs once per outer pass instead of once
per Task: one extra agent step only when realign iterates. Each rerun is cheap
when the fix is small, and it keeps the review grading compressed code every
time. (Running compress once outside the loop would let a realign fix reach qa
unreviewed-after-compress, or reviewed-before-compress; the brief's shape
avoids both.)

`quick.yaml` has no review or compress in its loop; unchanged. `plan.yaml`'s
concept-review reviews the plan before code; unchanged.

## Changes (one pass)

- `build.yaml` as above.
- `rust/loopflow-execution/src/graph/compiled.rs`
  `builtin_graphs_compile_expected_steps_and_loops_without_stops`, pursue case:
  labels become `… sync, implement, compress, concept-review, realign, qa,
  pr-publish`; returns `(5, 4)` inner and `(8, 4)` outer (realign at index 8
  jumps back to sync at 4). This is the test that fails if the order regresses.
- `docs/orchestration.md`: the Loops section (lines ~143–178) — prose ("puts
  implementation in an inner loop and compress + design review in an outer
  loop, then runs qa once"), the yaml block, and the "one small fix sends the
  loop back through sync, implement, compress and concept-review so the review
  page covers the corrected, compressed change before qa" paragraph; line ~250
  comment `# sync/implement, compress, concept-review, realign, qa, publish PR`.
- `docs/index.md:122`: `(sync → implement` inside `compress → concept-review →
  realign)`.
- `rust/loopflow-definitions/src/builtins/task/skill/realign.md` iterate bullet:
  "Name the next pass so `implement` makes the fix and `compress` and
  `concept-review` go over it." Then regenerate goldens
  (`uv run python tests/goldens/update_goldens.py`; `builtin_realign.md` mirrors it).
- `ship-review.md`: says nothing about step order (checked); no change.
- `scripts/evals/instruction_levels.json` `build_realign_small_code_fix`
  context: "Iterating repeats sync, implement, compress, concept-review and realign."
- `.lf/qa/skills.md` lines ~55–57: the fixture build loop description gains
  `compress` before `concept-review`.

`task_graph.rs` `a_step_two_parts_share_is_placed_by_the_cursor_not_its_name`
only asserts concept-review appears in plan and build; still holds.
`graph/mod.rs:1552` and `runner.rs:548` use synthetic graphs; untouched.
No Swift or wire type names build's steps.

## Acceptance check

```bash
cargo test -p loopflow-execution --lib graph::compiled::
cargo run -q -p loopflow -- graph show build   # prints the order above
uv run python tests/goldens/update_goldens.py && git diff --stat tests/goldens   # only builtin_realign.md changes
```

## Demo

`lf graph show build` from the branch build prints compress before
concept-review inside the loop. On a live Task, `lf task status <ID> --json`
during build shows the step sequence implement → compress → concept-review.

## Exclusions

No change to compress, concept-review or implement skill bodies beyond the
realign bullet; no change to how loops iterate.
