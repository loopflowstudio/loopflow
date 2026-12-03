---
requires: a reviewable change
produces: a ready PR prepared for manual merge
---
Prepare the current change for the reviewer's merge click.

Check the outcome wanted, the diff and what was run against it, and fix clear
readiness gaps. Put the decisions that shaped the change, what a run showed,
and checks that can only run after merge in the PR copy. Leave unrelated work
out.

Run `lf pr submit`. It stages, syncs, creates or updates the PR, and marks it
ready, keeping reviewers and assignees. It writes
the PR copy itself; pass a title or body only to override on purpose, then
read the PR for claims the work doesn't back.

When reviewers are named, run `lf pr request-review -r <login>` (or
`-r <org/team>`); don't infer reviewers from assignees. `lf pr reviews` shows
requests and submitted reviews.

On a conflict, repair it here with `lf sync` and retry. Report real errors, and
say so when unsure whether an external step happened.

Return the PR and any blocker. Stop at the merge click: don't enable
auto-merge, merge, or advance a Task's Graph.
