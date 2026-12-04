# LOO-1197: Stop Linear sync from timing out on 5-second refreshes or reporting false conflicts on task edits

## Findings from live logs, store, and code

Both failures trace to concrete defects observed directly in `~/.lf/logs/lf.log*`, `~/.lf/logs/linear-requests.jsonl`, and `~/.lf/loopflow.db`:

1. **False conflicts on ordinary `lf task update` (100% of recent cases: 56/56 sent-then-retired `task_description` rows in `~/.lf/loopflow.db`, plus 156 older migrated rows):**
   - `drain.rs:523` marks an action `phase = 'sent'` before calling `tracker.send(...)`.
   - `linear/actions.rs::task_field` (`194-198` → `accepted` `503-518`), `linear/actions.rs::project_field` (`212-223`), and sibling `asana/actions.rs::task_field` (`222-225` → `accepted` `300-307`) receive a positive `success: true` mutation response and **immediately call `ingest_task` / `accept_project` while the action is still `phase = 'sent'`**, *before* returning `Sent::Acknowledged` to `drain.rs`.
   - Linear's Prosemirror backend re-serializes Markdown descriptions on save (strips trailing newlines, rewrites `- ` to `* `, escapes `\[` and `\~`, wraps link URLs in `<...>`, autolinks bare URLs/domains like `chess.com` → `[chess.com](http://chess.com)`, converts 4-space code blocks to fences, moves `**` across inline code spans, adjusts blank lines). Asana's `html_notes` ↔ Markdown round-trip (`asana/rich_text.rs`) normalizes `h3+` → `h2`, bullets, trailing newlines, and fence languages similarly.
   - Inside `ingest_task` / `accept_project`, `tracker_actions::reconcile_in` (`sqlite/tracker_actions.rs:803-865`) treats the mutation's own response as an unsolicited readback after a lost reply, runs `planning::rules::decide` → `same(remote, &value)` (`a == b`), sees the Markdown normalization diff, and retires the action as `"the tracker kept a different value"` (rendered as `conflicted · lost` before PR #2076 `fbe3d74cba`, now `description · retired · the tracker kept a different value`).
   - When `accepted()` then returns `Sent::Acknowledged`, `drain.rs:538` calls `resolve_tracker_action(..., Confirmed)`, which updates 0 rows (`WHERE phase IN ('queued','sent')`) because `reconcile_in` already retired it.
   - Secondary path: if an edit's HTTP reply *is* genuinely lost (or a concurrent `TeamChanges` / `refresh_wave` arrives before `send` returns), `rules::same` still compares Markdown fields with exact byte equality and falsely retires an edit that actually landed. Similarly, `tracker_actions::attach_in` (`sqlite/tracker_actions.rs:908-928`) sets queued follow-up baselines from raw `create.value_json` instead of the tracker's accepted `tracker_items` values.

2. **Recurring 5-second Linear refresh timeouts (258 logged `wave.sync` failures in `lf.log*`; `duration_ms` p50 = 8,400 ms, p90 = 13,804 ms, max = 30,525 ms):**
   - `ops/linear.rs:491` uses a single `LINEAR_REFRESH_TIMEOUT = 5s` for three unrelated operations: OAuth token resolution (`planning_token`), full Wave inventory refresh (`refresh_wave`), and single-Task detail refresh (`inspect_task_planning_async`).
   - `LIST_ITEMS_PAGE_SIZE = 50` (`linear/mod.rs:200`) forces large Linear Projects into long sequential pagination chains: `runtime` (381–502 issues) requires 8–11 sequential `ListProjectIssues` calls plus `ProjectOwnership`. In `linear-requests.jsonl` (15,319 `ListProjectIssues` calls: p50 = 223 ms, p90 = 464 ms, p99 = 1,362 ms, max = 4,823 ms, complexity = 307/page), 9+ sequential calls routinely take 2.5–5.5 s on network alone.
   - `LinearClient::new` (`linear/mod.rs:473`) and `AsanaClient::with_base_url` (`asana/mod.rs:138`) construct a fresh `reqwest::Client::new()` on every call — no connection/TLS pooling and no per-request HTTP timeout.
   - `inspect_task_planning_async` (`ops/linear.rs:753-785`) fetches `issue_ownership` twice sequentially even when the cached `existing.project_id` already identifies the Wave lock.
   - `ops/tracker_events.rs:378` (`check_repository_bounded`) wraps paginated `TeamChanges` (`first: 25` in `linear/team_changes.rs`, plus sequential `project_node` calls) and ingestion in a single 5 s timeout; timing out discards progress before `finish_scope_check` advances the watermark.
   - `ops/tracker/drain.rs:30,45` applies a 5 s `REQUEST_DEADLINE` and 5 s `Bound::PASS.time` even to `look_order` (which paginates an entire Project and runs `accept_linear_project_order_in` synchronously on the Tokio worker thread) and `pr_link` (up to 3 sequential mutations; `LinkAttachment` alone has p90 = 3,030 ms, max = 4,637 ms in `linear-requests.jsonl`). A stuck `order` action timed out on every `wave.sync`, keeping Desktop's `planningPending` true and hammering every Wave every 30 s (`WorkModel.swift:1556-1572`).
   - `linear/actions.rs:652` (`look_order`), `linear/actions.rs:710` (`accept_project`), `asana/actions.rs:177` (`create_project`), and `ops/tracker.rs:569` (`ingest_task_readback`) call synchronous SQLite writes directly on async Tokio threads. `planning_order::apply_order` (`sqlite/planning_order.rs:186`) runs full 17-column `planning_write::write` + 15-field validation on every Task in a Project even when `planning_rank` is unchanged. And when `tokio::time::timeout(5s)` aborts `refresh_wave` during `accept_linear_inventory`, the `spawn_blocking` transaction continues holding the SQLite write lock after the caller receives an error (`lf.log.1:155585-155588`: 8.1 s write-lock hold finishing 5.2 s after timeout).

