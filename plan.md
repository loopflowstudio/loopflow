# Report retained checkout and PR on `work.abandon`

Task `723ceb` (follow-up from `261ec0` / PR #2512 ship-review d1). One indivisible PR: wire result, protocol revision 73, Swift mirror, Desktop and Mobile Notices, tests, release note, and docs ship together.

## Outcome & demo

When `work.abandon` commits cancellation on a Machine whose checkout, branch, or PR cleanup cannot finish (dirty checkout, live Run/Session, unreadable PR, moved branch), Desktop and Mobile surface a single neutral transient Notice instead of staying silent:

- **One Work (Desktop & Mobile):** `<name> is canceled, but cleanup didn’t finish. Its checkout, branch or PR may remain.`
- **Desktop batch (`n > 1` retained):** `Canceled, but cleanup didn’t finish for <n> Work. Checkouts, branches or PRs may remain.`
- **Clean abandon (`cleaned: true`):** stays silent, matching current behavior.

### Concrete headless acceptance check

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test integration dto_fixtures::abandon_outcome_requires_label_and_cleaned < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib server::schema:: < /dev/null
swift test --disable-sandbox --package-path swift --filter 'DTOFixtureTests|ServerProtocolTests|WorkScopesTests|WorkDesktopNavigationTests|LiveWorkTransportTests'
uv run python scripts/check_repo_rules.py
```

Plus iOS test target (`WorkFeedTests`) and visual verification via `uv run python scripts/loopflow-dev.py screenshots` (Desktop) and Simulator capture (`WorkFeedTests`, Mobile) across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

### Live walkthrough (rental or container Machine)

Start a Task, leave an uncommitted file in its checkout, select it in the Desktop sidebar, choose **Abandon…**, confirm: the row leaves the open list and the Notice reads `<name> is canceled, but cleanup didn’t finish. Its checkout, branch or PR may remain.` Repeat on Mobile from `··· → Abandon Work…`. Abandon a clean Task: no Notice.

## Passes

Built all three passes in `a8ac75d6a1` with docs and release note in `ca9e498add`. Immediate cleanup and the sweep share the retirement result under lock, avoiding a second read. Focused Rust, Swift, Simulator and repo checks passed, including live dirty checkout cancellation on Desktop. Inspected all six PNGs in `.lf/scratch/{desktop-abandon,ios-abandon}`. Mobile used HeldServer. Full suites belong to CI.

## Deferred findings

From concept-review (built review at `2be9882279`, 2026-12-31; page `.lf/scratch/concept-review.html`). Outcome holds; none blocks this Task.

- **d1 — Pending cleanup of ended Work is invisible once the Notice fades (separate outcome, medium).** `task_retirements.reason` and `failures` are written by the sweep and read only by tests. Live store on this Machine: 228 abandoned Tasks had a checkout, 192 failed the sweep at least once before retiring; of 65 abandoned 2–8 weeks ago, 40 failed more than six times (hours to days; one reached 296 over fifteen days). Limits: `reason` is cleared on retirement so blockers are unrecoverable, and `failures` counts sweep passes, not the first attempt. Shape: a served read or a field on the Workspace row in `machine.state`, plus one place in Desktop.
- **d2 — The Notice cannot say whether to wait or act (separate outcome, small after d1).** Challenges the "no reason" exclusion: a running Session clears itself, a dirty checkout needs `lf abandon --force`, an unreadable PR needs `gh`. A typed cause on the retirement would serve CLI, sweep and apps.
- **d3 — CLI wording (separate outcome, tiny).** `checkout and branches retained` omits the PR and asserts all survive; `PRs and branches removed` prints for unstarted Work. Excluded from this Task by the plan.
- **d4 — Retained children (separate outcome, small).** `settle_children` logs `finish_abandon` failures to the journal only; d1 would cover it without widening the receipt.
- **Note.** `finish_abandon` also fails when only `close_conversations` fails; "may remain" covers it.
- **d5 — Retained sentence lives in Swift; CLI words it separately (separate outcome, small; fold into d3).** Challenges the style-guide rule that state sentences shared by CLI and Desktop travel on the wire. Desktop's batch count needs the predicate either way, so a wire sentence now adds a source. Move the single-Work sentence to Rust when d3 rewrites the CLI line.
- **d6 — Note.** In a mixed Desktop batch the retained Notice replaces the failure Notice (`questions.md` #6). No real case seen.
