# Completion refusal reads once, and says what the PR row actually is

Task 20d976. Indivisible change, one PR, about 150 lines including tests. Flow: `desktop`.

## Observations

- `completion_refusal` (`rust/loopflow-execution/src/ops/task.rs:2876`) returns one sentence for every
  unmerged active PR row: `Task {id} cannot complete: its pull request has not merged; merge it or
  abandon the Task`. `TaskPr::blocks_completion` is `phase() != Merged`, so the same sentence covers
  four phases, and it is true for one of them.
- The local store (read-only count of `pull_requests`, `historical=0`, latest per Task) holds every
  phase the sentence gets wrong: 2 Working rows (never published) on started Tasks, and 2 open Tasks
  whose active row is Abandoned (closed without merging). 44 rows are Open. None is Publishing now.
- The sentence carries its own frame (`Task X cannot complete:`), and every reader but one already
  supplies a frame:
  - Desktop and Mobile: `Notice.write` → `"<title> couldn't be completed: " + sentence`.
  - `completion_pending_text`: `"Completion pending: {reason}. Retry: lf task complete X"`.
  - `finished_action`: the reason on the Task's own row.
  - `lf work complete X`: `Error: {sentence}`. This is the one reader with no frame, and the person
    just typed the identifier.
- The old Swift fixtures already imagine a frameless reason (`"The pull request has not merged."`,
  `"its PR #12 is open"`). The `waves.rs:3714` test does too (`"Pull request has not merged"`).
- A leaf with an unmerged PR is refused and its completion is queued; it completes when the merge is
  observed. A parent is refused and nothing is queued.

## Design

The refusal is a reason whose subject is the pull request. It stands alone after `Error:` and reads
once after any frame. It names no Task, so `completion_refusal` drops its `identifier` parameter.

```rust
/// Why this PR row keeps its Task open, with the pull request as the subject.
/// Every reader names the Task itself.
pub fn completion_refusal(pr: Option<&TaskPr>) -> Option<String>
```

One match on `pr.phase()`; `PR #N` comes from `pr.github()`:

| Phase | Sentence |
| --- | --- |
| Working | `No pull request has been published; publish and merge one, or abandon the Task` |
| Publishing | `The pull request is still being published; merge it once it opens, or abandon the Task` |
| Open | `PR #2496 has not merged; merge it or abandon the Task` |
| Abandoned | `PR #2496 was closed without merging; publish again or abandon the Task` |
| Merged | none |

An Abandoned row with no GitHub PR reads `The pull request was closed without merging; …`. No
trailing period: `completion_pending_text` and the CLI add their own punctuation, and stored pending
reasons written before this change have none.

`blocks_completion` stays the predicate everywhere else (`children.rs`, `retirement.rs`,
`task_complete`'s refresh guard). Wording is the only thing that changes; nothing new is refused or
allowed.

What a person sees:

```text
$ lf work complete LOO-12
Error: PR #1979 has not merged; merge it or abandon the Task
```

Desktop Notice, before and after:

```text
Pair a second Mac couldn't be completed: Task Pair a second Mac cannot complete: its pull request has not merged; merge it or abandon the Task
Pair a second Mac couldn't be completed: PR #1979 has not merged; merge it or abandon the Task
```

Desktop and Mobile production Swift does not change. The sentence stays in Rust and travels on the
wire; Swift strips nothing.

## Call sites

- `ops/task.rs`: `completion_refusal`, `task_completion_refusal`, and the `task_complete` call lose
  the label argument.
- `ops/task/snapshot.rs:151`, `lf/commands/waves.rs:2088`: same.
- `swift/LoopflowTests/WorkFixtureTransport.swift:439`: the fixture throws the Open sentence with a
  PR number, so the snapshot shows the real text.
- `docs/work.md:572`, `release/unreleased/protocol-67-completion-preview.md`: the quoted error.

## Constraints

- No wire shape, error code, or `data` changes. `work.complete` still returns `conflict` with no
  `data` for this refusal; `open_children` is still the only reason Desktop branches on.
- The GitHub-unreachable path (`Observation::Degraded` reason) is untouched.
- No migration. Stored pending reasons keep their old text until the request is retried or settles.

## Delete — do not maintain

- The `identifier` parameter of `completion_refusal` and the `Task {identifier} cannot complete:`
  lead. Nothing strips or re-adds it anywhere.
- Test assertions on `cannot complete: its pull request has not merged` (`ops/task/tests.rs:3089`,
  `session_cli_tests.rs:1113`, `work/pr_tests.rs:1061` and `:1349`,
  `work/task_graph_launch_tests.rs:215` and `:3292`) move to the new sentence. The
  `contains("its pull request has not merged")` checks in `WorkDesktopNavigationTests.swift:1043`
  and `:1081` and `OffscreenSnapshotHarnessTests.swift:469` become exact-text checks.

## Slices

1. Rust: phase match, signature, call sites. One table test in `ops/task/tests.rs` builds a row in
   each phase and checks the exact sentence, including an Abandoned row on an open Task; this is the
   test that fails if a phase falls back to the Open wording.
2. Rust integration tests and docs move to the new sentence.
3. Swift fixture and tests: `unmergedParentKeepsSelectionAndShowsTheRefusalWithoutAQuestion` asserts
   the whole Notice text, which is what fails if a frame is doubled again.
4. Screenshots of the `workNoticeParentPr` scene.

## Verify

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib ops::task::tests::completion < /dev/null
uv run python scripts/test.py --list
uv run python scripts/loopflow-dev.py screenshots
```

Expected: the phase table test passes; the `workNoticeParentPr` PNG shows
`<title> couldn't be completed: PR #N has not merged; merge it or abandon the Task` with one frame,
in `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

## Visual Intent

- **Chrome budget.** No chrome is added, folded, or removed. The existing Notice loses about 45
  characters of text.
- **Hierarchy.** Unchanged. The Notice stays a transient event over the canvas; the Work title
  leads it and the reason follows once.
- **Surfaces and themes.** The existing Notice surface from `LoopflowDesign`; no new primitive, no
  color change.
- **Visual verification.** Inspect the `workNoticeParentPr` PNG in the three themes and check that
  the shorter text fits without truncating the reason at the default window width.

## Not in this change

- A queued leaf completion still posts a `couldn't be completed` Notice although the Task will
  complete when its PR merges. See `.lf/scratch/questions.md`.
- Mobile shows the same sentence through the same `Notice.write`; no Simulator capture is planned
  because no Mobile view or fixture changes.

Placement: stays under LOO-1270, where the Task already sits.
