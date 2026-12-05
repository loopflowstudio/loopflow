# Loopflow DB Architectural Principles & Invariants

Synthesized from the last ~month of measured SQLite perf & schema work (`#1957`, `#1958`, `#1965`, `#1974`, `#1977`, `#2051`, `#2052`, `#2076`, and `LOO-1199`), plus the Astra & Fable critiques.

---

## 1. Separate "act now" state from "read later" history (separate DB files, separate write locks)
- **Origin:** `LOO-936` (`fb14b674c9`, #1965). Writing 3+ history rows per turn into `loopflow.db` blocked Graph routing, Task mutations, and Session lists behind SQLite's single writer.
- **Invariant:** `loopflow.db` holds ONLY state needed to act right now. Append-heavy turn logs (`turns`, `session_history`) live in `history.db` on its own write lock (attached read-only by `loopflow.db` readers; `loopflow.db` attached read-only by `history.db` writers for attachment-token fencing).
- **Failure rule:** History write contention degrades explicitly to a `RecordingGap` (never blocks or fails a provider turn). Deleting `history.db` never breaks running Graphs or Session lists.
- **Implication for redesign:** Never put append-only audit/command/turn logs back into `loopflow.db`.

## 2. Never write a row per CLI command — put liveness on the owner row
- **Origin:** `LOO-953` (`7bb879aff4`, #1974). Writing a `processes` row per `lf` invocation created 170,688 rows and 14 indexes that readers paid for on every liveness check, while crashed commands disagreed with the owner they belonged to.
- **Invariant:** Every live actor (`agent_sessions`, `graph_processes`, `graph_process_steps`, `task_graphs`, `ci_incidents`) carries its own `(pid, os_started_at, ended_at, exit_code)` directly. Liveness is one OS check against the row you already read. Reads and ordinary CLI commands write zero journal rows.
- **Implication for redesign:** Do NOT reintroduce a unified `processes` table. Keep process lifecycle columns on the owner rows and let `LOO-965` drop `processes`.

## 3. Start every hot query from the bounded live subset, never the unbounded historical table
- **Origin:** `LOO-979` (`a0548bfe28`, #1977) & `query_plans.rs`. Scanning all 20,732 `session_activity` rows to find 37 running agents took ~5.5 ms per Session list/board read; starting from the partial index `agent_sessions_unended_agent` (`WHERE agent_ended_at IS NULL`, 17–37 rows) cut it to ~50 µs (100× faster).
- **Invariant:** Partial indexes over *live* subsets (`unended`, `open`, `unfinished`, `active`) stay bounded by concurrency (<1,000 rows). Partial indexes over *history* (or queries whose `NOT (...)` branch misses the partial index, as we just caught in `named_matches`) turn into full-table/full-repo scans.
- **Enforcement:** Every hot query must be traced in `query_plans.rs` and planned **twice** — unanalyzed AND with real `sqlite_stat1` statistics from a populated Machine — because `ANALYZE` can steer SQLite off an index a tiny fixture uses.

## 4. Zero idle polling & zero empty write locks
- **Origin:** `LOO-1110` (`6c2560bd0f`, #2051), `LOO-1114` (`4805a1c30a`, #2052), `write_holds::empty_writes`. An idle `lf server` sat at ~80% CPU, 180 threads, and 2.8 forks/s polling on 250 ms and 500 ms timers; held terminals ran ~10 SQLite queries twice a second even with no viewer.
- **Invariant:**
  - **Zero idle timers:** Re-read only when a domain revision advances (or an exact computed deadline like the 120 s `Available` moment arrives), and only for facts with an active viewer/subscriber.
  - **One pool, cached statements, zero SQLite on the PTY relay thread:** Held-terminal byte relays never touch SQLite (22–30 ms echo even under `BEGIN EXCLUSIVE`); exit settlement runs on a worker.
  - **Zero empty writes (`assert_no_empty_writes`):** Never take `BEGIN IMMEDIATE` or issue an autocommit `UPDATE`/`DELETE` that changes 0 rows — every empty write stalls every other writer on the Machine for nothing.

## 5. Partition change notifications by domain so hot churn doesn't wake quiet subscribers
- **Origin:** `store_revisions` (`revisions.rs`) + `history_apart_from_state.sql`. Bumping a single global revision on viewer heartbeats woke Desktop subscriptions ~5×/sec.
- **Invariant:** Schema triggers bump fine-grained domain counters (`planning`, `sessions`, `graphs`, `history`) inside the writer's own transaction, with `WHEN NEW.col IS NOT OLD.col` guards (`planning_update_triggers_compare_every_column`). Narrow high-churn observations (`session_activity`, `steer_delivered`, `link_observations`) stay in side tables off the wide parent row so heartbeats and poll ticks don't churn planning/session subscribers.
- **Implication for redesign:** Never put CI/tracker poll caches (`meta_json`) or `steer_cursor_seq` onto wide synced rows (`work_links`, `sessions`).

## 6. Replicate identity & intent; keep observations and execution strictly Machine-local
- **Origin:** `LOO-1187` (`fbe3d74cba`, #2076) & `docs/dev/{planning,machines}.md`.
- **Invariant:**
  - The Hub replicates only typed, per-field planning records (`Work`, `WorkLink` binding, `WorkMemory`, `Comment`, plus personal `work_settings`) using frozen outgoing pages (`plan_outgoing`), idempotent sender sequences (`plan_received`), per-field unsent tracking (`plan_unsent`), and exact protocol version negotiation — never row-level wall-clock LWW.
  - Observations (GitHub CI checks, Linear snapshots, terminal activity) and execution state (worktrees, Graphs, PTYs, pins, local processes) stay Machine-local. Peer observations never grant routing or execution authority.
  - Never put SQLite `FOREIGN KEY` constraints on replicated edges that can arrive out of order across byte-budgeted Hub pages.

## 7. Typed columns for anything that authorizes, orders, or fences a side effect; JSON only for passive display metadata
- **Origin:** `LOO-925` (`923028a462`, #1957), `pr_landings.rs`, `ci_incidents.rs`, `tracker_actions.rs`.
- **Invariant:**
  - Every outbound network/Git side effect needs an atomic pre-request crash boundary (persist `sent` / `attempted` *before* network I/O) and exact-ID readback on lost replies — never match by title.
  - Competing supervisors fence with typed CAS columns (`WHERE id=? AND generation=?`), never read-modify-write over JSON blobs.
  - One Machine (the Hub) drains tracker outboxes per repo; N Machines draining replicated edits creates N duplicate remote mutations.
  - Keep `empty`, `truncated`, `unavailable`, `stale`, and `unknown` distinct (e.g., `*_observed` flags) — never conflate "not read yet" with "absent".

## 8. Preserve exact delivery & idempotency receipts (don't fake sets with scalar cursors)
- **Origin:** `steers.rs`, `creation_receipts`, `command_answers`.
- **Invariant:**
  - Multi-consumer, multi-scope, crash-safe delivery (`steers` + `steer_delivered` with 15 s claim windows and `(source, revision)` uniqueness) cannot be compressed into a single high-water cursor without silently dropping unread items on reparenting, late bind, or crash-before-stdout.
  - Cheap negative checks belong in filesystem marker files (`steers/latest`, `steers/task/<id>`, `steers/session/<id>`) that avoid even opening SQLite.
  - Retriable mutations (`create --run`) need `(request_id, fingerprint)` receipts so a lost reply recovers the original Work and launch instead of duplicating them.

## 9. Derived tables must earn their write-lock cost with real measurements
- **Origin:** `query_plans.rs` + Astra/Fable review of `work_ancestors`.
- **Invariant:** Never add a maintained secondary structure (like a closure table) when the actual tree is small (~2,265 nodes, max depth 4; 10 µs median settings lineage) and a targeted partial index fixes the real scan. Derived tables add silent-staleness bugs and multiply SQLite write-lock time on moves/retires.

## 10. Stage every destructive schema change (expand → wait → contract)
- **Origin:** `LOO-935` (`1b888be85b`, #1958) & `MIGRATIONS.md`.
- **Invariant:** `lf install` swaps the server while older `lf holder run` and active Graph steps keep running against the same `loopflow.db`. Never drop or rename a live table/column in one step: expand additively, mark retired members `-- leaving: <table>[.<col>] <Task ID>`, wait for the release window (`scripts/due_removals.py`), then contract cleanly.
