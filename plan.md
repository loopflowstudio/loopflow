# Preserve recorded answers on retained Review pages

Task `1c4698`. Follow-up to `d4dd19` (PR `#2517`, `c58930fec3`).

## Outcome & demo

Retained copies of compiled Review pages show answers that were sent from the page's own controls, read-only. A decision written as a prose comment (how every card on this Machine has been decided since 2026-12-07, including the `d4dd19` card that filed this Task) leaves its card unanswered; giving that path the page's reply form is a separate outcome (`## Deferred findings` 1).
- A `choice` or `multiselect` renders its picked button(s) filled with the page accent (`aria-pressed="true"`) and unpicked options muted, all disabled.
- A `question` renders its recorded answer as plain body text (`<p class="lf-answer">`) in place of its input box, keeping its label visible.
- Any control with no recorded answer renders as it does today: visible, disabled, nothing pressed.

**Demo (interactive):** On a Task with a compiled Review page containing a `data-choice` (`id="f2"`, option `File Task`): open it via `lf page show .lf/scratch/ship-review.html` (or Desktop Review), pick **File Task**, send, and land the Task. Open the landed Work's page in Desktop **Companion → Review**: **File Task** is accent-filled, siblings are muted, nothing is clickable.

**Headless acceptance check:**

```bash
cargo test -p loopflow-storage --lib sqlite::steers::tests::work_replies
cargo test -p loopflow-execution --lib ops::review_evidence::
cargo test -p loopflow --test integration page_tests::page_runtime_renders_retained_pages_as_records
cargo test -p loopflow --test served_reads retain
```

And on a landed Work whose page was answered before merge:

```bash
lf work review <ID> --page .lf/scratch/ship-review.html | grep -o '"answers":\[[^]]*\]'
# → "answers":[{"kind":"choice","id":"f2","values":["File Task"]}]
```

Implementation checks found that `page_tests` is a module of the `integration` target. The corrected command above runs only that test. The store query uses the existing `LATEST` and `SHARED_SOURCE` predicates and SQLite's multi-index OR across Task, Wave and Session, with UNION ALL for Session ownership. `EXPLAIN QUERY PLAN` on the Machine database confirms indexed searches throughout. The reader uses `default_db_path()`, which is what `database_path_from_env()` returns.

## Measured baseline (2026-12-31, real store)

`.lf/scratch/measure.py` against `~/.lf/loopflow.db` (read-only) and `~/.lf/review`:
- 490 compiled retained pages; 328 with stamped `controls` across 172 Works (1,171 controls total).
- 0 of those 1,171 controls have a matching recorded reply prefix in `steers` for their Work; 14 steers across the store carried a page control reply (Nov 28 – Dec 4, on Works without kept pages), because recent decisions arrived as prose comments (`Accepted 1a (…) and 2a (…)`).
- Control kinds on those pages: 1,161 choice, 10 question, 0 multiselect. One page has controls sharing a `reference` (4 controls).
- Task comments since 2026-12-07: 591, of which 211 were written by a Session standing in; all prose.
- Proceeding with this keystone as briefed: exact stamp + matching + read-only rendering is the substrate any future answer source writes into (open tradeoff logged in `.lf/scratch/questions.md` §1).

Remeasured during implementation with the production SQL and full matching rules in `.lf/scratch/measure.py`. 493 compiled retained pages, 330 with 1,181 controls across 173 Works, zero matches. The positive demonstration uses a real browser queue preview in the merge fixture.

## Noun inventory

| Noun | Disposition | Notes |
|---|---|---|
| `#lf-page` `retained.answers` | **survives** | Array of `{kind, id, values}` inside the existing `retained` stamp object. Carries matched answers inside the retained HTML with no side file, migration, or wire DTO. |
| `Answer` (`review_evidence.rs`) | **survives** | One uniform struct `{kind, id, values}` for `choice`, `multiselect`, and `question`, mirroring Swift `ReviewPage.Control.selected(in:) -> [String]`. `values` holds button `value` strings (matched against `buttonValue(btn)`), not `reply` strings. |
| `Control` / `ControlOption` (`review_evidence.rs`) | **survives** | Minimal deserialization projection of `#lf-page`'s existing `controls[]` (`kind`, `id`, `reference`, `options[].{value, reply}`), parsed per entry like `StampedImage` so an unknown/future control entry never aborts page retention. |
| `read_work_replies_at` (`loopflow-storage`) | **survives** | Unmigrated read-only savepoint query modeled on `workspaces::read_workspaces_at`, returning oldest-first latest-revision unretracted reply texts for a Work and its Sessions. |
| `.lf-answer` (`base.css`, `runtime.js`) | **survives** | Body-text paragraph replacing a retained question's `textarea`/`input` (or appended when no static input exists) so long answers wrap without clipped scrollbars in WebKit. |
| Separate answer store / `steers` build-id column / live-page answer state | **collapsed** | Not added. `steers` is already the canonical recorded reply log; `#lf-page` `controls[].reference` already carries the exact reply prefix. |

