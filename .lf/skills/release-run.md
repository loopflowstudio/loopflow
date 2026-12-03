---
description: Cut a Loopflow release candidate or promote one through GitHub Actions.
diff_files: false
---
Use the version or candidate tag named in the request. Dispatch one operation
on `main`. `lf repo release run` does not release this repository.

```bash
gh workflow run release.yml --ref main -f candidate=X.Y.Z
gh workflow run release.yml --ref main -f promote=vX.Y.Z-rc.N
```

A candidate uses the newest successful `Packages (main)` build. To cut from a
specific commit on `main`, add `-f ref=SHA` to the candidate dispatch.

Take the run ID from the dispatch URL. If `gh` returns no URL, use
`gh run list --workflow release.yml --branch main --event workflow_dispatch --user LOGIN`
with the dispatching login and match the title and dispatch time.

```bash
gh run watch RUN_ID --exit-status
```

On success, read the exact `tag=` from the `plan` job log and report the URL
from `gh release view TAG --json url --jq .url`. If the run fails, report the
run URL and the failing step.
