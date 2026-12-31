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
cargo test -p loopflow-storage --lib sqlite::steers::
cargo test -p loopflow-execution --lib ops::review_evidence::
cargo test -p loopflow --test page_tests page_runtime_renders_retained_pages_as_records
cargo test -p loopflow --test served_reads retain
```

And on a landed Work whose page was answered before merge:

```bash
lf work review <ID> --page .lf/scratch/ship-review.html | grep -o '"answers":\[[^]]*\]'
# → "answers":[{"kind":"choice","id":"f2","values":["File Task"]}]
```

## Measured baseline (2026-12-31, real store)

`.lf/scratch/measure.py` against `~/.lf/loopflow.db` (read-only) and `~/.lf/review`:
- 490 compiled retained pages; 328 with stamped `controls` across 172 Works (1,171 controls total).
- 0 of those 1,171 controls have a matching recorded reply prefix in `steers` for their Work; 14 steers across the store carried a page control reply (Nov 28 – Dec 4, on Works without kept pages), because recent decisions arrived as prose comments (`Accepted 1a (…) and 2a (…)`).
- Control kinds on those pages: 1,161 choice, 10 question, 0 multiselect. One page has controls sharing a `reference` (4 controls).
- Task comments since 2026-12-07: 591, of which 211 were written by a Session standing in; all prose.
- Proceeding with this keystone as briefed: exact stamp + matching + read-only rendering is the substrate any future answer source writes into (open tradeoff logged in `.lf/scratch/questions.md` §1).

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
  - Caller audit (verified): all 4 call sites of `retain_from_checkout` (`task/retirement.rs:273`, `task/delivery.rs:931`, `task/delivery.rs:1226`, `workspace.rs:2018`) run outside any open SQLite write transaction. `retain_from_checkout` keeps its signature, reads replies once via `read_work_replies_at(&crate::store::database_path_from_env(), id)` (logging a warning and falling back to `None` on error), and passes `Option<&[String]>` into `retain`.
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

1. **Render & visual check (riskiest first — WebKit CSS/DOM behavior):**
   - `rust/loopflow-definitions/src/builtins/page/runtime.js`: apply `stamp.retained.answers` before disabling controls (choice, multiselect, question with or without static input; no `CSS.escape`; `textContent` only).
   - `rust/loopflow-definitions/src/builtins/page/base.css`: `html.lf-retained button[aria-pressed="true"]:disabled`, `.lf-answer`, and `:has(> p:not(.lf-answer), ...)` fix so `data-label` survives.
   - `rust/loopflow/tests/fixtures/page_retained.mjs`: test answered choice (`data-value` vs text), multiselect, question (both with `<textarea>` and without), unanswered controls, absent vs empty `answers`, and `</script>` text safety. Run `cargo test -p loopflow --test page_tests page_runtime_renders_retained_pages_as_records`.
   - `swift/LoopflowTests/RetainedPageFixture.swift`: add answered choice + answered question to `compiled` and assertions to `readsAsRecord`; run Desktop & iOS retained-page tests and inspect screenshots in Loopflow Dark, Loopflow Light, and Terracotta.
2. **Match & stamp budget:**
   - `rust/loopflow-execution/src/ops/review_evidence.rs`: parse `Stamp.controls` per entry, implement `recorded_answers`, update `retained_marker` + budget fallback (drop `answers` before dropping `retained`), thread `replies: Option<&[String]>` through `retain` and `retain_compiled_page`.
   - Unit tests covering: `Yes` vs `Yes, later` (choice and multiselect), multiselect partial non-option rejection, later reply overriding earlier, label/reference changed (no match), duplicate `reference` ambiguity skipped (choice+choice and choice+question), question followed by `(2) \``, ` [already ran:`, ` <!-- loopflow-`, `\n`, real comment wrapper (`Comment … by …:`), `</script>` escaping in answer values, budget fallback dropping `answers` while keeping `retained.unkept`, and `replies = None` omitting `"answers"`.
3. **Storage read & end-to-end wiring:**
   - `rust/loopflow-storage/src/sqlite/steers.rs`: add `read_work_replies_at(database: &Path, work: &WorkId) -> StoreResult<Vec<String>>` using `open_unmigrated` + savepoint + indexed `UNION ALL` (Task, Wave, Task Sessions, Wave-only Sessions), excluding retracted, superseded revisions, and all 7 Loopflow synthetic prefixes. Unit tests in `sqlite::steers`.
   - `rust/loopflow-execution/src/ops/review_evidence.rs`: wire `read_work_replies_at` into `retain_from_checkout` with warn-and-`None` fallback.
   - `rust/loopflow/tests/served_reads.rs`: update the existing retained-page test to record a steer before merge and assert `"answers":[{"kind":"choice","id":"result","values":["Accept"]}]` in retained HTML.
4. **Docs (drafted in `write-docs`):**
   - Edited `docs/work.md` and `docs/surfaces.md`: documented that retained copies of compiled pages show recorded choice/multiselect/question answers read-only (and budget fallback dropping answers before the read-only marker), while prose comments or terminal-pasted replies leave cards unanswered.

One coherent PR (~350–400 lines including tests).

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