No migration-only pieces.

## Source of truth & affected surfaces

- **Canonical reply record:** `steers` table in `~/.lf/loopflow.db` (read at retention time via `read_work_replies_at`).
  - Scope: direct Task steers (`task_id = ?1`), direct Wave steers (`wave_id = ?1`), Task Session steers (`agent_sessions.task_id = ?1`), and Wave-only Session steers (`agent_sessions.wave_id = ?1 AND +agent_sessions.task_id IS NULL` — `+` forces `agent_sessions_wave`, verified via `EXPLAIN QUERY PLAN` against `~/.lf/loopflow.db`, zero full scans).
  - Filters: `retracted_at IS NULL`; latest revision per `source` (`NOT EXISTS (SELECT 1 FROM steers newer WHERE newer.source = c.source AND newer.seq > c.seq)`); exclude all 7 Loopflow-generated `source` prefixes (`update:`, `notice:`, `breakpoint:`, `task-definition:`, `ownership:`, `checkpoint:`, `ci-fix:`). Ordered by `seq ASC` (oldest first).
  - Schema guard: return `Ok(Vec::new())` if the database file does not exist or `steers`/`agent_sessions` tables are absent (matching `read_workspaces_at`).
- **Canonical control contract:** `#lf-page` stamp emitted by `rust/loopflow/src/lf/commands/page/controls.rs` (`controls[].{kind, id, reference, options[].{value, reply}}`).
  - Browser loopback (`runtime.js`: `formatReplyMessage`), Desktop/Mobile Chat (`ReviewComments.swift`: `ReviewComment.message` + `ChatDraft.join`), and Task comments (`task_comments.rs` / `comment.rs`: `Comment <id> by <who>:\n\n<body>\n<!-- loopflow-steer:... -->`) all emit `reference` preceded by start-of-string or whitespace.
  - Note: in Desktop Chat (`SessionChatModel.swift:881`, `ChatDraft.swift:24`), typed prose precedes `\n\n` + `ReviewComment.message(...)`, so typed prose does not trail a question answer on the same line.
- **Retention & stamp writer:** `rust/loopflow-execution/src/ops/review_evidence.rs`.
  - Caller audit (verified): all 4 call sites of `retain_from_checkout` (`task/retirement.rs:273`, `task/delivery.rs:931`, `task/delivery.rs:1226`, `workspace.rs:2018`) run outside any open SQLite write transaction. `retain_from_checkout` keeps its signature, reads replies once via `read_work_replies_at(&crate::store::default_db_path(), id)` (logging a warning and falling back to `None` on error), and passes `Option<&[String]>` into `retain`.
  - Retention re-reads the checkout HTML on every call (merge, retirement, prune), so later calls naturally pick up later replies and remain idempotent.
- **Matching rules (`recorded_answers(controls, replies)`):**
  - Duplicate `reference` on the same page: if two or more controls share the same `reference` (regardless of kind or options), skip all of them so a choice reply cannot be misattributed to a sibling choice or a same-labeled question.
  - Per remaining control: scan `replies` newest-first; within each reply, scan occurrences of `reference` last-first where the character before `reference` is start-of-string or whitespace; take the first occurrence that parses:
    - `choice` and `multiselect` share one option-list matcher: repeat matching the longest non-empty `option.reply` followed by `", "`, whitespace, or end-of-string; after `", "`, require another valid option match (if none matches, reject this occurrence rather than returning a partial answer); deduplicate preserving order; store matched `option.value`s. A `choice` accepts the occurrence only when the list holds exactly one option.
    - `question`: take remainder up to the earliest of `\n`, `\r`, ` (<digits>) \`` (next queued item), ` [already ran:`, ` <!-- loopflow-`, or end-of-string; trim; non-empty required; store `vec![answer]`.
