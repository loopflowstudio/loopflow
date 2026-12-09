---
description: Cut a release through the repository's workflow.
diff_files: false
---
Read `release/README.md` and `.github/workflows/release*.yml` for how this
repository releases. Use their triggers, input names, default branch, tag
format, and retry instructions. If they provide no way to run the requested
release, report what is missing.

## Choose what ships

Take the version and operation from the request, as in
`lf release-run 'ship 0.17.0'`. Check existing tags, published releases,
and recent workflow runs before starting. With no version, propose one from
what merged since the last final. Ask for confirmation interactively.
When headless, report the proposed version and stop before dispatching.

Where the repository offers candidates, shipping means promoting the newest
published candidate for that version. If there is none, start a candidate
and use its planned commit to draft notes while it builds. Read that commit
from the workflow's planning output. Wait for the candidate to succeed and
verify its tag resolves to that commit before promoting. Use a direct final
where the repository or request calls for it.

## Land the notes

Before any final, create a separate checkout from the remote default branch
with `lf worktree create`. Use the candidate's commit for promotion or pin the
source commit for a direct final. Confirm existing notes cover that commit.
To draft or update them, run `lf release-notes VERSION SHA`, preserve edits,
and check that the reported range ends at the selected SHA.

For a new release, include any prep that `release/README.md` requires, such
as updating a manifest version. Commit the prep, notes and inbox deletions
together. Run `env -u LF_AS lf land` in the notes checkout so the notes land
as their own PR, not the Task you may be running in, and verify they reached
the remote default branch.
If the workflow builds the release commit, use the landed commit. Otherwise,
for a direct final with a source-commit input, pass the SHA used to draft the notes.
For a published release, update the body from the landed notes with
`gh release edit TAG --notes-file release/TAG/NOTES.md`. Remove the notes
checkout when finished.

## Start and watch the run

For a dispatch workflow, use `gh workflow run` with the documented ref and
inputs. Take the run ID from the returned URL. If there is no URL, use
`gh run list --workflow WORKFLOW --branch BRANCH --event workflow_dispatch --user LOGIN`
with the dispatching login. Match the expected run title and dispatch
timestamp using `--json databaseId,displayTitle,createdAt,url`. Allow for
registration delay. If the run is ambiguous, report the matches instead of
dispatching again.

Watch with `gh run watch ID --exit-status` using the explicit ID so it works
without a TTY. On success, verify the published tag and its commit, and report
the tag, commit, and URL from Git and `gh release view TAG --json url`. On
failure, report the run URL and failing step. On retry, inspect the existing
run and release and follow the repository's retry instructions.
