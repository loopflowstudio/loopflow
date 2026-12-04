---
description: Cut a candidate, promote one, or cut a final through GitHub Actions.
diff_files: false
---
Use the version or candidate tag named in the request. Dispatch one operation
on `main`. `lf repo release run` does not release this repository.

```bash
gh workflow run release.yml --ref main -f candidate=X.Y.Z
gh workflow run release.yml --ref main -f promote=vX.Y.Z-rc.N
gh workflow run release.yml --ref main -f final=X.Y.Z -f ref=SHA
```

The `candidate` and `final` inputs use the newest successful `Packages (main)`
build by default. Pass `-f ref=SHA` to cut from a specific commit on `main`.
For an urgent fix, pass its SHA so the final includes it even if the dev build
is still running.

Take the run ID from the dispatch URL. If `gh` returns no URL, use
`gh run list --workflow release.yml --branch main --event workflow_dispatch --user LOGIN`
with the dispatching login and match the title and dispatch time.

```bash
gh run watch RUN_ID --exit-status
```

On success, run `gh run view RUN_ID` and read `TAG from SHA` under
`ANNOTATIONS`. Report that commit and the URL from
`gh release view TAG --json url --jq .url`. If the run fails, report the run
URL and the failing step.