- **Absent / error states:**
  - `retained.answers` present and `[]`: replies were read and none matched any control.
  - `retained.answers` absent: replies could not be read, answers did not fit the page size budget, or the page was kept before this change.
  - `retained.answers` present but not rendered: the page was built by an older `lf` (its embedded runtime predates this change) and kept by a newer one. Each kept page reads its own stamp with its own runtime, so the shape can change for later pages without touching old ones.
  - Runtime renders both identically (unanswered controls stay visible and disabled, nothing pressed, no "no answer recorded" filler copy).
- **Affected surfaces:**
  - `rust/loopflow-definitions/src/builtins/page/runtime.js` + `base.css`: embedded in newly compiled pages, consumed by Desktop (`WorkReviewView`), Mobile (`MobileReviewPage`), and browsers (`lf work review --page`).
  - No wire DTO changes, no Swift view/model changes, no migrations.
  - Docs: `docs/work.md` and `docs/surfaces.md`.

## Boundaries & security

- **Budget & fallback:** Reserve worst-case `retained` marker (longest unkept capture reason per capture + actual serialized `answers`, `<` escaped as `\u003c`) before inlining captures. If `html.len() + reserve > limit` and `answers.is_some()`, warn and retry without `answers`; if that still exceeds `limit`, warn and leave the HTML unchanged (existing behavior). A failed reply read or budget overflow never drops or delays page retention.
- **DOM & script safety:**
  - In `retained_marker`, escape `<` as `\u003c` across both `unkept` and `answers` so user-typed `</script>` cannot break out of `#lf-page`.
  - In `runtime.js` retained branch, validate `answer.kind` against `"choice" | "multiselect" | "question"` and match controls by iterating `mainEl.querySelectorAll("[data-" + kind + "]")` and comparing `getAttribute("data-" + kind) === answer.id` (no `CSS.escape` dependency, zero selector injection). Set question answer text via `textContent` (`el("p", { cls: "lf-answer", text })`), never `innerHTML`.
  - `base.css`: update line 550's `:not(:has(> p, ...))::before` to `:not(:has(> p:not(.lf-answer), ...))::before` so replacing a `<textarea>` with `<p class="lf-answer">` does not hide a `data-label`-only question's heading. Handle `[data-question]` blocks that have no static `<textarea>`/`<input>` by appending `<p class="lf-answer">`.
- **Latency:** Single indexed read-only SQLite savepoint per `retain_from_checkout` call, run once per checkout (not per page).
- **Security review:** Not required (`lf security-review` not needed): no auth, secrets, network, or outbound data changes; untrusted steer text stays JSON-escaped with `<` → `\u003c` and rendered via `textContent`.

## Visual Intent

No Swift view changes; the retained page renders inside the existing Desktop and Mobile `WKWebView` Review hosts, so screenshots are still the visual check.