## User-visible outcome

- `lf task update <id> --notes ...` (and `lf project update`) settles cleanly: no `description · retired · the tracker kept a different value` notice on stderr or in `lf task show` / `lf repo tracker` / Desktop, `sync.actions` is empty once delivered, and local prose adopts the tracker's canonical Markdown without re-queuing an edit.
- Genuine concurrent remote edits after a lost reply still surface accurately as `retired · the tracker kept a different value` with the local value preserved on the retired action and the remote value adopted locally (and across hub/spoke Machines).
- `lf wave sync <wave>`, Desktop's planning clock (`wave.sync`), `lf task show`, background team delta checks, and queue drains complete reliably on 400+ issue Projects without recurring 5-second deadline errors or cascading retries.

## Source of truth

- Local SQLite store (`tasks`, `projects`, `tracker_items`, `tracker_projects`, `tracker_actions`) owns local Work and outbound delivery state; Linear/Asana own confirmed remote revisions.
- One atomic SQLite transaction (`sqlite/linear_events.rs`) owns confirming a positively acknowledged `tracker_actions` row and ingesting its returned tracker entity, so `reconcile_in` never evaluates lost-reply heuristics against an action the tracker just confirmed.
- `planning::rules::decide` (`loopflow-storage/src/planning/rules.rs`) remains the single pure conflict-resolution rule for lost replies and concurrent reads across Linear, Asana, and hub/spoke uploads.

## Affected surfaces and consumers

- **Storage (`loopflow-storage`):**
  - `src/planning/rules.rs` — Markdown-equivalent comparison in `same()` for `TaskDescription`, `ProjectDescription`, `ProjectSummary`.
  - `src/sqlite/linear_events.rs` — atomic confirm-before-reconcile support (`accept_issue_readback` / `accept_confirmed_issue_in` and `accept_confirmed_project_in`).
  - `src/sqlite/tracker_actions.rs` — `attach_in` populates queued follow-up baselines from accepted `tracker_items` fields rather than raw `create.value_json`.
  - `src/sqlite/planning_order.rs` — `apply_order` skips unchanged `planning_rank` rows before invoking `planning_write::write`.
