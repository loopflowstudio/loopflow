---
requires: optional version input in message text (patch|minor|major|vX.Y.Z)
produces: RELEASE_NOTES.md, tagged release
diff_files: false
---
Cut a release end to end with one command.

## Input & run

`lf skill release-run <version>` takes `patch`, `minor`, `major`, or an exact `vX.Y.Z` / `X.Y.Z` (default: `patch`). Never pick a version not in the request or Wave config. `minor` cuts from current `main` with notes covering the cycle since the preceding `.0` tag; `patch` covers only changes since the last patch.

```bash
lf repo release run <version>
```

That reads the git range, bumps manifests and generates `RELEASE_NOTES.md` (archiving to `release/v<version>/NOTES.md` and promoting `release/unreleased/`), lands the release PR, builds under a provisional candidate ref, prepares/signs publisher artifacts, tags only after workflow and publisher prep succeed, waits for completion, and for `github-release` targets advances `stable` to the newest release ≥ 7 days old with no `regressed-in:v<version>` GitHub issue (leaving `stable` put if issues can't be read). Targets live under `release.targets` in `.lf/config.yaml` (credential-free builds/smoke tests in the workflow; signing/publishing/secrets in the publisher).

```bash
lf repo release regress v0.15.3 "Sessions lose their name"  # file regression (labels regressed-in:v<version>)
lf repo release issues v0.15.3                              # inspect regressions holding a release
lf repo release promote --dry-run                           # preview stable promotion
lf repo release promote                                     # move stable outside a run
```

## Re-entry (fail closed)

`lf release run` resumes an existing release PR or incomplete latest tag. Never bump the version to escape a failed build, late migration, or interrupted publish — fix with another commit under the same version.

Process death does not make generated release state temporary. Re-entry picks up:
- provisional `release-candidate/<target>/<tag>/<commit>` refs
- generated `prepare-<target>-<tag>-<commit>` and `publish-<target>-<tag>` branch/worktree pairs
- exact prepared files at `.lf/releases/<tag>/<commit>-<workflow-run-id>`

Before creating, reusing, or removing any of these, the command inspects target, tag, source commit, workflow run, path/ref, Git cleanliness/registration, and stage lease, following **observe → classify → converge or refuse**. Under the exact stage lease it reuses or replaces only matching inactive state. Mismatched, dirty, differently registered, or live-owned state fails closed: it reports what it found and changes nothing.

You must not manually remove a stale generated worktree, ref, or artifact directory as a workaround.

When data is missing (tags, `gh` auth, workflows), report the exact command that failed and what to run. Put repo release conventions in `.lf/config.yaml` or scripts; override this skill only when release judgment itself differs.