- **Chrome budget:** None added or removed. No header, badge, or caption for answers.
- **Hierarchy:** In a one-second squint, the picked button is the only filled control in its group; unpicked options recede as today. A question's answer reads as body text under its label, not as an input field.
- **Surfaces and themes:** Existing page tokens only (`--lf-accent`, `--lf-accent-text`, `--lf-surface-muted`, `--lf-text`). Add `html.lf-retained button[aria-pressed="true"]:disabled` with accent fill/border/text (outranking `html.lf-retained :is(button, textarea, input):disabled`) and `.lf-answer` (`margin: 6px 0 0;`; every emitter collapses an answer to one line before sending, so no `pre-wrap`). No green, no new color, no check glyph.
- **Visual verification:** Extend `swift/LoopflowTests/RetainedPageFixture.swift` (`compiled` and `readsAsRecord`) with an answered choice (`Keep` pressed, `Revise` unpicked) and an answered `data-label`-only question (verifying both `.lf-answer` and preserved label); re-render Desktop (`uv run python scripts/loopflow-dev.py screenshots`) and iOS retained page captures and inspect PNGs in `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

## What goes

- **Deleted:** Nothing retired.
- **Excluded (do not add):** No second answer store, no migration, no `build_id` column on `steers`, no prose/fuzzy answer parsing, no live-page answer rendering.

## Passes

- `dcd86ffdb7` rendered all three kinds, passed the runtime check and both WebKit hosts. Inspected six Desktop and three iOS PNGs under `.lf/scratch/screenshots/`. Terracotta uses the page's dark palette inside host chrome.
- `6ad47eec73` matched and stamped replies, passed 11 Review evidence tests and the additional malformed-entry check. The browser Preview → Task comment → merge → prune → `lf work review --page` test passed with all three answers.
- `4ced49842f` read Work replies in one indexed snapshot. The focused storage test passed for direct and Session scope, supersession, retraction and all seven excluded sources.
- `6ee9ebe687` documented recorded replies and prose decisions in `docs/work.md` and `docs/surfaces.md`. Reread against the implementation.

## Review targets

Built concept review at `a3231dc279` (`.lf/scratch/concept-review.html`): all four targets met, none open.

1. Real emitter round-trip: met. `work_review_retains_review_pages_and_fetches_remote_pr_body` takes the runtime's dock Preview text, stores it as a Task comment, and reads all three answers from the kept page.
2. Store-shaped fixtures and matching measurement: met. `.lf/scratch/measure.py` runs the production SQL and rules (496 pages, 1,187 controls, 0 matched).
3. No matching reply changes only `"answers":[]`: met in `answer_stamp_is_script_safe_and_optional_within_the_budget`.
4. Docs state the scope: met in `docs/work.md` and `docs/surfaces.md`.

## Deferred findings` 1).
- A `choice` or `multiselect` renders its picked button(s) filled with the page accent (`aria-pressed="true"`) and unpicked options muted, all disabled.
- A `question` renders its recorded answer as plain body text (`<p class="lf-answer">`) in place of its input box, keeping its label visible.
- Any control with no recorded answer renders as it does today: visible, disabled, nothing pressed.

**Demo (interactive):** On a Task with a compiled Review page containing a `data-choice` (`id="f2"`, option `File Task`): open it via `lf page show .lf/scratch/ship-review.html` (or Desktop Review), pick **File Task**, send, and land the Task. Open the landed Work's page in Desktop **Companion → Review**: **File Task** is accent-filled, siblings are muted, nothing is clickable.

**Headless acceptance check:**

```bash
cargo test -p loopflow-storage --lib sqlite::steers::tests::work_replies
cargo test -p loopflow-execution --lib ops::review_evidence::
cargo test -p loopflow --test integration page_tests::page_runtime_renders_retained_pages_as_records
cargo test -p loopflow --test served_reads retain
```

And on a landed Work whose page was answered before merge:

```bash
lf work review <ID> --page .lf/scratch/ship-review.html | grep -o '"answers":\[[^]]*\]'
# → "answers":[{"kind":"choice","id":"f2","values":["File Task"]}]
```

Implementation checks found that `page_tests` is a module of the `integration` target. The corrected command above runs only that test. The store query uses the existing `LATEST` and `SHARED_SOURCE` predicates and SQLite's multi-index OR across Task, Wave and Session, with UNION ALL for Session ownership. `EXPLAIN QUERY PLAN` on the Machine database confirms indexed searches throughout. The reader uses `default_db_path()`, which is what `database_path_from_env()` returns.

## Measured baseline (2026-12-31, real store)

`.lf/scratch/measure.py` against `~/.lf/loopflow.db` (read-only) and `~/.lf/review`:
- 490 compiled retained pages; 328 with stamped `controls` across 172 Works (1,171 controls total).
- 0 of those 1,171 controls have a matching recorded reply prefix in `steers` for their Work; 14 steers across the store carried a page control reply (Nov 28 – Dec 4, on Works without kept pages), because recent decisions arrived as prose comments (`Accepted 1a (…) and 2a (…)`).
- Control kinds on those pages: 1,161 choice, 10 question, 0 multiselect. One page has controls sharing a `reference` (4 controls).
- Task comments since 2026-12-07: 591, of which 211 were written by a Session standing in; all prose.
- Proceeding with this keystone as briefed: exact stamp + matching + read-only rendering is the substrate any future answer source writes into (open tradeoff logged in `.lf/scratch/questions.md` §1).

