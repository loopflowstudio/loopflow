`lf work unassign <WORK>` now stops running Flows, landing watches, and live
bound Sessions, commits and pushes uncommitted changes to `origin/<branch>`,
removes the local worktree and local branch, and returns the Task to
`unstarted` (leaving only its remote branch and any open GitHub PR).

If a Task unassigned on an older build still holds a local checkout or primary
Run on this Machine, run `lf work unassign <WORK>` again to push and release
it.
