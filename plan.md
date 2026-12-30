# 8511c3 — SessionStatus carries its Workspace

Indivisible change, one PR: one wire field and the Desktop logic that stops guessing it.

## Problem (observed)

`MachineState` lists Sessions as `SessionStatus { id, title, state, availability }`
(`rust/loopflow-model/src/contract/session.rs:41`). Only the full `Session` reading
(`lf session --json` / `observeSession`) carries `workspace_id`, which
`ops/session.rs:1994` gets from the filesystem: `git::worktree_root(cwd)` →
`store.workspace_at(root)`.

So `WorkTreeProjection.sessionAddresses(.workspace)`
(`swift/LoopflowMac/Work/WorkTreeProjection.swift:966`) can only return every Session
of the Workspace's Work (or every unbound Session) on that Machine. #2422 then had
`WorkPage` (`WorkSessionDeckView.swift:189–200, 414–427`) open a feed on every
candidate, read the first reading, and drop the ones that don't belong. Consequences
from the c8bb49 ship-review: a burst of probe feeds on each mount or revisit, sibling
errors visible before the first reading arrives, a focus race when two Sessions are
revisited together, and `liveSessions(for: .workspace)` too broad.

## What to build

The Machine reading says which Workspace each Session is in. Desktop filters by that
value and only watches mounted panes.

### Data structure

```rust
pub struct SessionStatus {
    pub id: LfSessionId,
    pub title: String,
    pub state: SessionState,
    #[serde(deserialize_with = "Option::deserialize")]
    pub availability: Option<SessionAvailability>,
    #[serde(deserialize_with = "Option::deserialize")]
    pub workspace_id: Option<WorkspaceId>,   // new, required-nullable
}
```

`Session.workspace_id` is **removed**. Use `session.status.workspace_id` instead, so the
fact is stored in one place. Swift mirrors this: `SessionStatus.workspaceId: String?`
is decoded with `decode(String?.self, forKey:)` and has no init default.
`Session.workspaceId` is deleted. The two callers (`WorkSessionDeckView.swift:807,
835`) read `reading?.status.workspaceId`.

### One membership rule, in SQL

A Session is in the live Workspace whose path is its `cwd` or the closest ancestor of
it:

```sql
(SELECT w.id FROM workspaces w
 WHERE w.ended_at IS NULL
   AND (s.cwd = w.path OR substr(s.cwd, 1, length(w.path)+1) = w.path || '/')
 ORDER BY length(w.path) DESC LIMIT 1)
```

This is the same prefix rule `checkout_conversation` already uses
(`sqlite/sessions.rs:1343`). It needs no git or filesystem call, so it is a plain
stored-fact join and needs neither `observe::derived` nor a cache. The brief allowed
"persist or cache via observe::derived". This option drops that precondition instead.

- Put it in one function, `session_workspace_sql(session: &str) -> String`, in
  `loopflow-storage/src/sqlite/sessions.rs`.
- `MachineSession` gains `workspace: Option<WorkspaceId>`. Both arms of the
  `machine_sessions` UNION select it, including dormant Sessions, so a parked Workspace
  page still finds its conversation.
- The full Session read (`ops/session.rs:1994`) uses the same rule through a store
  function `session_workspace(&LfSessionId) -> StoreResult<Option<WorkspaceId>>`. The
  `git::worktree_root` + `workspace_at` call is deleted there. `MachineState` and the
  `Session` reading can then never disagree.

Freshness: `cwd` changes only in `admit_session_workspace`, and Workspaces end through
existing writes. Both tables already advance `store_revisions`
(`store_revision_agent_sessions_*`, workspaces triggers), so served `MachineState`
pushes pick up a move without anything new. (`store_revision_workspaces_update` already compares
`path` and `ended_at`.)

No migration: the rule only reads columns that already exist.

### Desktop

- `WorkTreeProjection.sessionAddresses(.workspace(machine, id))` becomes
  `candidates.filter { $0.machine == machine && $0.value.workspaceId == id }`. The
  `workspace.value.workId.map(workSessions) ?? unboundSessions` branch can stay to
  narrow the search, but membership is decided by `workspaceId`. `liveSessions` and
  `chatSessions` become exact as a result.