Remeasured during implementation with the production SQL and full matching rules in `.lf/scratch/measure.py`. 493 compiled retained pages, 330 with 1,181 controls across 173 Works, zero matches. The positive demonstration uses a real browser queue preview in the merge fixture.

## Noun inventory

| Noun | Disposition | Notes |
|---|---|---|
| `#lf-page` `retained.answers` | **survives** | Array of `{kind, id, values}` inside the existing `retained` stamp object. Carries matched answers inside the retained HTML with no side file, migration, or wire DTO. |
| `Answer` (`review_evidence.rs`) | **survives** | One uniform struct `{kind, id, values}` for `choice`, `multiselect`, and `question`, mirroring Swift `ReviewPage.Control.selected(in:) -> [String]`. `values` holds button `value` strings (matched against `buttonValue(btn)`), not `reply` strings. |
| `Control` / `ControlOption` (`review_evidence.rs`) | **survives** | Minimal deserialization projection of `#lf-page`'s existing `controls[]` (`kind`, `id`, `reference`, `options[].{value, reply}`), parsed per entry like `StampedImage` so an unknown/future control entry never aborts page retention. |
| `read_work_replies_at` (`loopflow-storage`) | **survives** | Unmigrated read-only savepoint query modeled on `workspaces::read_workspaces_at`, returning oldest-first latest-revision unretracted reply texts for a Work and its Sessions. |
| `.lf-answer` (`base.css`, `runtime.js`) | **survives** | Body-text paragraph replacing a retained question's `textarea`/`input` (or appended when no static input exists) so long answers wrap without clipped scrollbars in WebKit. |
| Separate answer store / `steers` build-id column / live-page answer state | **collapsed** | Not added. `steers` is already the canonical recorded reply log; `#lf-page` `controls[].reference` already carries the exact reply prefix. |

No migration-only pieces.

## Source of truth & affected surfaces

- **Canonical reply record:** `steers` table in `~/.lf/loopflow.db` (read at retention time via `read_work_replies_at`).
  - Scope: direct Task steers (`task_id = ?1`), direct Wave steers (`wave_id = ?1`), Task Session steers (`agent_sessions.task_id = ?1`), and Wave-only Session steers (`agent_sessions.wave_id = ?1 AND +agent_sessions.task_id IS NULL` — `+` forces `agent_sessions_wave`, verified via `EXPLAIN QUERY PLAN` against `~/.lf/loopflow.db`, zero full scans).
  - Filters: `retracted_at IS NULL`; latest revision per `source` (`NOT EXISTS (SELECT 1 FROM steers newer WHERE newer.source = c.source AND newer.seq > c.seq)`); exclude all 7 Loopflow-generated `source` prefixes (`update:`, `notice:`, `breakpoint:`, `task-definition:`, `ownership:`, `checkpoint:`, `ci-fix:`). Ordered by `seq ASC` (oldest first).
  - Schema guard: return `Ok(Vec::new())` if the database file does not exist or `steers`/`agent_sessions` tables are absent (matching `read_workspaces_at`).
- **Canonical control contract:** `#lf-page` stamp emitted by `rust/loopflow/src/lf/commands/page/controls.rs` (`controls[].{kind, id, reference, options[].{value, reply}}`).
  - Browser loopback (`runtime.js`: `formatReplyMessage`), Desktop/Mobile Chat (`ReviewComments.swift`: `ReviewComment.message` + `ChatDraft.join`), and Task comments (`task_comments.rs` / `comment.rs`: `Comment <id> by <who>:\n\n<body>\n<!-- loopflow-steer:... -->`) all emit `reference` preceded by start-of-string or whitespace.
  - Note: in Desktop Chat (`SessionChatModel.swift:881`, `ChatDraft.swift:24`), typed prose precedes `\n\n` + `ReviewComment.message(...)`, so typed prose does not trail a question answer on the same line.
- **Retention & stamp writer:** `rust/loopflow-execution/src/ops/review_evidence.rs`.
  - Caller audit (verified): all 4 call sites of `retain_from_checkout` (`task/retirement.rs:273`, `task/delivery.rs:931`, `task/delivery.rs:1226`, `workspace.rs:2018`) run outside any open SQLite write transaction. `retain_from_checkout` keeps its signature, reads replies once via `read_work_replies_at(&crate::store::default_db_path(), id)` (logging a warning and falling back to `None` on error), and passes `Option<&[String]>` into `retain`.
  - Retention re-reads the checkout HTML on every call (merge, retirement, prune), so later calls naturally pick up later replies and remain idempotent.
