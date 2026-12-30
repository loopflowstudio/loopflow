# List bound-Session unbound-Workspace pages in `work.review`

Task 56ab82. Follow-up to f992fe (PR #2460) ship-review f1, choice 1a.
Single coherent PR (~150 lines with tests), no migration, no wire DTO change.

## Outcome & demo

`work.review` and `lf work review` list compiled `.lf/scratch/**/*.html` pages from live unbound Workspaces that host a listed Session bound to a Task or Wave in the reviewed subtree (the Work `machine.state` lists the Session under: `COALESCE(task_id, wave_id)`). Repository-scoped Sessions are `unbound_sessions` in `machine.state` and host nothing; reviewing a Repository still lists pages hosted by Sessions of its descendant Waves and Tasks. Ownership matches Desktop's `WorkTreeProjection.pageOwner`: bound Workspace's Work first, else the Session's Work. In Desktop **Companion → Review**, Mobile **Review**, and CLI `lf work review`, the row displays title, path, owning Work title, and Workspace branch, and opens the reader with the owning Work's comment queue. When the Session leaves the Work's listed Sessions or the Workspace ends, the row disappears.

**Headless acceptance check:**

```bash
cargo test -p loopflow --test served_reads work_review
```

Asserts `work.review` and `lf work review <TASK> --json` return a `ReviewPageRow` with `work_id = <TASK>` and `workspace_id = <unbound_ws>` for a compiled page in an unbound Workspace hosting a listed Session bound to `<TASK>`, while preserving `landed[].pages` when `<TASK>` has only an unbound host.

**Live walkthrough (interactive/open Session so it stays listed):**

```bash
lf worktree create probe                      # unbound Workspace
# open or reserve a Session in probe, bind it to <TASK>, and keep it open/dormant
lf session bind <session> --work <TASK>
# inside probe's checkout:
lf page build .lf/scratch/probe.page.html
lf work review <TASK> --json | jq '.pages[] | {work_id, workspace_id, path}'
```

Expected: one row with `work_id = <TASK>` and `workspace_id = <probe's Workspace>`. In Desktop, switching away from Review and back keeps the page listed and opens the reader with `<TASK>`'s queued notes.

## Noun inventory

| Noun | Disposition | Reason / distinct behavior |
|---|---|---|
| `WorkReview` / `ReviewPageRow` (Rust & Swift wire DTO) | **survives** (unchanged) | Brief proposed widening the DTO, but `work_id` already names the owning Work and `workspace_id` already accepts any live Workspace (`workspace.file.read` resolves unbound Workspaces). No new field or fixture shape change. |
| `ReviewWorkspace` (`loopflow-storage`) | **survives** (+ `pub bound: bool`) | Distinguishes bound Workspaces (`true`) from Session-hosted unbound Workspaces (`false`) so `ops::work::review` keeps `live` (which suppresses `landed[].pages`) restricted to bound Workspaces. |
| Listed-Session predicate (`machine_sessions` active + dormant SQL) | **collapsed** into `sessions.rs` helpers | Extracted into `pub(super) fn listed_active_sessions_from(scope)` and `listed_dormant_sessions_from(scope)` plus `pub(super) fn session_workspace_sql`, spliced verbatim by `machine_sessions` and `work_review`. Eliminates any second definition of "listed Session". |
| `WORKSPACES` (`work_review.rs` const) | **collapsed** into `fn workspaces_sql() -> String` | Composes `SUBTREE`, a `MATERIALIZED` `hosted` CTE, and the bound + hosted `UNION ALL` arms. |
| `WorkTreeProjection.pageOwner` / `WorkReviewView.linkedOwner` (Desktop) | **survives** (unchanged) | `linkedOwner` still resolves direct-linked pages outside the bounded scratch walk. |
| `MobileWorkList.reviewOwner` (Mobile) | **survives** (unchanged) | Listed pages resolve via `listed?.work`; direct-linked fallback stays bound-Workspace-only on Mobile. |

Migration-only pieces: **none** (zero schema changes, zero new indexes).

## Source of truth & affected surfaces

- **Canonical source of truth:** SQLite `workspaces` (`ended_at IS NULL`) + `agent_sessions` (listed Sessions via `machine_session_candidates` and `agent_sessions_dormant`, matched by `COALESCE(task_id, wave_id)`) + `observe::scratch_pages` (`.lf/scratch/**/*.html` walk).
- **Owner & deduplication rules:**
  1. **Bound Workspace (`w.work_id IS NOT NULL`):** owned by `w.work_id` regardless of what Sessions run inside it. `WHERE w.work_id IS NULL AND w.ended_at IS NULL` sits inside `pick` before ranking so cross-bound Sessions never compete.
  2. **Unbound Workspace (`w.work_id IS NULL`):** owned by the Work of a listed Session in `subtree` whose closest live Workspace (`session_workspace_sql("s")`) it is. `COALESCE(s.task_id, s.wave_id)` is the same Work `machine_sessions` reports, so it covers Tasks and Waves (verified on the live store: Waves live in `tasks` and their Sessions store the Work ID in `wave_id`). It is NULL for Repository-scoped Sessions (`primary_scope='repository'`, only `repo` set; 19 open on the live store), which `machine.state` reports under `unbound_sessions` and Desktop indexes with `work: nil` — they own no page in Chat (`pageOwner(files, asking: nil) == nil`) and host nothing here. Do not add a `repo` → Repository Work join.
  3. **Multiple listed Sessions in one unbound Workspace:** `row_number() OVER (PARTITION BY w.id ORDER BY h.at DESC, h.id DESC)` with `h.at = COALESCE(s.bound_at, s.created_at)` emits at most one row per Workspace per `work.review` call. This deduplicates multiple Sessions for the same Work and deterministically breaks ties when an ancestor review spans two Works sharing an unbound Workspace (avoiding client-side collisions on `(machine, workspace, path)`). Reviewing a single child Work `T1` scopes `hosted` to `T1`'s subtree, so `T1`'s Review list stays consistent with `T1`'s Chat card (`pageOwner(W, asking: T1) == T1`).
- **Affected surfaces & sibling differences:**
  - **Storage (`rust/loopflow-storage/src/sqlite/sessions.rs`, `work_review.rs`):** shares listed-Session SQL fragments; `ReviewWorkspace` gains `bound: bool`.
  - **Execution (`rust/loopflow-execution/src/ops/work.rs::review`):** `live` collects `work_id` only for `workspace.bound`; the scratch-page loop walks all returned `ReviewWorkspace`s unchanged.
  - **CLI (`lf work review`, `lf work review --json`):** no code change; automatically lists Session-hosted pages with `title · path · work_title · workspace_branch`.
  - **Desktop (`WorkReviewView`, `ReviewContents`, `ReviewList`):** no production Swift change expected; `listed?.work` supplies `owner`, `workspace.file.read` (`workspaces::live_workspace_in`) already serves live unbound Workspaces, and sibling links pass `asking: owner`. Covered by a new `WorkReviewTests` test (if it unexpectedly fails, fix in `WorkReviewView.detail`).
  - **Mobile (`MobileReviewView`, `ReviewContents`, `ReviewList`):** listed unbound-Workspace pages open and queue notes on `listed?.work` automatically. Known sibling differences: file links inside an unbound-Workspace page show `"Open this page’s Work to view files."` (Mobile has no unbound-Workspace file browser), and un-listed sibling page links still fall back to `MobileWorkList.reviewOwner` (bound Workspaces only).
  - **Chat vs work session launches:** interactive Sessions (active, or dormant when attended Task or non-task scope) and running headless Sessions are all in `machine_sessions`. A headless Session's unbound Workspace leaves Review once its agent exits (`agent_ended_at IS NOT NULL`, `interactive = 0`); an interactive Session continues hosting while dormant.
  - **Browser loopback (`lf page show`):** unaffected (serves local path directly).
  - **Docs (written):** updated `docs/work.md#review-pages-and-landed-work`, `docs/surfaces.md` (Desktop **Companion → Review** and Inline `lf page` cards), `docs/server.md` (`work.review` row), and `docs/lf-reference.md` (`lf work review`).
- **Absent & error states:**
  - Missing checkout directory on disk: `observe::scratch_pages` returns empty list (no error), matching bound Workspaces.
  - Ended Workspace or completed/ended non-dormant Session: excluded from `workspaces_sql()`, so row disappears on next read.
  - Unreachable Machine / missing store: unchanged (`ReviewContents.apply` keeps prior pages with unavailable callout; `work_reader()?` returns `None`).

## Key SQL & probe findings

Probed read-only on the live 1.1 GB store (`/Users/jack/.lf/loopflow.db`, 2026-12-30):
- Live data: 110 live Workspaces (19 unbound), 1 listed `(Work, unbound Workspace)` pair (a dormant Wave session `8a37aa0f…` with `wave_id` in `tasks`, `task_id` NULL, `primary_scope = 'wave'`), 0 unbound Workspaces shared by 2+ Works, 0 dead-PID unended active rows on unbound Workspaces.
- Real population (concept review probe, same store): the only Sessions ever bound to a Work while sitting in a live unbound Workspace are 3 interactive Wave Sessions in Loopflow-created `wave-<id>` Workspaces (all three such Workspaces have `work_id` NULL). One is dormant and listed; two ended without an idle stop and are not listed. Those three Workspaces hold 0 compiled pages today, so this change lists 0 new rows on this Machine at merge. No headless Session has ever been bound to a Work inside an unbound Workspace here.
- **Query plan probe 1 (`machine_session_candidates` seek):** `FROM subtree st CROSS JOIN agent_sessions s ... ON COALESCE(s.task_id, s.wave_id) = st.id` degraded to `SCAN s USING INDEX machine_session_candidates` inside the `st` loop when `st.id` had TEXT affinity. Using `WHERE COALESCE(s.task_id, s.wave_id) IN (SELECT id FROM subtree)` with `?1` plans as `SEARCH s USING INDEX machine_session_candidates (<expr>=?)` via `LIST SUBQUERY` + bloom filter, and walks `agent_sessions_dormant` once via `LIST SUBQUERY` + bloom filter.
- **Query plan probe 2 (`AS MATERIALIZED`):** Without `AS MATERIALIZED` on `hosted`, SQLite flattened the CTE and executed `session_workspace_sql("s")` 3 times per row (join, `PARTITION BY`, select). With `hosted(...) AS MATERIALIZED` and pulling `w.path, w.branch` into `pick`, `session_workspace_sql("s")` runs once per matched Session and `workspaces` is joined once.

Exact query shape in `work_review.rs`:

```sql
{SUBTREE},
hosted(work, ws, at, id) AS MATERIALIZED (
    SELECT COALESCE(s.task_id, s.wave_id), {ws}, COALESCE(s.bound_at, s.created_at), s.id
    {active_from}
    UNION ALL
    SELECT COALESCE(s.task_id, s.wave_id), {ws}, COALESCE(s.bound_at, s.created_at), s.id
    {dormant_from}
)
SELECT t.id, COALESCE(t.issue_title, t.id), w.id, w.path, w.branch, 1
FROM subtree s CROSS JOIN workspaces w ON w.work_id=s.id CROSS JOIN tasks t ON t.id=s.id
WHERE w.ended_at IS NULL
UNION ALL
SELECT t.id, COALESCE(t.issue_title, t.id), pick.ws, pick.path, pick.branch, 0
FROM (
    SELECT h.work, w.id AS ws, w.path, w.branch,
           row_number() OVER (PARTITION BY w.id ORDER BY h.at DESC, h.id DESC) AS n
    FROM hosted h CROSS JOIN workspaces w ON w.id=h.ws
    WHERE w.work_id IS NULL AND w.ended_at IS NULL
) pick
CROSS JOIN tasks t ON t.id=pick.work
WHERE pick.n=1
```

where `scope = "AND COALESCE(s.task_id,s.wave_id) IN (SELECT id FROM subtree)"` is passed to `sessions::listed_active_sessions_from(scope)` and `sessions::listed_dormant_sessions_from(scope)`.

## Boundaries & security

- **Latency & scale:** Runs inside the existing read-only savepoint with zero growing-table scans (guarded by `query_plans::` both unanalyzed and with `MEASURED` stats). `observe::scratch_pages` stays bounded by `ENTRY_LIMIT = 2_000` and 4 KiB title sniff. Never contacts GitHub or another Machine.
- **Process liveness boundary:** `work_review` stays pure SQLite + scratch walk (no OS PID probe), matching `machine_sessions`'s SQL candidate set. An active-arm Session whose process crashed without writing `agent_ended_at` stays a host until reconciled/closed.
- **Security:** No auth, secrets, outbound data, credential forwarding, or untrusted-input surface changes (`lf security-review` not required). Scratch reads remain confined inside each Workspace by `git::scratch::checked_path`.

## What goes

- **Deleted:** nothing retired (`WorkReviewView.linkedOwner` survives for direct links; no `release/unreleased/` upgrade note).
- **Out of scope:**
  - Retaining unbound-Workspace pages into `$LF_HOME/review/<work_id>/` at landing (`review_evidence::retain_from_checkout` stays bound-checkout-only).
  - Review mode on the **Unbound Workspace** row itself (keeps Brief and Files).
  - UI label distinguishing Session-hosted rows from bound-Workspace rows.
  - Widening Mobile's direct-link `MobileWorkList.reviewOwner` fallback for un-listed sibling pages in unbound Workspaces.

## Passes

### Pass 1: Shared listed-Session SQL, `work_review` hosted arm, query-plan & storage tests (riskiest)

Proves the SQL query plan passes `growing_scans` (unanalyzed + `MEASURED`) and matches `machine_sessions` exactly.

1. `rust/loopflow-storage/src/sqlite/sessions.rs`: make `session_workspace_sql` `pub(super)` and extract `pub(super) fn listed_active_sessions_from(scope: &str)` and `pub(super) fn listed_dormant_sessions_from(scope: &str)`; splice them in `machine_sessions`.
2. `rust/loopflow-storage/src/sqlite/work_review.rs`: add `pub bound: bool` to `ReviewWorkspace`; replace `WORKSPACES` with `workspaces_sql()` using `hosted AS MATERIALIZED`, `listed_*_sessions_from`, and `pick`.
3. `rust/loopflow-storage/src/query_plans.rs`: add a `work_review` query-plan test verifying zero `growing_scans`, `SEARCH s USING INDEX machine_session_candidates`, and `workspaces_live_path (path=?)` seeks for both active and dormant arms (while existing `machine_sessions_plan_over_candidates_and_seek_by_work` stays green).
4. Storage unit tests in `rust/loopflow-storage/src/sqlite/work_review.rs`:
   - Bound active and dormant Sessions (Task and Wave) in an unbound Workspace return `ReviewWorkspace { bound: false, work_id: T }` for `T` and `T`'s parent; absent once Session completes, agent exits (headless), or Workspace ends; absent for a sibling Work.
   - Repository-scoped Session (`primary_scope='repository'`, `task_id` and `wave_id` NULL) in an unbound Workspace yields no row, including when reviewing its Repository root.
   - Cross-bound Session (bound to `T`, cwd inside Workspace bound to `U`) yields only `U`'s bound row (`bound: true`).
   - Two Works `T1` and `T2` with listed Sessions in one unbound Workspace: reviewing their parent yields one row owned by the most recently bound Session (`COALESCE(bound_at, created_at) DESC, id DESC`); reviewing `T1` alone still yields `T1`. Two Sessions of the same Work in one unbound Workspace yield one row.
   - Parity guard: unbound review hosts for `T` equal the unbound Workspaces returned by `machine_sessions(Some(&T))`.

Verify:
```bash
cargo test -p loopflow-storage --lib work_review
cargo test -p loopflow-storage --lib query_plans::
```

### Pass 2: `ops::work::review` `live` filter, served-read & Desktop tests, docs

1. `rust/loopflow-execution/src/ops/work.rs::review`: build `live` from `workspaces.iter().filter(|w| w.bound)` so retained `landed[].pages` survive when a landed Work has only an unbound Session host.
2. `rust/loopflow/tests/served_reads.rs`: extend `work_review` coverage with a bound Session in a live unbound Workspace compiling a scratch page — verify `work.review` and `lf work review <TASK> --json` include the `ReviewPageRow` with `work_id = <TASK>` and `workspace_id = <unbound_ws>`, and verify a landed Work with retained pages plus an unbound host returns both `landed[].pages` and the live row in `pages`.
3. `swift/LoopflowTests/WorkReviewTests.swift`: verify a `pages` row whose `workspaceId` is an unbound Workspace opens the reader under `row.workId` with its comment queue instead of showing `"This page is no longer available"`.
4. Docs (already written in `write-docs`; verify against final behavior): `docs/work.md`, `docs/surfaces.md`, `docs/server.md`, `docs/lf-reference.md`.

Verify:
```bash
cargo test -p loopflow --test served_reads work_review
scripts/test_desktop.sh --filter 'WorkReviewTests'
```

## Deferred findings

For `ship-review`. None blocks this Task.

- **Repository Session pages have no Review home (separate outcome).** A Repository-scoped Session is an unbound Session on the wire, so pages in its `repo` Workspace are listed by no Work's Review. Real case: `lucaisawesome-ac8c7555/repo` holds 7 compiled pages beside a dormant Repository Session. Fixing it means deciding that a Repository Session is listed under its Repository Work in `machine_sessions` (changes `machine.state` `works[].sessions` / `unbound_sessions` and Desktop's session index), after which this Task's query lists those pages with no further change. Cost: a `machine.state` behavior change across CLI, Desktop, Mobile.
- **Wave Workspaces are created unbound (separate outcome, challenges the premise).** Every real host today is a Loopflow-created `wave-<id>` Workspace with `work_id` NULL. Binding that Workspace to its Wave at creation would list its pages through the existing `w.work_id = s.id` arm and retain them at landing, with no Session join. It would not cover a hand-made `lf worktree create` + `lf session bind`, which is what f992fe f1 choice 1a asked for, and it changes what `works[].workspaces` means for a Wave. Recorded direction (1a) stands.
- **Note — headless host exit.** A headless Session's page leaves Review when its agent exits, which is when someone would read it. Consistent with Chat (the Session leaves `machine.state` at the same moment) and with 0 historical cases; revisit only if `lf --ws <unbound> -b <review skill>` bound to a Task becomes common.
- **Note — two Works sharing one unbound Workspace.** The per-call `row_number` pick means an ancestor Review and a child Review can name different owners for the same page. 0 cases on the live store.
- **Note — retention.** Pages in a Session-hosted Workspace are not copied to `$LF_HOME/review/<work_id>/` at landing; they vanish with the Session or Workspace.
- **Note — Mobile un-listed sibling links** in unbound Workspaces still resolve through `MobileWorkList.reviewOwner` (bound only).

