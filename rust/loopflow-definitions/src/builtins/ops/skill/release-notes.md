---
description: Write release notes for a version from what shipped.
diff_files: false
---
Write `release/vX.Y.Z/NOTES.md` in this checkout. Take a version and an
optional commit, as in `lf release-notes X.Y.Z SHA`. Draft locally and leave
committing, landing, and publishing to the caller.

## Resolve the range

Refresh tags and the remote default branch. For version `X.Y.Z`, end at its
published final tag, then try the newest `vX.Y.Z-rc.N` in numeric order, then
the supplied commit, then the default branch tip. If a supplied commit
conflicts with the selected tag, stop and report the mismatch.
Start at the closest earlier final version on the target's first-parent
history, skipping prereleases. For the first release, use the full history
through the target. Say which range you used in your reply.

## Read what shipped

- Use `git log --first-parent` to account for the whole range. Use the PR
  numbers and merge commits in that log to match metadata from
  `gh pr list` and `gh pr view`. Page through large ranges and resolve
  missing matches individually. Merge dates help find PRs, but the
  commit range decides which ones shipped. Read PR bodies and diffs to
  understand important changes and reconcile reversals within the range.
- Match PRs to their Loopflow Tasks using links in PR bodies and
  `lf task list --closed --json`. Bound the list by date with `--since`,
  follow each `next` with `--after`, and read relevant Tasks with
  `lf task status <ID> --json`. Use Tasks for decisions and rollout context.
  If the Task store is unavailable or empty, use the Git and GitHub history.
- Read the prior `release/TAG/NOTES.md` or `gh release view TAG` for the
  project's voice and structure. Use the current range for shipped claims.
- Find files added under `release/unreleased/` in the range that exist at
  its end. Read their contents at the target commit. Fold their operational
  guidance into the notes, retaining commands and prerequisites. Once the
  notes are written, delete the absorbed files from the checkout if they
  still match the released content and have no later history or local edits.
  Leave newer or edited files in place and mention them in your reply.

## Write the notes

Start with `# vX.Y.Z`. Tell readers in a few sentences what makes this
release worth upgrading to. Group changes by what people can do now.
Open each theme with what changed, then give concrete details and links to
the PRs behind the claims. Describe the behavior at the end of the range.
Use **Operational notes** for migration, compatibility, or upgrade steps
and **Small changes** for minor fixes worth calling out. Keep the prose
plain and skip internal churn with no release impact.

Write the finished Markdown directly to `release/vX.Y.Z/NOTES.md` and
report the file and range.