- **Matching rules (`recorded_answers(controls, replies)`):**
  - Duplicate `reference` on the same page: if two or more controls share the same `reference` (regardless of kind or options), skip all of them so a choice reply cannot be misattributed to a sibling choice or a same-labeled question.
  - Per remaining control: scan `replies` newest-first; within each reply, scan occurrences of `reference` last-first where the character before `reference` is start-of-string or whitespace; take the first occurrence that parses:
    - `choice` and `multiselect` share one option-list matcher: repeat matching the longest non-empty `option.reply` followed by `", "`, whitespace, or end-of-string; after `", "`, require another valid option match (if none matches, reject this occurrence rather than returning a partial answer); deduplicate preserving order; store matched `option.value`s. A `choice` accepts the occurrence only when the list holds exactly one option.
    - `question`: take remainder up to the earliest of `\n`, `\r`, ` (<digits>) \`` (next queued item), ` [already ran:`, ` <!-- loopflow-`, or end-of-string; trim; non-empty required; store `vec![answer]`.
- **Absent / error states:**
  - `retained.answers` present and `[]`: replies were read and none matched any control.
  - `retained.answers` absent: replies could not be read, answers did not fit the page size budget, or the page was kept before this change.
  - `retained.answers` present but not rendered: the page was built by an older `lf` (its embedded runtime predates this change) and kept by a newer one. Each kept page reads its own stamp with its own runtime, so the shape can change for later pages without touching old ones.
  - Runtime renders both identically (unanswered controls stay visible and disabled, nothing pressed, no "no answer recorded" filler copy).
- **Affected surfaces:**
  - `rust/loopflow-definitions/src/builtins/page/runtime.js` + `base.css`: embedded in newly compiled pages, consumed by Desktop (`WorkReviewView`), Mobile (`MobileReviewPage`), and browsers (`lf work review --page`).
  - No wire DTO changes, no Swift view/model changes, no migrations.
  - Docs: `docs/work.md` and `docs/surfaces.md`.

## Boundaries & security

- **Budget & fallback:** Reserve worst-case `retained` marker (longest unkept capture reason per capture + actual serialized `answers`, `<` escaped as `\u003c`) before inlining captures. If `html.len() + reserve > limit` and `answers.is_some()`, warn and retry without `answers`; if that still exceeds `limit`, warn and leave the HTML unchanged (existing behavior). A failed reply read or budget overflow never drops or delays page retention.
- **DOM & script safety:**
  - In `retained_marker`, escape `<` as `\u003c` across both `unkept` and `answers` so user-typed `</script>` cannot break out of `#lf-page`.
  - In `runtime.js` retained branch, validate `answer.kind` against `"choice" | "multiselect" | "question"` and match controls by iterating `mainEl.querySelectorAll("[data-" + kind + "]")` and comparing `getAttribute("data-" + kind) === answer.id` (no `CSS.escape` dependency, zero selector injection). Set question answer text via `textContent` (`el("p", { cls: "lf-answer", text })`), never `innerHTML`.
  - `base.css`: update line 550's `:not(:has(> p, ...))::before` to `:not(:has(> p:not(.lf-answer), ...))::before` so replacing a `<textarea>` with `<p class="lf-answer">` does not hide a `data-label`-only question's heading. Handle `[data-question]` blocks that have no static `<textarea>`/`<input>` by appending `<p class="lf-answer">`.
- **Latency:** Single indexed read-only SQLite savepoint per `retain_from_checkout` call, run once per checkout (not per page).
- **Security review:** Not required (`lf security-review` not needed): no auth, secrets, network, or outbound data changes; untrusted steer text stays JSON-escaped with `<` → `\u003c` and rendered via `textContent`.

## Visual Intent

No Swift view changes; the retained page renders inside the existing Desktop and Mobile `WKWebView` Review hosts, so screenshots are still the visual check.

