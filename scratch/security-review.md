# LOO-1223 release security review

The read-only settings check on 2026-12-03 found that `release` and `website`
did not exist and the repository still held `DEPENDABOT_MERGE_TOKEN`. A job
naming a missing environment creates it open. Before merge, configure both
environments for `main` only, add their scoped credentials, remove the
repository secret, and rerun `uv run python scripts/check_actions_secrets.py`.
Retire the old release schedule on the host before merge.

The source checks and credential paths in the proposed workflows:

- The release planner receives dispatch strings through the environment. It
  parses the tag grammar and checks the selected commit against `origin/main`.
  It resolves a candidate's `ref` to a SHA or uses `actions: read` to find the
  newest successful `Packages (main)` run. The shared app signing job and
  artifact builds consume the planned SHA.
- A final deploys its own tag after publication and verification.
  Manual dispatch requires a tag. The deploy checks the tag's commit
  against `origin/main` and verifies the exact Linux CLI archive before
  generating the command reference. The Fly token is passed only to Fly
  subprocesses within the deploy step.
- The shared app build and website deploy name the environments that supply
  their secrets. The settings check audits those reads in the receiving jobs.
  Only the publication job has release write permission.
- Draft staging verifies all seven GitHub asset digests and uses only the
  GitHub token. A fresh dispatch can replace a stale draft. Publication
  verifies the DMG signature against the packaged commit's public key, makes
  the GitHub Release public, then writes the appcasts to R2. Each enclosure
  points to the DMG on that release. Retries verify GitHub asset identity
  before writing a feed. Read-back checks public bytes and EdDSA signatures.
  The installer's read-only mount holds the verified installer, Linux package
  and smoke script.

Workflow syntax, action pins, and the workflow secret tests passed locally.
Publisher fixtures cover invalid inputs, draft and asset interruptions, fresh
dispatches after a draft fails, retries after publication, digest and signature
mismatches, and a late retry after preview moved. The first hosted candidate
and promotion exercise Apple notarization, the public installer smoke, and Fly.
