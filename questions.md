# Open questions — 20d976

## Assumed, reversible

1. **The CLI error stops naming the Task.** `lf work complete LOO-12` prints
   `Error: PR #1979 has not merged; merge it or abandon the Task`. Assumed fine because the command
   takes one identifier and the PR number is the new fact. The alternative is one sentence that
   names the Task as a possessive (`LOO-12's pull request has not merged; …`), which puts the Task
   in the Desktop Notice twice (title, then identifier).

2. **Abandoned and Publishing rows get their own sentence too.** The brief names only the
   unpublished Working row. The same match covers the other two phases, and the local store has two
   open Tasks whose active PR row is Abandoned and would be told to merge a closed PR. Implementation
   should confirm with the table test that an Abandoned active row on an open Task reaches
   `completion_refusal`; if it cannot, drop that arm.

3. **"Publish and merge one" for a Working row.** Assumed the person's way forward is to publish.
   Releasing the Workspace also clears an unpublished row (`release_task_workspace_in`), so a Task
   with nothing to deliver has a third way out that the sentence does not mention.

## Genuinely open, not decided here

4. **A queued leaf completion is reported as a failure.** For a leaf with an unmerged PR,
   `task_complete` queues the request and returns the refusal; the Task completes when the merge is
   observed. Desktop shows `couldn't be completed`, and the sentence says `merge it or abandon the
   Task` without saying completion will follow. Whether that should read as "will complete when PR
   #N merges" is a product question about queued completion, larger than wording. Not filed.