- `WorkPage`: delete `belongsToPage`, the probe-retention `observed` branch, and the
  early `return` in `read`. `observed = mounted` for every selection. Panes are built
  from `candidates` without a reading gate.
- `docs/surfaces.md:1207` sentence becomes: "A Workspace page watches only the Sessions
  open in its panes."

## Delete — do not maintain

- `WorkPage.belongsToPage` and its call sites (`WorkSessionDeckView.swift:192, 414–417,
  426`).
- The `.workspace` special case for `observed` (`WorkSessionDeckView.swift:202–205`)
  and its "Keep it after the probe ends" comment.
- `Session.workspace_id` (Rust + Swift) and its fixture key.
- The `worktree_root`/`workspace_at` lookup in `ops/session.rs:1993–1994`. `workspace_at`
  stays (18 other callers).
- #2422 tests that exercise discovery-by-first-reading (`WorkDesktopTests`: "first
  read fails before any reading → unavailable", "proven-outside Session's feed
  closes"). Replace them with projection-level membership tests. Also delete the
  fixture-transport additions that only served those tests
  (`WorkFixtureTransport.swift` diff in #2422).

What must survive: Retry on a mounted pane's failed feed; when a mounted Session moves
out of the Workspace, it leaves the pane and the switcher (now driven by the next
`MachineState` push, not the feed); `WorkPanes.mounted(in:keeping:)`.

## Slices (riskiest first)

1. **Storage rule.** Add `session_workspace_sql`, `MachineSession.workspace`, and
   `session_workspace`. Tests in `sqlite/sessions.rs`: exact path, subdirectory, nested
   Workspaces pick the deepest, ended Workspace ignored, sibling path `/a/ws-2` not
   matched by `/a/ws`, dormant arm. Update the
   `query_plans.rs:554 machine_sessions_plan_over_candidates_and_seek_by_work` plan
   expectation if the subquery changes it.
2. **Wire.** Move the field in `contract/session.rs`. Fill it in
   `ops/machine_state.rs:276,301` and `ops/session.rs:2002`. Regenerate
   `tests/fixtures/dto/server_schema.json`. Update `contract_machine_state.json`,
   `contract_session.json`, `contract_work_executions.json`, and any other fixture
   with `SessionStatus`. Add one fixture row with a non-null `workspace_id` and one
   with null, plus Rust and Swift round-trip tests and an absent-key-fails test.
3. **Swift contract.** Update `SessionContract.swift` and fix callers.
4. **Desktop.** Projection filter, WorkPage deletions, and tests: a Workspace page with
   two sibling Sessions in different Workspaces lists only its own, opens exactly one
   `observeSession` (the mounted pane), and shows no sibling error. A `MachineState`
   update that moves the mounted Session removes its pane.
5. **Docs + screenshots** (desktop flow): Workspace page with siblings, before/after.

## Verify

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-storage --lib sqlite::sessions:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-model < /dev/null
uv run python scripts/test.py --list          # then the dto + swift suites it names
lf machine state --json | jq '[.works[].sessions[], .unbound_sessions[]] | map(.workspace_id)'
```

Expected: every Session launched in a `~/.lf/workspaces/...` checkout reports that
Workspace's id. A Session whose cwd is outside every live Workspace (e.g. the
repository's main checkout) reports `null`.

**Measurement:** with a Workspace whose Work has N Sessions, count `observeSession`
opens on page mount. Before: N (the #2422 probe burst). After: 1.

## Visual Intent

No new controls. Removing the probe means the page stops showing transient sibling
errors. For the screenshots:
- Hierarchy: unchanged. The Session panes are the page.
- Density: unchanged.
- Motion: no flash of sibling "unavailable" notices on mount.
- Emphasis: notices appear only for mounted panes.

## Open (see questions.md)

- Divergence from the old git rule (cwd inside an unregistered nested repo or a
  symlinked path) is accepted as the cost of using one rule.
- Mobile decodes `SessionStatus` through the shared contract. It needs no UI change
  but has to build in step 3.
