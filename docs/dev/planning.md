# Planning

## Words

| Word | Meaning |
| --- | --- |
| **plan** | A repository's Work tree, links, comments, and memory |
| **Work** | A node in the plan, identified by a stable Work ID and placed under a parent Work. The repository is the root. |
| **Project** | A tracker container linked to Work. During the schema transition, the legacy Project row still supplies a destination for tracker actions. |
| **tracker** | External issue system (Linear or Asana) — never "bridge" or "planning provider" |
| **carrier** | Hub-sync transport carrying plan records between Machines |
| **hub** | Machine that exchanges the repository's plan with spokes and contacts the tracker |
| **unsent** | Local plan fields awaiting hub acknowledgement |
| **action** | Outbound tracker write queued in `tracker_actions` |
| **event** | Inbound tracker update |

## Invariants

- Planning mutations never signal processes, delete checkouts, or move a Task's Graph cursor. Finishing Work ends its standing Run without changing that cursor or the execution history.
- An explicit Project request creates the tracker Project synchronously. Wave bootstrap, refresh, and issue delivery use existing links.
- On lost tracker replies, record uncertainty rather than matching by title; rate-limit cooldowns pause the Home's Linear queue cleanly.
- Store code never imports tracker types; all planning field writes go through `sqlite/planning_write.rs`.

Work owns its identity. Tracker links carry external IDs and optional ticket
identifiers. New filings use a bare UUID stamped at filing time. Linear uses
that UUID for the issue ID and Asana stores it as the task's external GID. A
Machine discovering the item through the tracker recovers the same Work ID.
The stamp distinguishes new filings from earlier tracker items, which keep
their existing `task_` identities. Repeated imports and ticket changes preserve
the Work ID.

The planning writer saves the linked Project's summary, description, status, and
rank on its Work. Its tracker name, slug, and URL belong to the WorkLink.
A completed tracker Project leaves its Work addressable by name until the Work
records its ending. For Linear, the summary maps to `description` and the full
description maps to `content`. `parse_project_document` preserves earlier
`## KRs`, `## Metric targets`, and `workflow:` sections when the description changes.

## Shared plan through a hub

Each Machine is its own hub by default. Spokes send pages through `plan.apply`
with increasing sender sequences and read `plan.changes` with a separate
hub-assigned cursor. The hub assigns plan order and deduplicates replays in the
transaction that saves the receipt. Every Plan Sync read and write, including
the `plan.watch` notification, checks that the store's planning epoch
(`plan_epoch.protocol_version`) matches the build's `PLAN_PROTOCOL_VERSION`.
Pages and repository cursors carry the same version on the wire. A mismatch
refuses the operation before any row, cursor, staged page, or receipt changes.
Ordinary store opens and diagnostic carrier reads stay permissive. Rebinding a
checkout to another repository ID resets that path's hub carrier cursor while
preserving per-channel `plan_unsent` field edits and frozen `plan_outgoing`
retry pages. An import in flight for the previous ID cannot commit its cursor
after that reset. When a checkout has a hub carrier, local writes to
earlier-plan records queue in `plan_unsent` under their owning record's plan,
while selected-channel reads (`plan_unsent`, `sync_status`, `hub_delivery`,
`plan_sync_repositories`, and upload staging) filter through
`in_selected_channel`. On bind-back to the same hub, `exchange_pages` drains
any frozen `plan_outgoing` page before the initial `pull(since: None)`, and
`import_hub_page` applies `ImportFields::FirstRead` so queued field edits
survive the hub read and upload on the next send while unrelated hub fields
and untouched records still pull in. Naming a new hub, switching hubs, or
clearing the hub clears `plan_unsent` and frozen `plan_outgoing.page` rows for
the checkout's plans (keeping `plan_outgoing.seq` monotonic) so first join
takes the hub's copy.

If the hub can't read tracker settings or determine which Machine handles the
tracker, `plan.apply` returns `unavailable`. The spoke retries the whole page
with the same sequence. Repositories without a tracker still sync. Personal
uploads skip the lookup.

`lf machine hub sync`, `lf work move`, `lf ssh`, `lf run --pool/--rent`, and
spoke `lf work link sync` request an explicit hub sync. `Handle::sync` starts
a 5-second timer for the hub's first answer before queueing the request. This
covers time behind a background `tick()`, connection setup, and the first RPC. If the
caller times out before the worker starts the request, the worker drops it
without dialing. Once the hub answers, subsequent RPCs in that exchange keep
their 5-second per-request deadline so multi-page catch-up completes.

When the hub handles the tracker, it commits a linked Task's new title, tracker
action, and receipt together. Replay returns the receipt without queuing another
action. Tracker confirmation comes later.

