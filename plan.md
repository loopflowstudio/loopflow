# Plan: Sync Work follow-up links and PR `merged_at` across Machines via Hub

## Outcome & demo

Follow-up and revert links filed on one Machine appear under the landed Work in `lf work review` and Desktop **Companion → Review** on every synced Machine. Merged PR timestamps (`merged_at`) travel on `planning_pull_request`, so open landings sort newest merge first across every Machine (instead of tie-breaking by Work ID) and remote Machines report real merge times without contacting GitHub. Both ship in one Hub protocol update (`PLAN_PROTOCOL_VERSION` 5 → 6) and server protocol update (revision 40 → 41).

**Headless acceptance check:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-storage --lib sqlite::plan_carriers::tests:: -- --nocapture < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-storage --lib migration_runner::frozen_upload_upgrade:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test served_reads work_review < /dev/null
```
Concretely, a two-Machine Hub exchange test proves end-to-end:
1. Machine A settles two open merged PRs with distinct `merged_at` values (`t1 < t2`, with Work IDs ordered opposite to merge time) and files a follow-up + revert via `promote_task_prepared(..., follows: Some(...))`.
2. After Hub exchange, Machine B's `store.work_review(...)` returns the two open landings ordered `t2` then `t1` (with `landed_at == merged_at`), `store.landed_pr(...)` returns `merged_at: Some(t)` without a local `pull_requests` row, and `follow_ups` includes both links filed on Machine A.
3. Losing the Hub's reply to a saved `follows` or `pull_request` upload and editing the same field before retry (on either spoke or Hub) converges both Machines on the newer value.

## Noun inventory

| Noun | Disposition | Role |
| --- | --- | --- |
| `WorkFollows` (`{ work_id, kind }`) | **survives** | Single wire/domain type shared by `work.create.follows` and the new `PlanField::Follows(WorkFollows)` on `PlanRecordKind::Work`. No second follow-up sync record kind or wrapper type. |
| `work_follow_ups` table | **survives** | Indexed backing store for `PlanField::Follows` (`idx_work_follow_ups_follows`, `ON DELETE CASCADE`, `store_revision_work_follow_ups_*` triggers). A `tasks.follows` column was tested and lost: it needs a new expression index for the reverse lookup and a planning-trigger `WHEN` entry, and buys nothing. The table gains `UNIQUE(work_id)` so the schema, not the writer, owns "a Work follows at most one Work". |
| `FollowUp` (`work.review` row) | **survives** | Review projection joining `work_follow_ups` + `tasks`. Every synced Machine returns the same set; order within one landing stays local arrival order (`created_at` is not synced). |
| `PublishedPullRequest` / `tasks.planning_pull_request` | **survives** | Synced PR summary on Work (`PlanField::PullRequest` / `WorkValue::TaskPullRequest`), extended in place with required-nullable `merged_at: Option<i64>` (Unix seconds; non-null only when `phase == Merged`). |
| `LandedRow` / `LandedPr` | **survives** | Review projections (`work.review`, `work.review.pr`). Cursor ordering moves to `(is_open, rank, id) DESC` using synced `planning_pull_request.merged_at`; `landed_at` and `LandedPr.merged_at` prefer synced `merged_at` before local fallbacks. |
| `PLAN_PROTOCOL_VERSION` / `plan_epoch` | **survives** | Bumped `5 → 6` in one Hub protocol update so older peers never strip `follows` or reject `merged_at`. |
| Server protocol `REVISION` / `MIN_REVISION` | **survives** | Bumped `40 → 41` (exact match) because `PublishedPullRequest` travels on `work.review` (and Swift `WorkReviewContract.PublishedPullRequest` rejects unknown/missing keys). |
| `published_pr(pr, merged_at)` parameter threaded through four call sites | **deleted / rejected** | One projection reads `pull_requests.merged_at` from the row it projects. |
| Upgrade block on a frozen v5 `pull_request` page | **deleted / rejected** | The migration adds `"merged_at": null` to the frozen value and keeps its sequence. |
| Separate `PlanRecordKind::WorkFollowUp` / `follows` column on `tasks` | **deleted / rejected** | Collapsed into `PlanField::Follows(WorkFollows)` on `PlanRecordKind::Work` backed by existing `work_follow_ups`. |

**Migration-only pieces:**
- `rust/loopflow-storage/src/migrations/work_follows_and_pr_merged_at.sql` (created via `uv run python scripts/new_migration.py work_follows_and_pr_merged_at`):
  1. Backfills `$.merged_at` onto every non-null `tasks.planning_pull_request` row (`NULL` for non-merged or unknown, latest matching `pull_requests.merged_at` for merged rows).
  2. Advances `plan_changes` and queues `plan_unsent(..., 'pull_request')` only for tasks whose backfilled `merged_at` is non-null (never queuing `null`, so peers without local `pull_requests` rows cannot overwrite another Machine's known timestamp).
  3. Advances `plan_changes` and queues `plan_unsent(..., 'follows')` for existing `work_follow_ups` rows so pre-v6 Machine-local links sync on first v6 exchange.
  4. Keeps the newest row per `work_id` in `work_follow_ups`, then `CREATE UNIQUE INDEX idx_work_follow_ups_work ON work_follow_ups(work_id)`.
  5. Sets `UPDATE plan_epoch SET protocol_version=6 WHERE singleton=1`.
- `PLANNING_EPOCH_MIGRATIONS` entry `("work_follows_and_pr_merged_at", 6)` in `rust/loopflow-storage/src/migration_runner.rs`.
- Frozen-page conversion in `migration_runner.rs` for the v5 → v6 boundary (a Rust step keyed on `migration_contains(migration, "work_follows_and_pr_merged_at")`, run after the SQL in the same transaction): for every readable non-null `plan_outgoing.page`, each `records[].fields[]` entry with `field == "pull_request"` whose value lacks `merged_at` gains `"merged_at": null`. Sequence and every other byte of meaning stay as frozen. No `check_pending_plan_sync` call and no new operator message for this boundary. An unreadable page is left untouched; it already fails `staged_upload` on v5.
  - Why this is safe: the Hub answers a retried sequence from `plan_received` without re-applying (`plan_carriers.rs` `seq == request.sender_seq`), so a Hub that already took the v5 page ignores the converted one. A Hub that never took it applies `merged_at: null`; the backfill in step 2 has already queued the non-null value, and `acknowledge_plan_upload` keeps `pull_request` unsent because current ≠ frozen, so it ships on the next sequence.

## Source of truth & affected surfaces

### Canonical records & invariants

1. **`follows` on Work:**
   - Canonical store: `work_follow_ups(work_id, follows_work_id, kind, created_at)`, at most one row per `work_id` by `idx_work_follow_ups_work`. The one writer is `INSERT ... ON CONFLICT(work_id) DO UPDATE SET follows_work_id=excluded.follows_work_id, kind=excluded.kind WHERE follows_work_id IS NOT excluded.follows_work_id OR kind IS NOT excluded.kind`.
   - Wire field: `PlanField::Follows(WorkFollows)` (`field: "follows"`, `kind: PlanRecordKind::Work`), omitted when absent (matching `PlanField::PullRequest`).
   - Dependency ordering & channel boundary: `work_records::reference` returns `Some(&link.work_id)` for `PlanField::Follows(link)`, so `push_record` orders the followed Work before its follow-up when present in the same repository, and `incoming_fields` rejects cross-repository targets (`owner_belongs_elsewhere`). Self-follow (`link.work_id.as_str() == id`) is rejected in both local creation and Hub/Spoke `apply_work`.
   - Local creation (`children.rs:promote_task_prepared`): writes through a shared helper that validates no self-follow and no cross-repository target, upserts `work_follow_ups`, and calls `plan_carriers::record_change(tx, "tasks", task_id, &["follows"], WriteOrigin::Local, false)` so both newly created and adopted-task follow-ups record `plan_changes` and `plan_unsent`.
   - Bootstrap (`plan_carriers.rs:import_hub_page`): when `!held.bootstrapped` and a Hub Work record omits `PlanField::Follows`, preserve `'follows'` in `plan_unsent` if the local store has a `work_follow_ups` row for that Work (mirroring `preserve_publication` for `planning_pull_request`).

2. **`merged_at` on `PublishedPullRequest`:**
   - Canonical store: `pull_requests.merged_at` (write-once Unix seconds from GitHub, guarded by `pull_requests_preserve_merged_at`) projected into `tasks.planning_pull_request` JSON as `"merged_at": <i64 | null>`.
   - Wire type (`rust/loopflow-model/src/plan.rs` & `swift/Loopflow/Models/Contract/WorkReviewContract.swift`):
     - Rust: `PublishedPullRequest { number: u32, url: String, phase: PublishedPrPhase, #[serde(deserialize_with = "Option::deserialize")] pub merged_at: Option<i64> }`.
     - Swift: `PublishedPullRequest` adds `public let mergedAt: UnixSeconds?` decoded via `fields.decode(UnixSeconds?.self, forKey: .mergedAt)` (required-nullable, strict `contractFields`).
   - Validation (`work/edit.rs` & `work_records.rs`): `merged_at.is_some()` is valid only when `phase == PublishedPrPhase::Merged` (reject non-null `merged_at` on `Open` or `Abandoned`).
   - Monotonic `merged_at` on same merged PR: in `work_records::apply_work` only (local writes cannot regress it, because the one projection below reads the write-once column), if `before` already has `PullRequest(old)` and the incoming `PullRequest(new)` has the same `(number, url)` and both have `phase == Merged`, `old.merged_at: Some(t)` is never regressed to `None` by a peer that lacks the timestamp; instead `old.merged_at` is preserved (and on bootstrap `!held.bootstrapped`, if local has a non-null `merged_at` for the same merged PR while Hub sent `null`, `'pull_request'` stays in `plan_unsent`).
   - PR settlement (`workspaces.rs`):
     - One projection: `published_pr(conn, pr)` reads `pull_requests.merged_at` for `pr.id` itself and sets it only when `pr.phase() == PrPhase::Merged`. No caller passes a timestamp, so `insert_task_pr`, `update_task_pr`, `claim_workspace_pr` and settlement cannot disagree.
     - `settle_task_pr_merged_in` keeps writing `pull_requests.merged_at = COALESCE(merged_at, ?2)` first, then re-projects through `write_published_pr` in the same transaction — including when the PR was already settled and `outcome == Accepted` (GitHub's `merged_at` arriving after a merge that settled without one).
     - `queue_pr_link` guard in `work_records.rs` and `planning_write.rs`: skip re-queuing a tracker PR-link action when `before` already had the same `(number, url, phase)` and only `merged_at` changed (prevents v5 → v6 backfill or late `merged_at` settlement from spamming Linear/Asana).

3. **Review queries (`rust/loopflow-storage/src/sqlite/work_review.rs`):**
   - `landed_sql()` orders by `(is_open DESC, rank DESC, id DESC)` using synced fields only:
     - `is_open`: `CASE WHEN {WORK_OPEN} AND w.planning_state NOT IN ('completed','canceled') THEN 1 ELSE 0 END`
     - `rank`: `COALESCE(CAST(json_extract(w.planning_pull_request,'$.merged_at') AS INTEGER), CASE WHEN NOT ({WORK_OPEN} AND w.planning_state NOT IN ('completed','canceled')) THEN unixepoch(w.planning_completed_at) END, 0)`
     - Cursor predicate: `?2 IS NULL OR (is_open,rank,id) < (SELECT is_open,rank,id FROM merged WHERE id=?2)`.
   - One merge-time expression, `const MERGED_AT: &str = "COALESCE(CAST(json_extract(t.planning_pull_request,'$.merged_at') AS INTEGER), p.merged_at)"`, synced first because it is the sort key. `p.merged_at` only answers on a store read before this migration.
   - `landed_at`: `COALESCE({MERGED_AT}, unixepoch(t.planning_completed_at), t.updated_at)`.
   - `landed_pr`: `{MERGED_AT}`.
   - Read-only tolerance for unmigrated v5 stores: one shared SQL constant, used by `work_review.rs`, `work_tree.rs` and `task_details.rs`, selects `CASE WHEN t.planning_pull_request IS NOT NULL THEN json_set(t.planning_pull_request,'$.merged_at',json_extract(t.planning_pull_request,'$.merged_at')) END` when reading `planning_pull_request` into `PublishedPullRequest`, keeping wire deserialization 100% strict while letting read-only CLI tools inspect an unmigrated v5 store without crashing.

### Affected surfaces & consumers

- **Rust model:** `rust/loopflow-model/src/plan.rs` (`PLAN_PROTOCOL_VERSION = 6`, `PublishedPullRequest.merged_at`, `PlanField::Follows(WorkFollows)`).
- **Storage & migrations:**
  - `rust/loopflow-storage/src/migrations/work_follows_and_pr_merged_at.sql`
  - `rust/loopflow-storage/src/migration_runner.rs` (`PLANNING_EPOCH_MIGRATIONS`, targeted `check_pending_plan_sync`)
  - `rust/loopflow-storage/src/frozen_upload_upgrade.rs`
  - `rust/loopflow-storage/src/work/edit.rs` (validate `PublishedPullRequest.merged_at`)
  - `rust/loopflow-storage/src/sqlite/{work_records,plan_carriers,planning_write,children,workspaces,work_review,work_tree,task_details}.rs`
  - `rust/loopflow-storage/SCHEMA.md` (regenerate if needed — verify `uv run python scripts/schema_page.py`)
- **Execution & Server/CLI:**
  - `rust/loopflow-execution/src/machine/wire.rs` (`REVISION = 41`, `MIN_REVISION = 41`)
  - `rust/loopflow/src/server/plan_sync.rs` (no transport changes needed; uses `PLAN_PROTOCOL_VERSION` and `PlanRecord`)
  - `rust/loopflow/src/lf/commands/{work,task_row,waves,task_create}.rs` (already pass `PublishedPullRequest` through; verify constructors/tests)
- **Swift wire contract mirror (no Swift UI views touched):**
  - `swift/Loopflow/Models/Contract/WorkReviewContract.swift` (`PublishedPullRequest.mergedAt: UnixSeconds?`)
  - `swift/Loopflow/Services/ServerProtocol.swift` (`revision = 41`, `minRevision = 41`)
  - `swift/LoopflowTests/{ContractFixtureTests,ServerProtocolTests}.swift`
- **DTO fixtures & schema:**
  - `tests/fixtures/dto/{contract_work_review,roadmap_snapshot,closed_task_page,task_lifecycle,task_delivery_rows,task_condition_states,server_schema}.json`
  - `rust/loopflow-execution/tests/fixtures/dto/server/{hello,status,welcome,plan_apply,plan_changes,plan_replica}.json`
  - Add a pinned `PlanRecord` wire test in `rust/loopflow-model/src/plan.rs` for `PlanField::Follows` and `PlanField::PullRequest` (with `merged_at` required-nullable).
- **Docs & release notes (edited in `write-docs`):**
  - `docs/work.md`
  - `docs/surfaces.md`
  - `docs/lf-reference.md`
  - `docs/server.md`
  - `docs/view-ontology.md`
  - `docs/dev/reference.md`
  - `docs/dev/planning.md`
  - `release/unreleased/work-review.md`
  - `release/unreleased/work-follows-and-pr-merged-at.md`

### Absent & error states

- `PublishedPullRequest.merged_at == None`: valid for `Open`, `Abandoned`, and legacy/GitHub-omitted `Merged` PRs; missing key on the wire is a deserialization error.
- `PublishedPullRequest.merged_at == Some(_)` with `phase != Merged`: `StoreError::InvalidData` (refused locally and as `NotTakenRecord` on Hub/Spoke import).
- Self-follow (`follows.work_id == work_id`): `StoreError::InvalidData` locally and on Hub/Spoke import.
- Cross-repository `follows.work_id` (target exists in another repository channel): `StoreError::InvalidData` locally at `work.create` and in `plan_carriers::incoming_fields`.
- Unknown `follows.work_id` (not yet synced or deleted): accepted locally and on import (no FK on `follows_work_id`), matching existing `work_follow_ups` semantics and `SupersededBy`.
- Mixed Hub/Spoke protocol versions (v5 vs v6): `ErrorCode::Incompatible` with `"hub speaks plan protocol v…, client speaks v…; upgrade …"`.
- Mixed Server/Client protocol revisions (40 vs 41): `ErrorCode::Incompatible`.
- Unacknowledged v5 `pull_request` upload in `plan_outgoing.page` at upgrade: converted in place with `merged_at: null`, same sequence; the upgrade proceeds.

## Boundaries & security

- **Latency & scale:** `work_review` keeps single-snapshot materialized CTEs; `idx_work_follow_ups_follows` already indexes follow-up lookups; `landed_sql()` stays O(subtree) with zero extra queries and zero GitHub calls. Backfilling `planning_pull_request` runs once during migration over rows with `planning_pull_request IS NOT NULL`.
- **Recovery & lost-reply invariant:**
  - Runtime v6: `plan_outgoing.page` freezes `(sender_seq, records)`. If the Hub applies seq N and loses the reply, a later edit to `follows` or `pull_request` on the spoke stays in `plan_unsent` (`acknowledge_plan_upload` sees `current != frozen`) and ships on seq N+1; a later edit on the Hub is preserved because Hub returns the saved receipt for seq N without re-applying, spoke clears matching `plan_unsent`, and spoke pulls Hub's newer value.
  - v5 → v6 upgrade: every frozen page keeps its sequence. A frozen v5 `pull_request` value gains `merged_at: null`, so a Hub that answered it and lost the reply still returns the saved receipt and its newer PR edit survives.
- **Security and privacy:** No changes to Modal/Daytona credential forwarding, telemetry/outbound data, mobile/Tailscale server auth, or install/release publishing. Peer sync input is validated by `PlanRecord::decode` (`deny_unknown_fields`, `WorkId` parsing), `work_records::validate` (PR URL scheme/whitespace/phase-vs-`merged_at` check), `incoming_fields` (repository channel isolation), and `apply_work` (no self-follow). `lf security-review` is not required.

## What goes

- Obsolete comments and doc claims that `work_follow_ups` is Machine-local or that open landings tie-break only by Work ID (`rust/loopflow-storage/src/sqlite/work_review.rs` doc comment, `docs/work.md`, `docs/server.md`, `docs/dev/reference.md`, `release/unreleased/work-review.md`).
- **Exclusions:** No Swift UI view changes (`swift/Loopflow/Views/`, `swift/LoopflowMac/`), no follow-up unlink/re-target CLI or served write, no `PlanRecordKind` additions or `plan_changes` table rebuild, and no new columns on `tasks`.

## Passes

### Pass 1: Model, migration, Hub sync & upgrade safety (proves the core mechanism)
- Update `rust/loopflow-model/src/plan.rs`: `PLAN_PROTOCOL_VERSION = 6`, `PublishedPullRequest.merged_at: Option<i64>` (`Option::deserialize`), `PlanField::Follows(WorkFollows)` (`"follows"`, `PlanRecordKind::Work`), and wire unit tests (including rejecting missing `merged_at`).
- Create migration via `uv run python scripts/new_migration.py work_follows_and_pr_merged_at` and register `("work_follows_and_pr_merged_at", 6)` in `PLANNING_EPOCH_MIGRATIONS`.
- Add the frozen-page conversion step to `rust/loopflow-storage/src/migration_runner.rs` (see Migration-only pieces); `check_pending_plan_sync` is unchanged.
- Wire `Follows` and `PullRequest.merged_at` in `work/edit.rs`, `work_records.rs` (`read`, `reference`, `validate`, `apply_work`, monotonic `merged_at` preservation, tracker `queue_pr_link` dedup), `plan_carriers.rs` (bootstrap `preserve_follows` and `merged_at` preservation), `planning_write.rs` (tracker `queue_pr_link` dedup only), and `children.rs` (`promote_task_prepared` shared follow-up writer + `record_change`).
- **Tests:**
  - `loopflow-model` wire round-trip & missing-key rejection for `PublishedPullRequest` and `PlanField::Follows`.
  - `plan_carriers` tests: cross-Machine sync of `follows` and `pull_request.merged_at`; bootstrap preserving local `follows` and local `merged_at`; invalid `merged_at` on `Open`/`Abandoned`, self-follow, and cross-repo `follows` refused; **lost-reply + same-field edit before retry** (spoke-newer and hub-newer) for both `follows` and `pull_request`.
  - `migration_runner` & `frozen_upload_upgrade` tests: v5 → v6 backfill of `merged_at` (queuing non-null only) and existing `work_follow_ups`; a frozen v5 `pull_request` page upgrades with `merged_at: null` on its original sequence and converges both when the Hub lost the reply and saved a newer PR edit, and when the Hub never received it; and keeping existing `compatible_upgrade_keeps_the_frozen_sequence_and_value` green.
  - `uv run python scripts/check_migrations.py`.

### Pass 2: PR settlement propagation & Review ordering/reads
- Update `rust/loopflow-storage/src/sqlite/workspaces.rs`: make `published_pr` read `pull_requests.merged_at` itself and re-project after `settle_task_pr_merged_in` writes it (including late `Accepted` arrival on an already-settled PR).
- Update `rust/loopflow-storage/src/sqlite/work_review.rs`:
  - Order `landed_sql()` by `(is_open DESC, rank DESC, id DESC)` using synced `planning_pull_request.merged_at` (falling back to `planning_completed_at` for closed Work, then `0`).
  - Use the one `MERGED_AT` expression in `LandedRow.landed_at` and `LandedPr.merged_at`.
  - Keep read-only readers (`work_review.rs`, `work_tree.rs`, `task_details.rs`) tolerant of unmigrated v5 `planning_pull_request` JSON.
- **Tests:**
  - `workspaces` tests: `settle_task_pr_merged` writes `merged_at` into `planning_pull_request` on initial merge and on late `merged_at` backfill, and preserves first-accepted `merged_at` on conflict; tracker `queue_pr_link` is not duplicated when only `merged_at` arrives.
  - `work_review` / `served_reads` tests: open landings sort newest `merged_at` first regardless of Work ID; open landings still stay above completed landings; local-only `pull_requests.merged_at` still does not change synced order; cross-Machine synced follow-ups and `landed_pr` `merged_at` appear without a local `pull_requests` row.

### Pass 3: Server/CLI/Swift wire contract rev 41, fixtures & docs
- Bump server protocol `REVISION = 41`, `MIN_REVISION = 41` in `rust/loopflow-execution/src/machine/wire.rs` and `swift/Loopflow/Services/ServerProtocol.swift`.
- Add `public let mergedAt: UnixSeconds?` (required-nullable via `fields.decode(UnixSeconds?.self, forKey: .mergedAt)`) to `PublishedPullRequest` in `swift/Loopflow/Models/Contract/WorkReviewContract.swift`.
- Update all pinned DTO fixtures and server schema (`contract_work_review.json`, `roadmap_snapshot.json`, `closed_task_page.json`, `task_lifecycle.json`, `task_delivery_rows.json`, `task_condition_states.json`, `server/{hello,status,welcome,plan_apply,plan_changes,plan_replica}.json`, `server_schema.json`) and any Rust/Swift test call sites constructing `PublishedPullRequest`.
- Verify the docs edited in `write-docs` (`docs/work.md`, `docs/surfaces.md`, `docs/lf-reference.md`, `docs/server.md`, `docs/view-ontology.md`, `docs/dev/reference.md`, `docs/dev/planning.md`, `release/unreleased/work-review.md`, `release/unreleased/work-follows-and-pr-merged-at.md`) still match the final implementation.
- **Verification:** Run focused Rust tests (`loopflow-model`, `loopflow-storage`, `loopflow-execution`, `loopflow` `served_reads`/`dto_fixtures`/`transport_tests`), headless Swift contract/protocol tests (`swift test --package-path swift --filter ContractFixtureTests` and `ServerProtocolTests`), `scripts/check_migrations.py`, `scripts/check_architecture.py`, and `scripts/check_repo_rules.py`.

## Deferred findings

For `ship-review`. None blocks the outcome.

- **Open landings pinned above completed ones (challenge).** With `merged_at` synced, `landed` could sort by merge time alone and drop `is_open` from the cursor. Kept: unreviewed landings on top is recorded behavior from 6e32be. Cost to change later: one SQL expression and a docs line.
- **Completed landings now sort by merge time, not completion time.** Follows kickoff assumption 2. Someone who completes old Work today no longer sees it rise to the top of the completed group. Docs must say so (Pass 3).
- **Two things are called a follow-up.** `docs/work.md` "File follow-ups from a Task" means child Work (`--parent`); Review's `follow_ups` means a `follows` link filed from a landing (Follow up / Revert in Desktop). Syncing the link makes the second visible on every Machine. Separate outcome: pick one word per concept in docs and CLI output; about an hour of docs work, no schema.
- **Follow-up order inside one landing is arrival order on the reading Machine.** `work_follow_ups.created_at` and `tasks.created_at` are both local. Note only; a landing rarely has more than two.
- **`phase` and `merged_at` as one type (`Merged { at }`).** Would make `open + merged_at` unrepresentable instead of validated. Rejected for now: a dozen SQL reads use `$.phase`, and the wire shape would change again.
- **Monotonic `merged_at` on import.** Fires only when two Machines each hold a `pull_requests` row for the same PR and one saw GitHub omit the time, or when a converted frozen page lands on a Hub that never took it. If the test for it proves awkward, the second case alone still converges through the queued backfill.
