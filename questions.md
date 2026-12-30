# Open questions — 56ab82

1. **Two Works, one unbound Workspace.** Assumed: within the reviewed `subtree`,
   emit one row per Workspace owned by the Work whose listed Session bound most
   recently (`COALESCE(bound_at, created_at) DESC, id DESC`). Consequence:
   reviewing child `T1` alone still lists the page under `T1` (matching `T1`'s
   Chat card), while reviewing a common ancestor picks the most recently bound
   Work so `(machine, workspace, path)` never collides client-side. Alternatives:
   rank globally across all Works (would drop `T1`'s page from `T1`'s own Review
   while its Chat card still opens it under `T1`), or emit a row per Work
   (needs a client page identity that includes `WorkId`). Zero such Workspaces
   exist on this Machine today.

2. **Which Sessions host.** Assumed: the SQL candidate set of `machine_sessions`
   (open with an unended agent, or dormant interactive Session that `machine.state`
   lists under the Work), with no OS PID probe inside `work.review`. Consequence:
   a headless Session's page leaves Review when its agent exits (`agent_ended_at`
   set), and a crashed Session without `agent_ended_at` stays listed until
   reconciled/closed (0 such rows on this store today). Alternative: widen to
   every open Session (`completed_at IS NULL`), which would introduce a second
   definition of "Session under a Work", or add OS PID probing to `work.review`
   (complicates SQL tie-breaking and adds OS calls to a pure DB+scratch read).

3. **Brief says "and its DTO".** Assumed no wire shape change is needed:
   `ReviewPageRow.work_id` already carries the owner, `workspace_id` already
   resolves unbound Workspaces in `workspace.file.read`, and both Swift clients
   use `listed?.work`. Adding a hosted-by-Session flag would require a new
   required wire field and fixture updates across Rust and Swift with no UI
   consumer.

4. **Mobile un-listed sibling links.** Assumed out of scope: listed unbound-Workspace
   pages work on Mobile via `listed?.work`, while direct-linked un-listed sibling
   pages still fall back to `MobileWorkList.reviewOwner` (bound Workspaces only)
   because Mobile's `MobileWorkList` does not carry unbound Workspaces.

5. **Repository Sessions host nothing.** Assumed: a host is a Session listed under
   a Task or Wave (`COALESCE(task_id, wave_id)`), exactly as `machine.state` lists
   it. Repository-scoped Sessions have neither column set and are
   `unbound_sessions` on the wire, so their `repo` Workspace pages stay out of
   every Review (real case: 7 compiled pages in `lucaisawesome-ac8c7555/repo`).
   Alternative: list Repository Sessions under their Repository Work in
   `machine_sessions` first — a `machine.state` change, kept as a separate outcome.

6. **Review fixture.** Reused the fixture repository as the unbound Workspace
   and wrote the HTML directly, just as the retained-page fixture does. The
   adjacent Review test already runs `lf page build` and checks source exclusion
   and title extraction. The retention case checks served and CLI results.