The [Hub protocol](../../rust/loopflow-model/src/plan.rs) carries `Work`,
`WorkLink`, `WorkSetting`, `WorkMemory`, and `Comment` records. The Personal
channel also carries `UsageHourlyRollup`. Each record has a `kind`, an `id`,
and typed `fields`. Ingress validates every record before applying the page.
A mismatched ID or field kind, an empty field list, or a repeated field
rejects the page with the offending kind and ID. Stateful conflicts such as
a cycle or a name collision produce a per-record `not_taken` receipt. Comments
accept UUIDs and decimal Asana story IDs.
Parent and memory owner fields carry Work IDs, including the root ID for
repository memory. WorkLink carries the external binding. Moving a link
keeps its ID, while relinking records the old link's removal and creates a new
one. Work carries the planned branch, last published pull request (including
`merged_at` when merged), and optional follow-up or revert link (`follows`). Checkout
paths, checked-out branches, pins, and pending completion requests stay on the
Machine that holds them.

A named Work at the same address adopts the hub's ID. The spoke ends its former
Work with a successor and moves open children, memory, settings, pins, and
links in the import transaction. Running Graphs keep their Task IDs. The Wave
row carries the address and retirement for released readers and foreign keys
during the schema transition.

## Tracker sync

A drain pass starts up to 20 sends or readbacks across four owners at a time.
The drain confirms an acknowledged field edit before ingesting the returned Task
or Project, so tracker formatting is accepted as the current value. Follow-up
edits to a newly created item use the accepted tracker values as their baselines.
Issue creation takes its Project from the closest ancestor with a link to that
tracker. A delta that confirms this Project preserves local nesting. A known
remote parent issue takes precedence over Project placement.

Desktop planning rows carry the direct Work parent, nearest named Work, and
effective links. The link's owning Work and tracker identify the reorder
group. When there is no Project link, the nearest named Work or repository
root supplies that group.

`lf work link sync <WORK>` opens an existing store only. If the store is
absent, sync reports missing credentials or a missing Task without creating
`loopflow.db` or dialing the Machine server. If the repository has no local
tracker, sync resolves locally without requiring a running server. On a hub
with a configured tracker, the CLI delegates to the local Machine server over
the Unix socket (`tracker.sync`, target `Work`) and refuses if the server is
stopped (no in-process CLI fallback). Served `work.link.sync` runs the same
server-side sync directly without self-dialing the socket. On a spoke, the CLI
runs `plan.sync`, forwards `lf work link sync` to the hub over SSH (where the
hub delegates to its Machine server), and runs `plan.sync` again. If the hub's
store lacks the Work, sync uses the same `fetch_from_tracker` path as `lf run`.
Linear registers the repository when it saves the issue. Asana requires a
locally saved Task.

After `lf work create --run`, the CLI requests `tracker.sync` (target `Claim`)
only where this Machine carries the tracker. If the server is unavailable,
the CLI logs a warning and leaves queued actions for the next server pass.
Served `work.create` runs `sync_claim` in `after_reply`. Both paths fetch the
default Git branch afterward, even without a tracker.

Linear sync reads the Team delta and drains pending saves. If the Work links
a Linear Project, it also scans that Project. Inventory pages hold up to 250
issues and pick up manual reorders. The delta carries edits, comments,
completions, and moves. A tracker event or an exact read confirms removal.

Each tracker shares a pooled HTTP client with a 5-second connect timeout and a
15-second timeout per request. The request timeout applies separately to each
page of a scan, and explicit or background tracker syncs (`lf work link sync`,
`watch_trackers`, `check_directory`) keep this 15-second
per-request timeout and 20-attempt pass budget.

Short planning saves (`sync_after_save` for `create` without `--run`, `update`,
`complete`, `abandon`, `reopen`, `unassign`, `steer`) and CLI `lf work claim`
still make one tracker delivery attempt from the calling CLI process with a
5-second total budget, shared with assignee lookup and across compound
commands (`--wave <new>`, `--children`). Because these cross-process callers
and concurrent server tasks can rotate single-use OAuth refresh tokens against
the same store, `planning_refresh_lock` stays in place. A send cut at that
deadline stays `sent` with `request timed out` so a later pass reconciles the
lost reply, and `report_pending` emits one line when the saved owner is still
unconfirmed. Served commands answer before deferred delivery runs and do not
emit the CLI pending line.
Single-Task display reads fall back to saved planning after 5 seconds.
Credential resolution has its own 5-second deadline.

`tracker_actions.error` clears whenever an action advances: on a new send
attempt (`attempt_tracker_action`), a successful lost-reply look
(`look_tracker_action` with `error = None`), a rebase onto newer tracker state
(`rebase_tracker_action`), or confirmation (`resolve_tracker_action(Confirmed)`).
A failed look on a `sent` row records its failure text in the same
`look_tracker_action` write, and `tracker_action_error` writes only to open
(`queued`, `sent`) rows. An additive upgrade migration clears historical errors
left on `confirmed` rows.
