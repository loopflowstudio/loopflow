# Clean up QueuedCompletion wire sentences (e4fdfa)

Indivisible change, one PR, copy only. No protocol bump, no schema change, no
Swift production code.

## What to build

Every surface shows a queued completion's sentence beside the Work it belongs
to: under the Work title in Desktop, after `LABEL:` in `lf ready`, in a
notification titled with the Work. So the rule is:

**A `QueuedCompletion` sentence names its Work only inside a command to run.**

Two of the four sentences break it or mislead. After this change
(`rust/loopflow-model/src/delivery.rs`, `QueuedCompletion::of`):

| State | `word` | `sentence` |
|---|---|---|
| PR publishing or open | `Completes on merge` | unchanged: `<label> will complete when PR #<n> merges` |
| PR closed without merging | `Completion failed` | unchanged: `PR #<n> was closed without merging; publish again or abandon the Task` |
| No PR hold, recorded error | `Completion failed` | `Could not complete: <error>. Retry: lf work complete <label>` |
| No PR hold, no error | **`Completion queued`** | `Completion is queued. Finish now: lf work complete <label>` |

`status` values are unchanged, so Waiting counts, tone, and filters do not move.

Why the last row changes both fields. Observed: this state exists only after
a request was recorded (`request_completion_in`, at Run end or from
`lf work complete` against a PR hold) and before settlement ran — normally an
instant, lasting only when settlement was interrupted or the PR merged without
a settling read. "Ready to complete; run lf work complete" tells a person to
ask for what is already asked. The command is still the honest way to push a
lingering request through (`complete_task_now` records completion and clears
the request), so it stays as an offer, not an instruction. The word changes
with it because **Ready to complete** on a sidebar row makes the same false
claim in two words.

## Demo

```text
$ lf ready
Laptop
  LOO-12: Could not complete: tracker offline. Retry: lf work complete LOO-12
  LOO-14: PR #1979 was closed without merging; publish again or abandon the Task
```

Both lines come from one `println!("  {label}{attended}: {sentence}")`.
Desktop **Workflow** facet and the failed-completion notification read
`Could not complete: tracker offline. Retry: lf work complete LOO-12` under
the Work title, with no second `LOO-12` leading the line. A request-only Work
reads **Completion queued** in the sidebar and All Work **State**.

## Data structures and key functions

No type changes. `QueuedCompletion { status, word, sentence }` and
`QueuedCompletion::of(label, hold, error)` keep their shapes; `label` is still
needed for the command and the wait sentence.

- `delivery.rs` `QueuedCompletion::of`: the two `format!` strings and the word.
- `rust/loopflow/src/lf/commands/machine.rs` `print_state`: delete the
  `strip_prefix` branch and its comment; print every failed completion as
  `  {label}{attended}: {sentence}`.

## Delete — do not maintain

- The `strip_prefix(&format!("{label} "))` branch in `print_state`. It exists
  only to undo the label `of` baked in. Nothing of it survives.
- The string `Ready to complete` everywhere (code, fixtures, docs). No alias,
  no client-side mapping of the old word: `word` is display text that travels
  on the wire, and old clients render whatever arrives.

## Constraints

- Wire shape is untouched; `tests/fixtures/dto/server_schema.json` must not
  change. If it does, something other than copy moved.
- Swift clients render `word` and `sentence` verbatim. No Swift source under
  `swift/Loopflow*/` (non-test) mentions either string today; keep it so.
- `CompletionReason::Queued` passes the sentence into `lf work show` / `ls`
  as `actions.reason`, `next_move.reason`, and `condition.reason`. Those
  follow automatically and are pinned by `task_delivery_rows.json`.
- `CompletionHold::wait(label)` is also the `lf work complete` reply and the
  Desktop/Mobile Notice (`TaskCompletion::Waiting`), where nothing else names
  the Work. It stays label-led. See `questions.md` 2.

## Files that pin the old text

Rust
- `rust/loopflow-model/src/delivery.rs` tests (`queued_completion_distinguishes_ready_from_failed_settlement`)
- `rust/loopflow-storage/src/sqlite/machine_state.rs:478` (ready sentence)
- `rust/loopflow-execution/src/ops/machine_state.rs:1263,1269` (word; `could not complete: blocked` is now capitalised)
- `rust/loopflow/tests/task_list_cli.rs:459` — tighten: assert the `lf ready`
  line equals `{label}: {sentence}` and that the sentence starts with
  `Could not complete:`, so a returning label prefix fails the test.

Fixtures
- `tests/fixtures/dto/task_delivery_rows.json` (sentence + three `reason` copies)
- `tests/fixtures/dto/task_condition_states.json:426-427` (word + sentence)

Swift (tests only)
- `swift/LoopflowTests/WorkPortfolioTests.swift:633-634` (`guide` row)
- Desktop/Mobile read the shared DTO fixtures; `ContractFixtureTests`,
  `WorkAttentionTests`, `WorkFeedTests` use the closed-PR sentence and should
  pass unchanged.

Docs
- `docs/server.md:971-972` table; add the one-line rule above it.
- `docs/surfaces.md:1399`, `docs/work.md:645` (**Ready to complete** → **Completion queued**).
- `release/unreleased/`: not needed; no upgrade step.

## Verify

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-model --lib delivery:: < /dev/null
env … cargo test -p loopflow-execution --lib ops::machine_state:: < /dev/null
env … cargo test -p loopflow-storage --lib sqlite::machine_state:: < /dev/null
env … cargo test -p loopflow --test task_list_cli failed_queued_completion < /dev/null
env … cargo test -p loopflow --test dto_fixtures < /dev/null
scripts/test_desktop.sh --filter WorkPortfolioTests
git grep -n -i 'ready to complete\|could not complete:' -- ':!.lf'   # only the new capitalised sentence remains
git diff --stat -- tests/fixtures/dto/server_schema.json             # empty
```

Expected: all pass; the grep shows no `Ready to complete` and no
`<label> could not complete`.

## Slices

1. `QueuedCompletion::of` strings + model tests + `print_state` simplification
   + CLI test. (The only behaviour.)
2. Remaining Rust assertions and the two DTO fixtures.
3. Swift test fixture row, then docs.

## Visual Intent

No view, layout, or control changes; two strings change inside existing
`MetaLine` facts and `Text` rows.

- **Chrome budget.** Unchanged. Nothing added, folded, or removed.
- **Hierarchy.** Unchanged. The Workflow facet's sentence stops restating the
  title above it, so the title is the only place the Work is named.
- **Surfaces and themes.** Reuses `MetaLine.Fact` (`QueuedCompletion.fact`)
  and `OutlinerTablePalette.applyDetail` as is. **Completion queued** stays
  neutral ink with no dot, like **Completes on merge**; warning ink stays
  scoped to **Completion failed**.
- **Visual verification.** `uv run python scripts/loopflow-dev.py screenshots`
  and inspect the `queuedWaiting`, `queuedFailed`, `queuedChildren`, and
  `queuedTable` captures in Loopflow Dark, Loopflow Light, and Terracotta:
  check **Completion queued** fits the narrow sidebar and State column without
  truncating (same length as the word it replaces).

## Observed, not in scope

- A parent whose queued request predates a child: at merge, `complete_task`
  returns `WaitingForChildren` and clears the request with no message. Until
  then its sentence promises completion on merge. This looks like the finding's
  "parents waiting on open children" (inferred; no other path leaves a
  request on a parent). The new copy no longer claims the
  parent is ready, but the silent clear is behaviour, not wording.
