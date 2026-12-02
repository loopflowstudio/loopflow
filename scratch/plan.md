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
- `rust/loopflow-definitions/src/builtins/task/skill/realign.md` "Deciding a
  loop": replace the `iterate` bullet and the "past ~3 review passes" clause
  with the stopping rule below. Then regenerate goldens
  (`uv run python tests/goldens/update_goldens.py`; `builtin_realign.md` mirrors it).
- `build.yaml` `description:` becomes the text shown in Design (today it says
  "review the whole change, then simplify").
- `ship-review.md`: says nothing about step order (checked); no change.
- `scripts/evals/instruction_levels.json` `build_realign_small_code_fix`
  context: "Iterating repeats sync, implement, compress, concept-review and realign."
- `.lf/qa/skills.md` lines ~55–57: the fixture build loop description gains
  `compress` before `concept-review`.

`task_graph.rs` `a_step_two_parts_share_is_placed_by_the_cursor_not_its_name`
only asserts concept-review appears in plan and build; still holds.
`graph/mod.rs:1552` and `runner.rs:548` use synthetic graphs; untouched.
No Swift or wire type names build's steps.

## Stopping rule (review for ship-review)

LOO-1145 stopped at "loop 1 pass 4, loop 2 pass 21": realign's "~3 review
passes" escalation never fired, and its "iterate for any remaining in-scope
implementation fix" meets a concept-review built to read the change fresh,
so every round finds something. The reorder removes one source of findings;
it does not change what stops the loop (concept-review, 2026-12-02).

Chosen (headless, recommended option (a) in `scratch/questions.md`): the exit
condition is the plan, not the reviewer. realign's loop bullets become:

- `iterate` when a behavior the plan promises is missing or broken, or the last
  round's own change introduced a defect. Name the next pass so `implement`
  makes the fix and `compress` and `concept-review` go over it.
- `advance` otherwise. Every other in-scope finding goes to
  `## Deferred findings`, which ship-review already reads.
- `blocked` keeps its premise-collision and irreversible-choice cases; the
  "~3 review passes" clause is deleted (the plan-based rule replaces it).

Passed over: an engine iteration cap (a knob that stops a correct long build
like a runaway one); reorder only (LOO-1145's 3.5k lines of sync hardening
came from review findings compress would not have cut). realign's rule
outranks `DECISION_CRITERIA` in `graph/output.rs` ("Follow the skill's rule"),
so no engine change. If ship-review rejects (a), drop these bullets and file
the rule as its own Task.

`scripts/evals/instruction_levels.json` `build_realign_small_code_fix` still
expects iterate (the fix is a promised behavior); only its context line changes.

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

No change to compress, concept-review or implement skill bodies, and no engine
change to how loops iterate.

## Docs written

`docs/orchestration.md` (Loops section: prose, yaml, stopping rule, feature
comment) and `docs/index.md:122` already describe the new order; implement
leaves them alone unless behavior differs.

## Next pass

One pass: everything under Changes plus the stopping rule, then the
acceptance check. It teaches whether the realign golden and eval context are
the only text tied to the old order.

## Deferred findings

- Loop naming in status: `loop_passes` (`rust/loopflow-storage/src/graph.rs`)
  labels loops by flattened index ("loop 1 pass 4, loop 2 pass 21") and "pass"
  means both a planned slice and a review round. Naming loops by their deciding
  step ("realign round 21, implement pass 4") touches status rendering, the wire
  text and docs: its own Task.
- qa's own fixes reach the PR uncompressed and unreviewed (true before this
  change); ship-review can send the Task back to build. Leave unless seen on a
  real Task.
