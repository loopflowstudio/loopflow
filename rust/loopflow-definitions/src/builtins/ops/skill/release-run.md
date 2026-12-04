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

Before any final, resolve the commit that will ship. For a direct final,
pass the same commit SHA to `lf release-notes VERSION SHA` and the workflow's
source-commit input if it has one. For promotion, use the candidate's commit.
Check the range the notes skill reports against the commit you intend to
ship. If they differ, resolve the mismatch before landing the notes.

Write or update `release/vX.Y.Z/NOTES.md` on a branch from the remote default
branch. Keep existing edits and confirm that any existing notes cover the
selected commit. Commit the notes and any inbox deletions, run `lf land`,
and verify the notes reached the remote default branch before starting the
final. If editing a published release, land the notes and update its body
with `gh release edit TAG --notes-file release/TAG/NOTES.md`.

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
