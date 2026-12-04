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

Before any final, resolve the source commit the notes should cover. For
promotion, use the candidate's commit. For a direct final, pass the same SHA
to `lf release-notes VERSION SHA` and to the workflow's source-commit input
if it has one. Check that the range the notes skill reports ends at the
chosen source commit before landing the notes.

Write or update `release/vX.Y.Z/NOTES.md` on a branch from the remote default
branch, in a separate checkout from `lf wt create` so the checkout the
request came from keeps its branch and edits; remove that checkout once the
notes land. Keep existing edits to the notes and confirm that any existing notes cover the
selected commit. For a new release, make any changes `release/README.md`
calls for in a release commit, such as updating a manifest version or
regenerating a file. Commit those changes with the notes and any inbox
deletions, run `lf land`, and verify the changes reached the remote default
branch before starting the final. If the workflow builds the release commit,
use the landed commit for the final run. If editing a published release,
land the notes and update its body with
`gh release edit TAG --notes-file release/TAG/NOTES.md`.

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
