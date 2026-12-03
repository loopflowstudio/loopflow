# Open review items for LOO-1223

Reversible choices made in headless kickoff (captured in `scratch/plan.md` for review):

1. **Daily cron candidate cadence (`schedule: '0 17 * * *'`)**: Kept an unattended daily schedule cutting `-rc.N` candidates when new commits land on green `main` (never cutting real versions unattended). Easy to remove if manual-only candidates are preferred.
2. **`workflow_dispatch` + `schedule` on `main` (no `push: tags: ['v*']`)**: Keeps tag + GitHub Release creation strictly last and keeps `signing`, `release`, and `website` environments `main`-only without requiring a new GitHub tag ruleset. If pushing a `v*` tag directly is desired later, add a GitHub tag ruleset for `v*` first.
3. **`website-deploy.yml` triggered by `workflow_run` (`Release`) + `workflow_dispatch`**: Works with `GITHUB_TOKEN`-created releases (which suppress `on: release: [published]`) and keeps `website` `main`-only.
4. **Numeric `CFBundleVersion` formula**: `((major * 1000 + minor) * 1000 + patch) * 1000 + stage` (`rc.N` -> `N`, final -> `999`) so Sparkle and Apple notarization handle `-rc.N` → final monotonically while staying above existing `0.15.1` / `0.16.0` installs.
5. **Retiring 7-day soak and `regressed-in:` gate under shape A**: Candidates soak on `preview` until explicitly promoted; real versions become `Latest` immediately on publish.
