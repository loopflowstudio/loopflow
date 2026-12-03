# LOO-1223 release security review

The read-only settings check on 2026-12-03 found that `release` and `website`
did not exist and the repository still held `DEPENDABOT_MERGE_TOKEN`. A job
naming a missing environment creates it open. Before merge, configure both
environments for `main` only, add their scoped credentials, remove the
repository secret, and rerun `uv run python scripts/check_actions_secrets.py`.
Retire the old release schedule on the host before merge.

The source checks and credential paths in the proposed workflows:

- The release planner receives dispatch strings through the environment. It
  parses the tag grammar and resolves the selected commit on `origin/main`.
  The signing job and artifact builds consume the same planned SHA.
- A successful promotion can start the website deploy. The deploy takes the
  current stable tag, checks its commit against `origin/main`, and verifies
  the exact Linux CLI archive before generating the command reference. The
  Fly token is passed only to Fly subprocesses within the deploy step.
- The protected jobs read named environment secrets. Only the publication job
  has release write permission. Checkout does not persist its tokens.
- Draft publication checks the exact artifact set and GitHub's asset digests.
  Reruns verify public asset identity before writing any pointers. Appcast
  signing checks against the packaged commit's public key. Read-back verifies
  the public bytes and the EdDSA signature, and only the smoke inputs enter
  the installer container.

Workflow syntax, action pins, and the workflow secret tests passed locally.
Publisher fixtures cover invalid inputs, draft and asset interruptions,
retries after publication, digest and signature mismatches, and a late retry
after preview moved. Apple notarization, the public installer smoke, and Fly
are exercised by the first hosted candidate and promotion.
