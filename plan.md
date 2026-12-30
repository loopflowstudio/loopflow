# List pages from an unbound Workspace that hosts a bound Session

Task 56ab82. Follow-up to f992fe (PR #2460) ship-review f1, choice 1a.
Indivisible change, one PR, roughly 150 lines with tests.

## Problem

A Session bound to Work T can run in a Workspace that belongs to no Work.
Since #2460 and #2464 its compiled page opens from the Chat card under T, and
choices queue on T. Navigate away and the page is gone from
**Companion → Review** for T, because `work.review` walks only
`workspaces.work_id = <Work in subtree>`. `lf work review T` has the same hole.

## Experience

Review for T (or any ancestor of T) lists every compiled page in a live unbound
Workspace while a Session bound to T is running there. The row reads like any
other: page title, path, T's title, the Workspace's branch. It opens the same
reader with T's comment queue. When the Session leaves the Work's Session list
or the Workspace ends, the row goes with it.

## Owner rule (one rule, already shipped in Swift)

`WorkTreeProjection.pageOwner`: the Workspace's Work, else the Session's Work.
This design makes the Rust list answer with the same rule.

- Bound Workspace: unchanged. Its Work owns every page in it, whatever its
  Sessions are bound to (cross-bound stays Workspace-first).
- Unbound Workspace: owned by the Work of a listed Session whose closest live
  Workspace it is.
- Two Works with listed Sessions in the same unbound Workspace: one row per
  page, owned by the Work whose Session bound most recently
  (`COALESCE(bound_at, created_at) DESC, session id DESC`). The file does not
  record its author, and Swift keys a page by `(machine, workspace, path)`, so
  two rows would collide client-side in dictionary order. Open question 1.

"Listed Session" means exactly the Sessions `machine.state` puts under the
Work (`machine_sessions`): open with an unended agent, or dormant. That is the
set a person can reach a Chat card from in the Work tree. Open question 2.

## Data structures

No wire shape change. `ReviewPageRow.work_id` already means "owner" to both
clients (`listed?.work` feeds the reader and the comment queue);
`workspace_id` may now name an unbound Workspace, which `workspace.file.read`
already resolves. Docs state the widened meaning; fixtures keep their shape.

`ReviewWorkspace` (storage, not wire) gains one field:

```rust
pub struct ReviewWorkspace {
    pub work_id: WorkId,        // owner
    pub title: String,
    pub workspace_id: WorkspaceId,
    pub path: PathBuf,
    pub branch: String,
    pub bound: bool,            // false: hosted through a Session
}
```

`bound` exists for one reader: `ops::work::review` builds `live` (the Works
whose retained pages are skipped) from Workspaces. An unbound host must not
count, or a landed Work with a lingering Session would lose its retained pages.

## Key functions

`rust/loopflow-storage/src/sqlite/work_review.rs` — `WORKSPACES` becomes two
arms over the same `subtree`:

```sql
SELECT t.id, COALESCE(t.issue_title,t.id), w.id, w.path, w.branch, 1
FROM subtree s CROSS JOIN workspaces w ON w.work_id=s.id CROSS JOIN tasks t ON t.id=s.id
WHERE w.ended_at IS NULL
UNION ALL
SELECT t.id, COALESCE(t.issue_title,t.id), w.id, w.path, w.branch, 0
FROM (SELECT h.work, h.ws,
             row_number() OVER (PARTITION BY h.ws ORDER BY h.at DESC, h.id DESC) AS n
      FROM hosted h CROSS JOIN workspaces w ON w.id=h.ws WHERE w.work_id IS NULL) pick
CROSS JOIN workspaces w ON w.id=pick.ws CROSS JOIN tasks t ON t.id=pick.work
WHERE pick.n=1
```

`hosted(work, ws, at, id)` is the listed Sessions of each subtree Work with
`session_workspace_sql("s")` as `ws`. The `work_id IS NULL` filter sits inside
the ranking so cross-bound Sessions never compete for ownership.

`rust/loopflow-storage/src/sqlite/sessions.rs` — the two arms of
`machine_sessions` (`FROM … WHERE` for active and dormant) move into two
`pub(super)` fragments that both queries splice verbatim, each taking the scope
predicate. `session_workspace_sql` becomes `pub(super)`. No second definition
of "listed".

`rust/loopflow-execution/src/ops/work.rs::review` — `live` filters on
`workspace.bound`; the page loop is untouched.

## Constraints

- Read stays inside the existing savepoint; no migration, no new index. The
  active arm seeks `machine_session_candidates` by Work; the dormant arm walks
  the partial `agent_sessions_dormant` index as `machine_sessions` does.
- `work.review` still never calls GitHub and never reads another Machine.
- A Session's cwd in a checkout missing from disk yields no pages, not an error
  (same as a bound Workspace today via `observe::scratch_pages`).

## Measurement (this Machine's store, read-only, 2026-12-30)

| | count |
|---|---|
| live Workspaces | 110 |
| live unbound Workspaces | 19 |
| Sessions with a Work, ever | 45,696 |
| of those, open and resolving to an unbound Workspace | 3 |
| (Work, unbound Workspace) pairs that are listed today | 1 |
| unbound Workspaces with listed Sessions from 2+ Works | 0 |

Before: 0 of those pairs reach Review. After: 1, costing one extra bounded
scratch walk. The conflict rule is currently exercised by nobody.

## Demo

```bash
lf worktree create probe                      # unbound Workspace
lf --ws probe -b default 'build a page'       # Session there
lf session bind --work <TASK> <session>       # bound Session, unbound Workspace
lf page build .lf/scratch/probe.page.html     # in that checkout; compiles probe.html
lf work review <TASK> --json | jq '.pages[] | {work_id, workspace_id, path}'
```

Expected: one row with `work_id` = the Task and `workspace_id` = probe's
Workspace. In Desktop: open the Chat card, switch Companion to Files, return to
Review — the page is in the list and opens with the Task's queued notes.

## Verify

```bash
cargo test -p loopflow-storage --lib work_review          # new: owner, conflict, cross-bound
cargo test -p loopflow-storage --lib query_plans::        # no growing scans from the new arm
cargo test -p loopflow --test served_reads work_review    # page row over the wire; retained pages survive
scripts/test_desktop.sh --filter 'WorkReviewTests'        # listed unbound-Workspace row opens the reader
```

Tests that must fail if the feature breaks:

1. Storage: bound Session in an unbound Workspace → `ReviewWorkspace{bound:false, work_id: T}`
   when reviewing T and T's parent; absent once the Session completes or the
   Workspace ends; absent for a sibling Work.
2. Storage: Session bound to T in a Workspace bound to U → only U's bound row.
3. Storage: Sessions of T1 and T2 in one unbound Workspace, reviewed from their
   parent → one row, most recently bound wins.
4. Storage: the review hosts for T equal the unbound Workspaces of
   `machine_sessions(Some(T))` — guards the shared predicate.
5. Served read: landed T with retained pages and only an unbound host still
   returns `landed[].pages`, plus the live page in `pages`.
6. Swift: a `pages` row whose Workspace has no Work opens the reader instead of
   "This page is no longer available" (expected to pass with no production
   Swift change; if it does not, the fix belongs in `WorkReviewView.detail`).

## Slices (riskiest first)

1. Shared listed-Session fragments in `sessions.rs`; `machine_sessions` output
   and plan unchanged (existing plan test is the guard).
2. `hosted` arm, `bound` field, storage tests 1–4, plan check.
3. `ops::work::review` `live` filter, served-read test 5.
4. Swift test 6; docs: `docs/work.md#review-pages-and-landed-work`,
   `docs/server.md` `work.review` row, `docs/surfaces.md` owner rule — drop the
   "bound Workspaces only" limit.

## Delete — do not maintain

- Nothing is retired. `WorkReviewView.linkedOwner` must survive: direct links
  still name pages outside the bounded scratch walk.
- No `release/unreleased/` note: no upgrade step.

## Not in this change

- Retaining an unbound Workspace's pages at landing
  (`review_evidence::retain_from_checkout` copies from the Task's checkout
  only). Such a page leaves Review when its Session does.
- Review for the **Unbound Workspace** row itself (it shows Brief and Files).
- Labeling a row as hosted through a Session. The row already names its Work
  and branch.

Placement: stays under LOO-1270 where the Task sits.