- **Chrome budget:** None added or removed. No header, badge, or caption for answers.
- **Hierarchy:** In a one-second squint, the picked button is the only filled control in its group; unpicked options recede as today. A question's answer reads as body text under its label, not as an input field.
- **Surfaces and themes:** Existing page tokens only (`--lf-accent`, `--lf-accent-text`, `--lf-surface-muted`, `--lf-text`). Add `html.lf-retained button[aria-pressed="true"]:disabled` with accent fill/border/text (outranking `html.lf-retained :is(button, textarea, input):disabled`) and `.lf-answer` (`margin: 6px 0 0;`; every emitter collapses an answer to one line before sending, so no `pre-wrap`). No green, no new color, no check glyph.
- **Visual verification:** Extend `swift/LoopflowTests/RetainedPageFixture.swift` (`compiled` and `readsAsRecord`) with an answered choice (`Keep` pressed, `Revise` unpicked) and an answered `data-label`-only question (verifying both `.lf-answer` and preserved label); re-render Desktop (`uv run python scripts/loopflow-dev.py screenshots`) and iOS retained page captures and inspect PNGs in `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

## What goes

- **Deleted:** Nothing retired.
- **Excluded (do not add):** No second answer store, no migration, no `build_id` column on `steers`, no prose/fuzzy answer parsing, no live-page answer rendering.

## Passes

- `dcd86ffdb7` rendered all three kinds, passed the runtime check and both WebKit hosts. Inspected six Desktop and three iOS PNGs under `.lf/scratch/screenshots/`. Terracotta uses the page's dark palette inside host chrome.
- `6ad47eec73` matched and stamped replies, passed 11 Review evidence tests and the additional malformed-entry check. The browser Preview → Task comment → merge → prune → `lf work review --page` test passed with all three answers.
- `4ced49842f` read Work replies in one indexed snapshot. The focused storage test passed for direct and Session scope, supersession, retraction and all seven excluded sources.
- `6ee9ebe687` documented recorded replies and prose decisions in `docs/work.md` and `docs/surfaces.md`. Reread against the implementation.

## Review targets

Set by the plan-stage concept review (`.lf/scratch/concept-review.html`); the built review checks each.

1. A reply produced by the real emitter round-trips: drive `formatReplyMessage` in `page_retained.mjs` (or the fixture beside it) to produce the reply text for an answered choice, multiselect, and question, wrap it as a Task comment, and assert `recorded_answers` returns the same `{kind, id, values}` the page state held. Not a hand-typed string alone.
2. The matcher's unit fixtures include the store's real reply shape (`Comment <id> by <who>:` wrapper, a numbered multi-item line, labels containing `: `), and `.lf/scratch/measure.py` is updated to report its matched count under the same rules.
3. A kept page with no matching reply differs from today's output only by `"answers":[]`.
4. `docs/work.md` and `docs/surfaces.md` say plainly that only answers sent from the page's controls are kept and that a decision written as a comment leaves the card unanswered.

## Deferred findings

For `ship-review`. None blocks this Task.

1. **A stand-in's decision never reaches the kept page (separate outcome, recommend filing).** Give the headless answer path the page's reply form: list each open control's reply line where a checkpoint is answered, or a command that sends it, plus a skill line telling stand-ins to use it. Cost: one small Task. Until then this Task's effect shows only on pages answered by clicking.
2. **Duplicate `reference` belongs in `lf page build` (separate outcome).** The reply is as ambiguous to the receiving Session as to the keeper; fail the build naming both elements. One kept page (4 controls) would have failed. The retention skip stays for pages already built.
3. **Question answers serve 10 of 1,171 controls (note).** They bring the terminator grammar, DOM replacement, `:has()` fix, and most of the budget fallback. Kept because the brief names them; the alternative is choices and multiselects first.
4. **A kept answer does not say who gave it (note).** Revisit once finding 1 makes stand-in answers common; the steer row keeps author and time.
5. **No time window (note).** A re-asked identical label shows the earlier answer; no real case found in the store.
6. **A missing store reads as `"answers":[]`, not as unknown (note).** `read_work_replies_at` returns an empty list when the database file or tables are absent, copying `read_workspaces_at`. Nothing renders the difference and a Machine keeping pages always has its store. Fix would be an error for the absent file plus the unit tests that keep pages in a bare temporary home.
7. **A reply sent to a Session the Work does not own is not found (note, no real case traced).** Deliberate: a reply is never borrowed across Tasks. Recheck if finding 1 routes stand-in answers through a parent Session.
