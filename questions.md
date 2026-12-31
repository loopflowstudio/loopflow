# Open questions

## Assumed: `lf work diff --head` shows `.lf/` again

The brief says to remove the `head.is_some()` inference. Taken literally, any
commit comparison through `workspace.*` lists tracked `.lf/` changes again,
which reverses the CLI half of #2502. That fixes the oddity recorded in 9cae70
(on a clean tree, `head: null` listed a Flow edit and `head: "head"` did not).
Anyone who came to rely on `--head` hiding `.lf/` in the last day loses it.

## Assumed: `head` stays on `workspace.changes` / `workspace.diff`

After this change no Desktop or Mobile caller sets `head`; only
`lf work diff --head` does (in the CLI since #1814). Kept because it is a
documented command. Alternative not taken: delete `head` and `--head`
together, which would also remove the `fixed` branches in `inventory`,
`untracked` and `scratch`, and the "commit comparison cannot include a draft"
error. Free on the wire since the revision bumps anyway. Worth deciding
before implementation if nobody uses `--head`.

## Assumed: Whole file is not drawn without a live checkout

`WorkSourceView` reads `workspace.file.read` at a revision, which needs a
Workspace. Rather than add a third Session read here, the pinned pane omits
**Whole file** and **Workspace changes** when the checkout is gone. Follow-up
`session.turn_file` would close it.

## Assumed: a new result type, not `WorkspaceChangesSnapshot`

Reusing it would mean sending `commits: []`, `scratch: []` and
`committed: true` for a snapshot pair that has no such layers. Costs one
small Swift type and a row mapping in `WorkChangesView`.

## Assumed: no stop counts on turn files

`WorkspaceChangedFile.changes` (diff stops) is not read by the Desktop Changes
pane, so `SessionTurnFile` leaves it out. Add it if Mobile ever opens a turn
in its Changes panel.

## Assumed: old saved turn pins degrade to Workspace changes

A pin persisted before this build has no Session in it. Decoding it as a
plain Changes target loses the pin but restores the window. Not verified:
whether `WorkVisitLog` already drops a visit that fails to decode, which would
make the `try?` unnecessary.

## To check while implementing

- `key.machineId` optionality in `WorkSessionDeckView`, and whether an
  existing Codable Session address type can replace the three loose fields on
  `ViewAddress.Turn`.
- Whether `checkouts(for:including:)` has any caller left that needs the
  `including` branch.
- `git diff --numstat -z` rename records (`added\tremoved\t\0old\0new\0`)
  against a path with a tab or newline.
