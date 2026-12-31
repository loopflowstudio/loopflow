# 24ab2c — assumptions and resolved probes

## Resolved during kickoff

- **`parent` base_commit equality:** Verified in
  `rust/loopflow-storage/src/sqlite/children.rs` (`TASK_JOINS` / `TASK_SELECT`)
  that `store.task()` already reads `COALESCE(c.base_commit, '')` from
  `workspaces`, not `tasks.base_commit`. Probed `~/.lf/loopflow.db`: 90 live
  bound Workspaces, 0 empty `workspaces.base_commit`. Reading `parent` from
  `WorkspaceRecord.base_commit` matches existing behavior identically.
- **Ordering with `03042e`:** Confirmed `03042e` is already completed and
  merged (`ef45c9e01c`, PR #2434). `ChangesScope` and its `.ambiguous` state
  are deleted in this Task rather than deferred.
- **Remote CLI seam (`lf work diff` across Machines):** Verified
  `Read::WorkspaceList` routes `OnWork` via `PeerRead`, and `workspace.diff` /
  `workspace.changes` route `OnMachine` via `explicit_peer` (`Request` over
  SSH, identical to `workspace.file.read`), with `send_as` automatically using
  `request.upload` for large escaped drafts.

## Headless choices made (reversible)

1. **Replace, not add.** Retires `work.diff` / `work.changes` in protocol 66
   instead of keeping duplicate endpoints (follows protocol 63/65 for files).
2. **No identity echoed on diff replies.** `WorkspaceChangesSnapshot` and
   `WorkspaceDiffSnapshot` drop `work_id` and `identifier` without adding
   `workspace_id`. No Swift reader consumes them; scripts parsing `lf work diff
   --json` lose those two keys.
3. **`.changes(checkout: WorkspaceAddress?, turn:)`, not `machineId` plus an
   optional `workspace`, and not a field on `ViewAddress.Turn`.** (Concept
   review, plan stage.) One optional address has two states; two optional
   halves have four, and the half-set one kept `ChangesScope`'s per-Machine
   guess alive inside `resolve`. Persisted pre-66 targets with only `machineId`
   decode to `checkout: nil`. Switching Workspace in the dropdown drops the
   pinned turn.
4. **Unbound Workspace/Session pages gain Changes in `CompanionMode`.**
   `CompanionMode.modes(for: nil)` becomes `[.brief, .changes, .files]` so
   **Open in Changes** has a mode on unbound pages. Line notes stay Work-only
   (disabled when `pageOwner(files, asking:)` is `nil`).
5. **`lf work diff <ID>` with multiple live Workspaces on one Machine.** Keeps
   first-live-Workspace selection. Probed `~/.lf/loopflow.db` at concept
   review: 109 live Workspaces, 19 unbound, 0 Works with two live Workspaces,
   0 Workspaces outside their Work's repository. No real case; the
   home-repository ordering idea waits in the plan's `## Deferred findings`.
6. **Expired turn snapshots.** Keeps Git's `rev-parse` error message rather
   than inventing a new error reason code in this Task.
7. **One CLI path for `lf work diff`.** (Concept review.) Always `route_to` +
   `workspace.ls` + `workspace.diff`, local or remote, instead of a local-store
   branch beside a remote one. `file_context` / `file_store` go; pager and
   `--difftool` take cwd from `Workspace.path`.
8. **Turn cards read from the chat's existing `files` address on Desktop.**
   (Concept review; replaces the kickoff rule "never falls back to another
   checkout of `work`".) `checkouts(for: session)` already means "own live
   Workspace, else the Work's" for pages and completions. A turn interval is
   two commit OIDs, so a sibling checkout of the same repository returns the
   same patch and a foreign one fails loudly. Mobile's planned fallback to
   `row?.workspace` is then the same rule, not an exception. To undo: gate
   `readPatch` on `presentation.status.value.workspaceId` being live.
9. **CLI routing during a move (pass 1).** The existing Read::read_with
   already calls route_to on workspace.ls. Read::read_with_source retains the
   Machine that actually answered it, so the CLI avoids resolving ownership
   twice and carries that same Machine into the next Workspace read. Local
   terminal output uses Git's pager at Workspace.path. Remote terminal output
   prints directly because the path belongs to the peer.
10. **Work-filtered listings (pass 1).** Filter live Workspaces by work_id in
    SQLite before loading delivery and Run facts. Preserve ORDER BY branch,
    path and first-result selection.
11. **SwiftPM target boundary (pass 2).** Moved the Mobile placement helpers
    and remote tests forward because SwiftPM compiles them alongside Desktop.
    The iOS application views belong to the Xcode target and stay in pass 3.
    Files and Changes share the Workspace picker and clear the other mode’s
    saved target on a pick so a stale file or pinned turn cannot undo it.
12. **Session listing (pass 3).** SessionWorkspace has a Machine and display
    path but no ID. Expose the existing summary membership as required-nullable
    workspace.id in protocol 66. Keep its Machine with it in TaskSession as
    WorkspaceAddress so a headless sheet never guesses the host from Work.
13. **Ready preview (pass 3).** MobileReadyView also opens a Session chat.
    It already has a SessionStatus and hosting Machine, so it uses the same
    turn reader as Work panels. A known Machine with no Session address and
    no unique checkout gets no disclosure. TaskSession is a local projection,
    so its two tests now construct it directly instead of maintaining a second
    JSON shape.
14. **Desktop capture (pass 4).** Reused the reconnect transcript and fixture patch on a fully unbound Session page. The two binding cases in WorkCompanionTests cover routing from a Work page and the Session page. Temporarily selected only the affected snapshot scenes for headless verification, then restored both full scene lists before committing.
15. **Saved Changes visits (compress).** Let Swift encode the local checkout as a WorkspaceAddress alongside the turn. Keep decoding this branch’s flat machineId/workspace pair and pre-66 Machine-only visits. This removes a hand-written encoder for every target without changing server payloads.
16. **Upgrade proof.** The test creates and retains a live Task checkout, so require a nonempty Workspace ID. A null ID is valid only for a display path outside a live Workspace.
17. **Prompt inventory (compress).** Keep the prompt’s path order, layer labels and patch limits. Only Changes needs history, scratch paths and per-file counts. The CLI test no longer passes stdin through Read because Workspace diffs have no argv equivalent. Draft input stays in lf work diff.