- **Execution (`loopflow-execution`):**
  - `src/linear/mod.rs` — shared pooled `reqwest::Client` (`connect_timeout: 5s`, `timeout: 15s`); adaptive `ListProjectIssues` page size (`100` first page, `250` continuation pages).
  - `src/linear/team_changes.rs` — adaptive page size (`25` first page, `100` continuation pages); concurrent `project_node` fetches (`buffer_unordered(4)`).
  - `src/linear/actions.rs` — pass confirmed `action.id` into atomic confirm+ingest for `task_field` and `project_field`; run SQLite writes (`look_order`, `accept_project`) via `run_sqlite`.
  - `src/asana/mod.rs`, `src/asana/actions.rs` — shared pooled `reqwest::Client` (same timeouts); pass confirmed `action.id` into atomic confirm+ingest for `task_field`; run `create_project` SQLite accept via `run_sqlite`.
  - `src/ops/linear.rs` — split `LINEAR_REFRESH_TIMEOUT` into `CREDENTIAL_REFRESH_TIMEOUT` (5 s), `WAVE_REFRESH_TIMEOUT` (30 s), and `TASK_REFRESH_TIMEOUT` (15 s); single `issue_ownership` read in `inspect_task_planning_async` when Wave lock is already known from cache; accurate timeout error message for `refresh_wave`.
  - `src/ops/tracker_events.rs` — raise `check_repository_bounded` ceiling from 5 s to 20 s so multi-page `TeamChanges` bursts finish and advance their watermark.
  - `src/ops/tracker/drain.rs` — raise `REQUEST_DEADLINE` from 5 s to 15 s and `Bound::PASS.time` from 5 s to 15 s; preserve accurate `Pass.resolved` counting when `send` confirmed the action atomically.
  - `src/ops/tracker.rs` — offload `ingest_task_readback` / confirmed-action ingestion via `run_sqlite`.
- **Wire / CLI / Desktop / Docs:**
  - No schema migration and no wire DTO shape changes (`TrackerSync`, `TrackerActionStatus`, `TaskEdit`, `wave.sync`, `task.update` keep exact schemas).
  - `docs/dev/planning.md` — update documented `drain.rs` pass/request bounds (`15 s`) and atomic mutation confirmation note.

## Sibling variants

- **Linear vs. Asana:** Both trackers normalize Markdown on writeback and both called `ingest_task` before `drain.rs` marked the action `Confirmed`. Both receive the atomic confirm+ingest path, shared pooled `reqwest::Client` with per-request 15 s timeout, `run_sqlite` offloading, and `rules::same` Markdown equivalence (covering Linear's Prosemirror re-serialization and Asana's `h3+` → `h2` / `html_notes` round-trip). Asana already uses `PAGE_LIMIT = 100` (its API max).
- **Hub vs. Spoke:** Spoke edits upload via `plan_carriers` to the hub, which queues `tracker_actions` (`WriteOrigin::Spoke`) and drains through the exact same `drain.rs` + `linear_events.rs` path. Confirmed canonical descriptions write back with `WriteOrigin::Tracker`, advancing `plan_changes` so spokes converge cleanly on the next exchange.

## Design choices (made for review in headless mode)

1. **Confirm-first atomic ingestion + Markdown equivalence (chosen) vs. Markdown equivalence alone (passed over):**
   - Linear's Prosemirror transformations include arbitrary structural rewrites (autolinking bare domains like `chess.com`, re-fencing 4-space code blocks, rewriting smart links). Relying purely on string normalization for confirmed responses would stay brittle to future Linear editor changes. Confirming the exact `action.id` atomically when the mutation returns `success: true` eliminates false conflicts on normal writeback by construction; Markdown equivalence in `rules::same` backs up lost replies and concurrent reads.
2. **Adaptive pagination (`100` → `250` on `ListProjectIssues`, `25` → `100` on `TeamChanges`) (chosen) vs. unconditional `first: 250` (passed over):**
   - `linear-requests.jsonl` proved Linear bills `x-complexity` by `first` (`cost=307` even on 1-issue Projects), not returned nodes. Adaptive sizing cuts `runtime` (381–502 issues) from 8–11 pages to 2–3 pages with *lower* total complexity, while keeping 1-page Projects and steady-state `TeamChanges` polls cheap.
3. **Split timeouts (`5 s` credential, `15 s` HTTP/request/task/drain-pass, `20 s` scope delta, `30 s` wave refresh) (chosen) vs. removing timeouts or raising one shared constant (passed over):**
   - `oauth_tests::pm_read_linear_oauth_sqlite_contention_has_bounded_failure_and_recovers` requires credential resolution contention to fail bounded within 5 s, and a hung network socket must still fail bounded. Separating the three ceilings matches each operation's real work while keeping OAuth recovery tight.

## Absent and error states

