# Decisions & resolved questions — 6a74fe

Kickoff ran headless. All 5 open questions from design were probed and resolved:

1. **Protocol revision → Bump to 62.** Probed `scripts/check_repo_rules.py` (`_check_protocol_revision_bump`): CI compares `_wire_shape(tests/fixtures/dto/server_schema.json)` against `origin/main` (already on protocol 61 from PR #2445) and fails unless `x-revision` increases above 61. Removing `$defs.TaskId` and typing the 6 Rust DTOs alters the wire shape, so `REVISION`/`MIN_REVISION` bump to 62 across Rust, Swift, handshake fixtures, docs, and `release/unreleased/`.

2. **One PR or two → One PR, isolated final rename commit.** Pass 4 (`TaskId` → `WorkId` word-boundary replace + alias deletion) lands as its own commit inside the same PR so `pub type TaskId = WorkId;` never lives on `main` while keeping semantic commits easy to review.

3. **IDs inside stored JSON & tracker comments → Probed clean.** Read-only scan of all 140 tables in `~/.lf/loopflow.db` (1.0 GB) found 0 invalid `WorkId`s in `work_moves.packet_json` (2 rows), `task_events.kind_json` (83,643 rows), and all other `*_json` columns (`usage_{daily,hourly}_rollups.work_id` hold `""` and are read as `String`, never `TaskId`). Tracker ownership comments (`sqlite/task_ownership.rs::parse_marker`) use `serde_json::from_str(...).ok()`, cleanly skipping malformed external markers.

4. **By-ID reads below routing → Exact-ID path confirmed.** Every caller of `machine::task::{remote_task, task_on, addressed_task, remote_ownership_writer}` and `work_route::terminal_machine` already holds a `WorkId` (zero non-`WorkId` callers). `addressed_task` is deleted; the routing helpers take `&WorkId` and check `tasks.id = ?1 AND tasks.id <> tasks.repository_id` (preserving repository-row exclusion), while `addressed_work` resolves local selectors (including bare external Linear UUIDs) before falling back to `WorkId::parse`.

5. **DTO fixtures with non-UUID placeholders → Scoped into Pass 3.** Probed `tests/fixtures/dto/` and found 68 non-UUID task/work ID strings (e.g. `"task-files"`, `"ts_1111..."`, `"wave-1"`, `"issue-now"`) across fixtures deserialized by `dto_fixtures.rs`, `screens.rs`, and Swift `DTOFixtureTests.swift`. Pass 3 updates those fixtures to valid `WorkId`s alongside matching Rust/Swift test assertions.

6. **`lf tech-review` → Optional after Pass 4.** Reads a branch diff, so it fits after implementation before publishing rather than during kickoff.

7. **Concept review (plan stage, headless) → no irreversible question.** Stored bytes do not change and there is no migration. Assumptions taken: the `directory` parameter is dropped with the selector on the three routing helpers; `WorkRef::Task` keeps its variant name; the hub (`mini`) store joins the real-store acceptance check after a read-only SSH shape check found 0 off-shape `tasks.id` among 2,834 rows.


8. Real-store check found one live unbound Workspace PR on the laptop. Expose its nullable owner in Workspace reads and omit unowned PRs from Work-only resync reports, which require a Work ID. Keep Task PR ownership required and preserve PR, landing and incident visibility on the unbound Workspace.

9. The installed CLI rejects the laptop Git directory when reading the mini copy because the locator is Machine-specific. For parity, use a disposable Git repository with the mini locator and change only that copy's repository path, plus title and revision markers on both copies. Check actual IDs for the marked Machine, since the CLI can return exit 0 with an unreachable reading.

10. Remote launch source checks and Work moves also accept raw CLI selectors. Use `TaskLookup::Selector` only for unresolved CLI text and `TaskLookup::Exact` for a chosen route or wire ID. The new routing query uses the primary key indexes for both tables. Cargo disables test autodiscovery in `rust/loopflow/Cargo.toml`, so the DTO filter belongs to `tests/integration.rs`.

11. Pass 3 found two additional consumers of TaskRow.id in the plan board and child completion join. Keep WorkId through both. SessionWorkspace.task_id was already required and nullable in the generated schema, so Rust and Swift now reject an absent key and encode null for an unbound workspace. The release note describes the schema reference and required key because some of the planned DTOs appear only on the CLI.

12. Compress keeps raw CLI selectors for session send and Work move. Once a move has a WorkId, including a Session's saved owner, the packet sender should read that exact row, even when a different Task has a matching tracker UUID. Keep the fresh read before claiming. Share the existing SQL JSON parameter across batched Work reads within the same savepoint.

13. The retired Home landing ID in the test was synthetic. At 52ab4a4a5c the released Task constructor used task_ plus a simple UUIDv4. Migration 0.13.1.001 retained task_id. Read-only checks found no malformed non-null pr_landings.task_id on the laptop (1,804 rows, 62 retired), mini (337 rows), or their backups (1,756 and 311 rows). Use the historical ID shape in the test and keep strict decode. Leave raw SQL migration and malformed-data probes intact where they do not exercise successful typed reads.

14. This implement step limits checks to focused tests. Carry the request for the complete local loopflow-storage and loopflow-execution suites to QA, and republish PR #2453 at review-and-publish in the running desktop Flow.

15. Compress keeps the selector decisions in 10 and 12. Carry the existing WorkId on PlanRecordId::Work through storage writes and tracker edits. The released multi-table writer still resolves an owner from its table and string key. Wave and repository callers convert at entry. Focused storage runs passed (47 tests, then 24 after the final queue cleanup, with overlap).
