Read when the change touches `.github/workflows/` or the actions they pin.

Draft PRs defer the matrix. To exercise a workflow edit, publish the branch and
mark its PR ready with `lf pr submit`. Watch the run with
`gh run watch <run id> --exit-status`.

- `pull_request` runs use the PR's workflow files. Workflows with
  `workflow_dispatch` also run from a branch:
  `gh workflow run architecture-drift.yml --ref <branch>` only reads and
  uploads a report.
- Not reachable before merge: `main-packages.yml`, `package-build.yml`,
  `macos-main.yml` and `release.yml`. They run from `main` or a release tag,
  sign with the Developer ID certificate or publish. Dispatching
  `main-packages.yml` from a branch would publish a dev package; don't.
- `gh run view <id> --log | grep 'Download action repository'` lists the
  commit each job fetched for every action.
- A pin is right when `gh api repos/<owner>/<action>/commits/<tag> --jq .sha`
  prints it. `actionlint` (Homebrew) checks the workflow files locally.