- **Tracker unavailable / rate-limited / offline:** Queued actions remain `queued` with preserved error/cooldown; local Work and `tracker_wave_sync.synced_at` stay intact; `TeamChanges` does not advance its watermark on failure.
- **Hung HTTP response:** Per-request `reqwest` timeout (15 s) aborts the socket cleanly; a `send` timeout records `Sent::Unknown` (preserving lost-reply lookup on the next pass rather than replaying non-idempotent writes); a `refresh_wave` timeout returns an accurate non-credential error without corrupting local state.
- **Race where a coworker's newer revision (`T3 > T2`) already retired an in-flight action before its reply (`T2`) arrives:** `resolve_in` only transitions `WHERE phase IN ('queued','sent')` and `put_item` rejects `T2 < T3`, so the coworker's newer value and retirement notice survive.
- **Newer local edit queued while `send` is in flight:** Confirming `action 1` leaves `action 2` (`queued`) intact; `reconcile_in` updates `action 2`'s baseline to the tracker's returned canonical value and preserves `action 2`'s local value until it sends next.

## Operational boundary

- Steady-state `wave.sync` on a 400-issue Project: 2–3 `ListProjectIssues` pages over a warm HTTP/2 connection (~0.8–1.8 s typical, bounded at 30 s).
- Single HTTP request bound: 5 s TCP/TLS connect, 15 s response timeout.
- OAuth credential contention bound: 5 s (unchanged).
- SQLite write transactions never execute on Tokio async worker threads during tracker sync, and unchanged ranks in `apply_order` perform 0 `planning_write::write` calls.
- Linear complexity: `ListProjectIssues` page 1 (`first: 100`) ≈ 607 complexity, continuation (`first: 250`) ≈ 1,507 complexity (well under Linear's 10,000 per-query and 4,000,000/hr limits).

## Security and privacy

- Shared `reqwest::Client` instances carry no default `Authorization` headers; bearer tokens continue to be attached per request so Linear, Asana, and test credentials never cross providers or Homes.
- OAuth credential resolution keeps its 5 s bound and secret-free tracing (`linear_oauth_proactive_failure_tracing_is_secret_free`).
- No new secrets, endpoints, or telemetry. `lf security-review` is not required.

## Exclusions

- Removing Desktop's per-Wave `wave.sync` loop or replacing `wave.sync` with webhooks (`LOO-1217` owns webhook ingress).
- Cleaning up historical `retired` rows already in `~/.lf/loopflow.db` (existing 24-hour `RETIREMENT_NOTICE_SECONDS` window hides old notices automatically).
- Changing Linear/Asana rate-limit cooldown rules (`linear/cooldown.rs` already paces and reserves urgent quota).

## What goes

- `LINEAR_REFRESH_TIMEOUT` overloaded 5 s constant in `rust/loopflow-execution/src/ops/linear.rs` (replaced by `CREDENTIAL_REFRESH_TIMEOUT`, `WAVE_REFRESH_TIMEOUT`, `TASK_REFRESH_TIMEOUT`).
- Per-client `reqwest::Client::new()` calls in `rust/loopflow-execution/src/linear/mod.rs` and `rust/loopflow-execution/src/asana/mod.rs`.
- Fixed `LIST_ITEMS_PAGE_SIZE = 50` in `rust/loopflow-execution/src/linear/mod.rs`.
- Synchronous SQLite write calls on async Tokio worker threads in `linear/actions.rs`, `asana/actions.rs`, and `ops/tracker.rs`.
- Misleading `"a pending credential write may still settle"` suffix on non-credential `refresh_wave` timeout errors.

## Demo

1. Against a Linear-connected repo (or stand-in Linear server normalizing `- ` → `* `, autolinking URLs, stripping trailing newlines), run `lf task update <ID> --notes "- item one\n- see https://example.com\n"`:
   - Stderr prints no retirement/conflict warning.
   - `lf task show <ID> --json` shows `sync.actions: []`, `tracker_writeback.state: "current"`, and `task.description` equal to Linear's canonical Markdown.
2. Run `lf wave sync <wave>` on a Wave linked to a 400-issue Linear Project under 300–500 ms/page latency:
   - Completes with exit 0 in 2–3 `ListProjectIssues` requests without hitting a 5-second deadline error.

## Acceptance check

Headless command covering source of truth, Linear and Asana writeback, lost-reply two-Machine convergence, and multi-page refresh bounds:

```bash
cargo test -p loopflow-storage --lib planning::rules:: sqlite::linear_events:: sqlite::planning_order:: && \
cargo test -p loopflow-execution --lib ops::linear:: ops::tracker:: linear:: asana::
```

Expected result: all tests pass, including new regression tests proving:
1. Ordinary `task_description` / `project_description` writebacks with Linear Prosemirror and Asana HTML round-trip normalization settle as `Confirmed` with empty `sync.actions` and no false retirement.
2. Lost reply where the tracker saved normalized Markdown confirms on `look` without false conflict; lost reply where someone edited the same field to a different value before retry retires the losing send, adopts the newer value on the hub, and converges both hub and spoke Machines to the newer value.
3. Multi-page Wave refresh (350+ issues) uses adaptive pagination (`100`, `250`) and completes cleanly when total duration exceeds 5 s; `look_order` on a large project succeeds without 5 s timeout; stalled requests beyond the HTTP timeout fail cleanly while preserving local planning and OAuth contention still fails bounded within 5 s.

## Passes

### Pass 1: Atomic writeback confirmation and Markdown reconciliation (proves conflict fix)
- Add atomic confirm-before-reconcile support in `loopflow-storage/src/sqlite/linear_events.rs` (`accept_issue_readback` / `accept_confirmed_issue_in`, `accept_confirmed_project_in`) and wire `linear/actions.rs` (`task_field`, `project_field`), `asana/actions.rs` (`task_field`), and `ops/tracker/drain.rs` (`Pass.resolved` accounting).
- Update `tracker_actions::attach_in` to populate queued follow-up field baselines from accepted `tracker_items` values.
- Add `same_markdown` equivalence in `loopflow-storage/src/planning/rules.rs` for `TaskDescription`, `ProjectDescription`, and `ProjectSummary` (covering trailing/blank lines, `-`/`+`/`*` bullets, backslash escapes, angle-bracket/autolinked URLs, fenced vs indented code blocks, inline bold+code boundary reordering, and Asana `h3+` → `h2`) so lost replies and concurrent reads reconcile accurately without masking genuine edits.
- Verify with unit + Linear/Asana stand-in tests for confirmed writeback, lost-reply-landed, lost-reply-coworker-wins (including hub/spoke convergence), and queued-edit-while-in-flight.

### Pass 2: Pooled HTTP, adaptive pagination, split timeouts, and off-executor SQLite (proves timeout fix)
- Add shared pooled `reqwest::Client` (`connect_timeout: 5s`, `timeout: 15s`) for `LinearClient` and `AsanaClient`.
- Switch `LinearClient::list_issue_nodes` to adaptive page sizing (`100` then `250`) and `team_changes` to adaptive page sizing (`25` then `100`) with concurrent `project_node` fetches.
- Avoid redundant double `issue_ownership` reads in `ops/linear.rs::inspect_task_planning_async` when the cached `project_id` already maps to a local Wave.
- Replace `LINEAR_REFRESH_TIMEOUT` with `CREDENTIAL_REFRESH_TIMEOUT` (5 s), `WAVE_REFRESH_TIMEOUT` (30 s), and `TASK_REFRESH_TIMEOUT` (15 s); raise `check_repository_bounded` to 20 s and `drain.rs` `REQUEST_DEADLINE` / `Bound::PASS.time` to 15 s.
- Offload synchronous SQLite writes in `linear/actions.rs`, `asana/actions.rs`, and `ops/tracker.rs` via `run_sqlite`, and skip unchanged ranks in `planning_order::apply_order`.
- Update `docs/dev/planning.md`.

### Pass 3: End-to-end regression coverage and verification
- Add regression tests in `ops/linear/planning_action_tests.rs`, `ops/linear/asana_planning_tests.rs`, `ops/linear/task_planning_tests.rs`, `ops/linear/planning_order_tests.rs`, `ops/linear/oauth_tests.rs`, `linear/team_changes.rs`, and `sqlite/linear_events.rs` covering multi-page latency (>5 s total), adaptive page sizes, `look_order` completion, hung-socket bounding, OAuth 5 s bound preservation, Linear/Asana Markdown writeback confirmation, and lost-reply two-Machine convergence.
- Run the acceptance check and `cargo fmt`.

## Done when

- Ordinary `lf task update` (and `lf project update`) edits against Linear and Asana settle as `Confirmed` with empty `sync.actions` and no false `retired · the tracker kept a different value` (or `conflicted · lost`) warning.
- Genuine concurrent remote edits after a lost reply still retire the losing send with `"the tracker kept a different value"` and converge hub and spoke Machines to the newer tracker value.
- Foreground and background Linear refreshes (`wave.sync`, `lf task show`, `TeamChanges`, `drain` / `look_order`) complete reliably on 400+ issue Projects without recurring 5-second deadline failures, while OAuth credential contention remains bounded at 5 s.
