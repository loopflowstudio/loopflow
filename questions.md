# Open questions — 56ab82

1. **Two Works, one unbound Workspace.** Assumed: one row per page, owned by
   the Work whose listed Session bound most recently. Alternatives: the Work
   nearest the reviewed root, or a row per Work (needs a client page identity
   that includes the Work). Zero such Workspaces exist on this Machine today,
   so the cheap rule was taken.

2. **Which Sessions host.** Assumed: the Sessions `machine.state` lists under
   the Work (open with an unended agent, or dormant). Consequence: a headless
   Session's page leaves Review when its agent exits, though its transcript and
   Chat card can still be opened from finished Sessions. Widening to every
   open Session (`completed_at IS NULL`) would list 3 pairs instead of 1 on
   this store and keep pages until the Session is closed, at the price of a
   second definition of "Session under a Work".

3. **Brief says "and its DTO".** Assumed no wire shape change is needed:
   `ReviewPageRow.work_id` already carries the owner and both clients read it
   that way. If a client should distinguish Session-hosted rows, that is a new
   required field plus fixtures in both languages.
