# LOO-1223: Publish Loopflow releases from GitHub Actions

Move Loopflow's release pipeline out of the maintained cron host (`lf release run` + `scripts/publish_release.py`) and into one GitHub Actions workflow (`.github/workflows/release.yml`) plus a separate website deploy workflow (`.github/workflows/website-deploy.yml`).

No release PR lands before the build: the version comes from the workflow input (or daily cron candidate derivation), binaries and `Loopflow.app` stamp that version at build time, prerelease candidates ship to `preview`, and promoting a candidate rebuilds its exact commit as the real (`stable`) version.

## Findings from probing the repository and live APIs

- **crates.io publishing was already retired** in commit `606c13c2d7` (#1951, 2026-11-16): `rust/loopflow/Cargo.toml` sets `publish = false`, the seven internal crates are private path dependencies, and `.github/CI.md` specifies release verification without a crates.io stage. `release.yml` therefore has no crates.io job and needs no `CARGO_REGISTRY_TOKEN`.
- **Sparkle truncates at `-` and Apple requires numeric `CFBundleVersion`**: Sparkle's `SUStandardVersionComparator.m` stops splitting at the first `-` (`kDashType`), so `0.17.0-rc.1`, `0.17.0-rc.2`, and `0.17.0` would all compare equal if stamped directly into `CFBundleVersion` / `<sparkle:version>`. Apple's `CFBundleVersion` rule also requires strictly numeric components. A deterministic integer derived from the version (`bundle_version`) fixes both while staying strictly greater than already-installed `0.15.1` / `0.16.0` bundles.
- **`GITHUB_TOKEN` suppresses `on: release: [published]`**: Creating a GitHub Release with `GITHUB_TOKEN` does not fire `on: release` in other workflows, whereas `on: workflow_run` always fires when the upstream workflow completes (and runs as `main`, matching `main`-only protected environments with no PAT).
- **No tag ruleset exists on `loopflowstudio/loopflow`**: Live `gh api repos/{owner}/{repo}/rulesets` shows only the `main` branch ruleset (`id: 11018096`). Keeping all secret-bearing environments (`signing`, `release`, `website`) strictly `main`-only avoids opening a `tag v*` privilege escalation vector and keeps `scripts/check_actions_secrets.py` intact.
- **Hidden version/run-id couplings in current build code**:
  - `rust/loopflow/build.rs` currently panics when `LOOPFLOW_RELEASE_TAG` does not match `v{CARGO_PKG_VERSION}` and embeds `CARGO_PKG_VERSION` as `LOOPFLOW_BUILD_VERSION`.
  - `rust/loopflow/src/lf/commands/install/published.rs` (`rental_cli`) fetches `v{CARGO_PKG_VERSION}` instead of `v{BUILD_VERSION}`, and `newest_release` currently filters out `prerelease: true` (as does `release/install.sh`).
  - `.github/workflows/package-build.yml` sets `LOOPFLOW_MAIN_PACKAGE_RUN` whenever `inputs.revision != ''`, which would wrongly make release binaries download expiring CI artifacts for rentals unless gated on `inputs.release_tag == ''`.
- **Live GitHub state**: `signing` environment exists (`main`-only, holds the 5 Apple/notary secrets); `release` and `website` environments do not exist yet; a stray repository-level secret `DEPENDABOT_MERGE_TOKEN` is currently flagged by `scripts/check_actions_secrets.py`. The sole `regressed-in:` issue (`#1864`) is already closed; `v0.15.1` is still GitHub `Latest` while `v0.16.0` is live on `appcast-preview.xml` and `loopflow.studio/healthz`.

## Design decisions (made in headless mode; marked for review)

1. **Promoting a candidate rebuilds its exact commit with the final version** *(passed over: re-labeling candidate bytes without rebuilding)*.
   - `lf --version`, `Info.plist` inside the signed/notarized `Loopflow.app`, `lf install`'s `is_current()`, `rental_cli()`, and Sparkle's version comparison all depend on the version embedded inside signed, hashed artifacts. Re-labeling candidate files onto `v0.17.0` breaks `is_current()` and Sparkle into daily reinstall/update loops or ships a `stable` build that identifies itself as `-rc.N`.
   - Promoting passes `-f version=0.17.0 -f from=v0.17.0-rc.N` to `release.yml`, which verifies `from` is an ancestor of `origin/main` and runs the same pipeline on that exact commit (~15–20 min).

2. **Triggers: `workflow_dispatch` + daily `schedule` on `main`; no `push: tags` trigger** *(passed over: `push: tags: ['v*']` and manual-only without cron)*.
   - **Why `workflow_dispatch` instead of `push: tags`**: Creating the tag and GitHub Release *last* is only possible when the tag does not exist before the run. Running from `main` keeps `signing`, `release`, and `website` strictly `main`-only with zero tag-smuggling risk.
   - **Why daily `schedule` (`0 17 * * *` UTC)**: Replaces the Mac mini's daily 10:00 run by cutting the next prerelease candidate (`vX.Y.Z-rc.N`) only when new commits landed on green `main` since the last tag. Real versions (`vX.Y.Z`) are never cut unattended. Removing the 2-line `schedule:` block switches to manual-only if preferred.

3. **Shape A stream mapping, numeric `CFBundleVersion`, and retiring the 7-day soak / `regressed-in:` gate** *(passed over: carrying `regressed-in:` + 7-day automatic `Latest` promotion into CI)*.
   - **Candidates (`vX.Y.Z-rc.N`, GitHub `prerelease: true`)**: update `appcast-preview.xml` and `Loopflow-<version>.dmg` on R2; never touch `Loopflow-latest.dmg`, `appcast-stable.xml`, or GitHub's `Latest` marker; `lf install --preview` and `install.sh --channel preview` select the newest non-draft release (including prereleases).
   - **Real versions (`vX.Y.Z`, GitHub `prerelease: false`, `Latest`)**: update `Loopflow-<version>.dmg`, `Loopflow-latest.dmg`, `appcast-preview.xml`, and `appcast-stable.xml`; move GitHub's `Latest` marker; `lf install --stable` (default) and `install.sh` follow `releases/latest`.
   - **Soak and regressions**: Under shape A, candidates soak on `preview` until someone promotes one to `vX.Y.Z`, so the 7-day automatic soak and `regressed-in:` hold state machine are no longer needed (they retire when `lf release` is deleted in the follow-up task; fixes ship forward as `-rc.(N+1)` or a patch `vX.Y.(Z+1)`).
   - **Sparkle / macOS bundle version**: `CFBundleShortVersionString` carries the full version (`0.17.0-rc.1` or `0.17.0`); `CFBundleVersion` and `<sparkle:version>` carry the deterministic integer `((major * 1000 + minor) * 1000 + patch) * 1000 + stage`, where `stage = rc_num` (`1..=998`) for `-rc.N` and `999` for a final version (e.g. `0.17.0-rc.1` → `17000001`, `0.17.0-rc.2` → `17000002`, `0.17.0` → `17000999`). Strictly monotonic across all existing `0.15.1` / `0.16.0` installs, candidates, and finals.

4. **Website deploy triggered by `workflow_run` on `Release` completion + `workflow_dispatch`** *(passed over: `on: release: [published]` with a PAT or `tag v*` environment policy)*.
   - Keeps `website` environment `main`-only (`FLY_API_TOKEN` isolated from `signing` and `release`) and works with `GITHUB_TOKEN`-created releases. On candidate runs, `website-deploy.yml` checks `/healthz` against the latest non-prerelease release (`releases/latest`) and exits `unchanged` in ~10s without touching Fly.

5. **Trusted publishing / OIDC status**:
   - **GitHub Releases & tags**: built-in `GITHUB_TOKEN` (no PAT).
   - **crates.io**: retired (#1951); no token needed.
   - **Cloudflare R2**: S3 API has no native GitHub OIDC; uses bucket-scoped `R2_ACCOUNT_ID`, `R2_ACCESS_KEY_ID`, `R2_SECRET_ACCESS_KEY` in `release` environment.
   - **Fly.io**: no native GitHub OIDC without a third-party discharge service; uses app-scoped `fly tokens create deploy -a loopflow-website` as `FLY_API_TOKEN` in `website` environment.
   - **Apple signing/notarization & Sparkle EdDSA**: existing `signing` environment and `SPARKLE_ED_PRIVATE_KEY` in `release` environment.

## User-visible outcome

- **Releasing a candidate**: Running `gh workflow run release.yml --ref main -f version=0.17.0-rc.1` (or waiting for the daily schedule on green `main`) tests, builds all four native `lf` tarballs, builds/signs/notarizes `Loopflow.dmg`, uploads `Loopflow-0.17.0-rc.1.dmg` and signed `appcast-preview.xml` to R2, creates tag `v0.17.0-rc.1` and a prerelease GitHub Release with all 7 assets + generated notes, and smoke-tests public Linux installation in a clean container.
- **Promoting a real version**: Running `gh workflow run release.yml --ref main -f version=0.17.0 -f from=v0.17.0-rc.1` runs the same workflow on that exact commit, publishes `Loopflow-0.17.0.dmg`, `Loopflow-latest.dmg`, `appcast-preview.xml`, and `appcast-stable.xml`, creates tag `v0.17.0` and marks the GitHub Release `Latest` (with notes spanning the previous real release to `v0.17.0`), and triggers `website-deploy.yml` to deploy `v0.17.0` to Fly with `/healthz` proof and automatic rollback.
- **Early adopters (`preview`)**: `lf install --preview`, `install.sh --channel preview`, and Sparkle's `appcast-preview.xml` receive prerelease candidates as well as promoted real releases; `lf --version` reports `lf 0.17.0-rc.1` (and `lf 0.17.0` after promotion).
- **Default users (`stable`)**: `lf install`, `install.sh`, `Loopflow-latest.dmg`, `appcast-stable.xml`, and `loopflow.studio` only advance when a real version is promoted.
- **Failure recovery**: A failed job leaves no tag and no public GitHub Release; clicking **Re-run failed jobs** (or `gh run rerun <id> --failed`) resumes from the failed stage without rebuilding already-uploaded artifacts.

## Demo

After configuring the `release` and `website` environments on GitHub:

1. Cut a candidate:
   ```bash
   gh workflow run release.yml --ref main -f version=0.17.0-rc.1
   gh run watch
   ```
   Appears: prerelease `v0.17.0-rc.1` on GitHub Releases with 7 verified assets (`4 lf-*.tar.gz`, `Loopflow.dmg`, `install.sh`, `SHA256SUMS`); `https://downloads.loopflow.studio/appcast-preview.xml` serves `0.17.0-rc.1` (`sparkle:version` `17000001`); `https://downloads.loopflow.studio/appcast-stable.xml` and `/releases/latest` remain unchanged; `lf install --preview` installs `lf 0.17.0-rc.1`.

2. Promote that candidate to a real version:
   ```bash
   gh workflow run release.yml --ref main -f version=0.17.0 -f from=v0.17.0-rc.1
   gh run watch
   ```
   Appears: `v0.17.0` tagged at the exact same commit as `v0.17.0-rc.1`, marked `Latest` on GitHub Releases with notes since `v0.16.0`; R2 serves `Loopflow-0.17.0.dmg`, `Loopflow-latest.dmg`, and both `appcast-preview.xml` and `appcast-stable.xml` at `0.17.0` (`17000999`); `website-deploy.yml` automatically runs and `https://loopflow.studio/healthz` returns `{"status":"ok","release":"v0.17.0"}`.

## Acceptance check

Local headless verification (no cloud credentials or mutations required):

```bash
uv run pytest python/tests/test_ci_release.py python/tests/test_release_automation.py python/tests/test_workflow_secrets.py python/tests/test_bundle_version.py python/tests/test_build_provenance.py python/tests/test_install_script.py python/tests/test_release_publisher.py
cargo test -p loopflow --lib lf::commands::install::published::
cargo test -p loopflow --lib build_info::
grep -rhE 'uses: +[^. ]' .github/workflows | grep -vE '@[0-9a-f]{40}( |$)'
```

Expected: all Python and Rust tests pass (covering version parsing, candidate/promote planning, numeric `CFBundleVersion` monotonicity, `build.rs` tag-version stamping without bumping `Cargo.toml`, `preview` prerelease resolution in both `published.rs` and `install.sh`, `rental_cli` using `BUILD_VERSION`, `release.yml` + `website-deploy.yml` job/secret/ref invariants, and action SHA pinning), and the `grep` prints zero lines.

## Source of truth

- **Version & release identity**: The version argument passed to `release.yml` (or derived by `scripts/ci_release.py plan` from existing `v*` Git tags on `schedule`). `Cargo.toml` is no longer bumped per release.
- **Release state**: Git tags (`v*`) + GitHub Releases (`draft`, `prerelease`, `Latest` marker) + R2 `downloads` bucket (`Loopflow-<version>.dmg`, `Loopflow-latest.dmg`, `appcast-preview.xml`, `appcast-stable.xml`).
- **Bundle version formula**: `bundle_version(version)` defined in `scripts/bundle_version.py` and mirrored in `rust/loopflow/src/lf/commands/install/published.rs`, tested against identical vectors in both Python and Rust.

## Affected surfaces and consumers

| Surface / file | Change |
|---|---|
| `rust/loopflow/build.rs` | Accept `LOOPFLOW_RELEASE_TAG` (`vX.Y.Z` or `vX.Y.Z-rc.N`) independently of `CARGO_PKG_VERSION`; embed its version as `LOOPFLOW_BUILD_VERSION` and `LOOPFLOW_VERSION_LINE` (still requiring `LOOPFLOW_BUILD_PROVENANCE=release`, clean tree, and zero unmerged migrations). Also detect a `v*` tag on `HEAD` without requiring `CARGO_PKG_VERSION` match. |
| `rust/loopflow/src/lf/commands/install/published.rs` | `Stream::Preview` (`newest_release`) selects newest non-draft release *including* `prerelease: true`; `rental_cli()` and HTTP `user_agent` use `crate::build_info::BUILD_VERSION`; `has_release_app()` compares `CFBundleVersion` against `bundle_version(version)`. |
| `rust/loopflow/src/lf/navigation.rs` | Emit `crate::build_info::BUILD_VERSION` for `"version"`. |
| `rust/loopflow/src/lf/commands/install.rs` | Keep `CandidateIdentity` accurate when `BUILD_VERSION` differs from `CARGO_PKG_VERSION`. |
| `release/install.sh` | `--channel preview` selects the newest non-draft GitHub Release including prereleases (`draft: false`, regardless of `prerelease`); continues verifying `SHA256SUMS` and promoting via `lf install promote`. |
| `scripts/bundle_version.py` | Add deterministic numeric `bundle_version(version)` and stamp `CFBundleShortVersionString = version`, `CFBundleVersion = bundle_version(version)`. |
| `scripts/ci_release.py` *(new)* | Self-contained, unit-tested helper invoked by `release.yml` with subcommands: `plan` (validate version, resolve commit/ancestor check, derive next `-rc.N` on cron, compute `previous_tag`), `stage` (verify 4 tarballs + DMG + `install.sh`, write `SHA256SUMS`, run fresh-container Linux preflight), `publish-r2` (upload `Loopflow-<version>.dmg`, `appcast-preview.xml`, and for finals `Loopflow-latest.dmg` + read-back check + `appcast-stable.xml`), `notes` (combine `release/unreleased/DECISIONS.md` if present with GitHub `releases/generate-notes` from `previous_tag` to `commit`), and `verify` (verify published GitHub Release assets, R2 downloads + appcast EdDSA signatures, and run container `install.sh` smoke test). |
| `scripts/release_install_smoke.py` | Support both `x86_64-unknown-linux-gnu` (GitHub `ubuntu-latest`) and `aarch64-unknown-linux-gnu` (existing cron host default), preserving existing tests. |
| `.github/workflows/package-build.yml` | Set `LOOPFLOW_MAIN_PACKAGE_RUN` only when `inputs.release_tag == ''`; add optional `run_acceptance` input (default `true`, set `false` by `release.yml` since its `test` job runs acceptance before building). |
| `.github/workflows/release.yml` | Full release workflow: `plan` → `test` → `build` (`package-build.yml`) → `sign` (`macos-26`, `signing` env) → `publish` (`ubuntu-latest`, `release` env) → `github-release` (`ubuntu-latest`, `permissions: contents: write`, draft→upload→verify→finalize→public smoke). |
| `.github/workflows/website-deploy.yml` *(new)* | Triggered by `workflow_run` (`Release` completed on `main`) and `workflow_dispatch` (optional `tag`); uses `website` env (`FLY_API_TOKEN`), checks out verified `origin/main`-ancestor release tag, calls `scripts/deploy_website.py --tag "$TAG"`. |
| `scripts/check_actions_secrets.py` & `python/tests/test_workflow_secrets.py` | Keep `main`-only rule across all secret-bearing environments (`signing`, `release`, `website`); add structural assertions for `release.yml` and `website-deploy.yml`. |
| `python/tests/test_release_automation.py` | Update tests from old credential-free `release.yml` / absent `website-deploy.yml` contract to the new CI release + website-deploy contract. |
| `release/README.md`, `.github/CI.md`, `release/SCHEDULE.md` | Document the GitHub Actions release pipeline, shape A streams/promotion, protected environments (`signing`, `release`, `website`), and outside-the-repo cutover steps. |
| **Must keep working untouched** | `main-packages.yml` (`dev` stream), `notarization-check.yml`, `swift/LoopflowMac/AppUpdater.swift` (Sparkle feed URLs unchanged: `appcast-preview.xml` and `appcast-stable.xml`), `scripts/deploy_website.py` (reused directly by `website-deploy.yml`), `scripts/publish_release.py` and `rust/loopflow-execution/src/ops/release.rs` (kept until follow-up deletion task). |

## Absent and error states

- **Invalid version or duplicate tag**: `plan` fails fast before any build/sign runner starts (e.g. rejects non-`X.Y.Z` / `X.Y.Z-rc.N`, `rc.0`, `rc.999+`, or an already-existing `v<version>` tag on `origin`).
- **Unmerged commit in `from` input**: `plan` runs `git merge-base --is-ancestor "$COMMIT" origin/main` and fails closed before `test`/`build`/`sign`.
- **No new commits on daily `schedule` (or red/in-progress CI on `main`)**: `plan` outputs `should_release=false`, prints the reason to `$GITHUB_STEP_SUMMARY`, and exits 0; downstream jobs skip cleanly without signing or publishing.
- **Unmerged migration or stale third-party notices**: `test` fails on `check_migrations.py` / `third_party.py check` before any build or signing job runs.
- **Notarization or R2 transient failure**: Job fails before `github-release` runs; no tag and no GitHub Release exist; **Re-run failed jobs** retries only the failed job and downstream stages using the already-built artifacts.
- **Partial `github-release` failure**: Release is created as `--draft` first (creating no Git tag), all 7 assets are uploaded with `--clobber` and verified, and only then flipped `--draft=false` (creating the tag atomically). Rerunning `github-release` resumes an existing draft or succeeds cleanly if already published with matching digests.
- **Website deploy on a candidate run or unhealthy Fly deploy**: On candidates, `deploy_website.py` sees `/healthz` already matches the latest real release and exits `unchanged`. On real releases, failed deploy or `/healthz` mismatch triggers `deploy_website.py`'s existing rollback to `previous_image` and fails `website-deploy.yml` without affecting the published GitHub Release or R2 downloads.
- **Missing GitHub environment before merge**: Environments `release` and `website` must be created with `main`-only policies *before* running the workflows (`check_actions_secrets.py` catches missing or open environments).

## Operational boundary

- **Pipeline runtime**: ~20–30 minutes end-to-end (`test` ~8m, `build` 4-way parallel ~12m, `sign` + Apple notarization ~10m, `publish` + `github-release` + container smoke ~3m); bounded by per-job `timeout-minutes` (`15` / `40` / `60` / `20` / `20`).
- **Concurrency**: `release.yml` serializes runs with `concurrency: { group: release, cancel-in-progress: false }` so concurrent manual + scheduled runs cannot interleave R2 appcast writes; `website-deploy.yml` uses `concurrency: { group: website-deploy, cancel-in-progress: false }`.
- **Artifact integrity**: `publish` hashes the exact downloaded bytes of all 6 deliverables into `SHA256SUMS` and passes the exact 7-file `release-bundle` artifact to `github-release`; `verify` reads back public R2 + GitHub URLs and validates SHA-256 + EdDSA signatures + container install.
- **Artifact retention**: Workflow artifacts use 14-day retention so failed jobs can be retried days later if Apple notarization has an outage.

## Security and privacy

- **Privilege separation across three `main`-only protected environments**:
  - `signing`: Apple Developer ID certificate + notary credentials (existing; shared with `main-packages.yml` and `notarization-check.yml`).
  - `release`: Cloudflare R2 (`downloads` bucket) + `SPARKLE_ED_PRIVATE_KEY`.
  - `website`: `FLY_API_TOKEN` (scoped deploy token for `loopflow-website`).
  - `test`, `build`, and `github-release` read **no** custom secrets; `github-release` receives minimal `permissions: { contents: write }` on `GITHUB_TOKEN` only.
- **Supply-chain controls**:
  - Every third-party action in `release.yml` and `website-deploy.yml` is pinned to a 40-char commit SHA (`superfly/flyctl-actions/setup-flyctl@98172f70657cb3e15db199af139be99bd3e61200` + existing pinned SHAs).
  - Workflow-level `permissions: {}` (least privilege; granted per job).
  - No untrusted input interpolated directly into shell commands: every workflow input (`version`, `from`, `tag`) is passed via `env:` and validated strictly against allowlist regexes in Python before use.
  - Both `release.yml` and `website-deploy.yml` verify target commits are ancestors of `origin/main`.
  - Downloaded public URLs in `verify` never receive any credentials.
- **Security review**: **Run `lf security-review` before delivery** (this change directly introduces release publishing credentials, signing/notarization, Sparkle EdDSA signing, R2 uploads, and Fly deployment in GitHub Actions).

## Exclusions

- Deleting `lf release`, `rust/loopflow-execution/src/ops/release.rs`, `scripts/publish_release.py`, `scripts/bootstrap-cron-host.sh`, and `release/CRON_HOST.md` (explicitly deferred to a follow-up task after `release.yml` has published a release).
- Other repositories (`etude`, `manabot`, `kata`).
- crates.io publishing (already retired in #1951).
- Changing `Packages (main)` / `lf install --dev` or Sparkle's client-side Swift code (`AppUpdater.swift` already reads `appcast-preview.xml` and `appcast-stable.xml`).

## What goes

- **Removed / replaced in this Task**:
  - Old credential-free 19-line `.github/workflows/release.yml` (replaced by full release workflow).
  - Outdated assertions in `python/tests/test_release_automation.py` asserting that `release.yml` holds no secrets and `website-deploy.yml` does not exist (replaced by assertions for the new CI release + website-deploy contract).
  - `CARGO_PKG_VERSION == LOOPFLOW_RELEASE_TAG` requirement in `rust/loopflow/build.rs`.
  - `!release.prerelease` exclusion in `Stream::Preview` (`rust/loopflow/src/lf/commands/install/published.rs` and `release/install.sh`).
- **Must survive**:
  - `scripts/publish_release.py`, `scripts/deploy_website.py`, `scripts/bootstrap-cron-host.sh`, `rust/loopflow-execution/src/ops/release.rs`, and all their tests (until the follow-up deletion task).
  - `main-packages.yml`, `notarization-check.yml`, `AppUpdater.swift`, and `lf install --dev` / `--preview` / `--stable` upgrade paths from already-installed `v0.15.x` / `v0.16.x` binaries.

## Passes

### Pass 1 — Version stamping, numeric `CFBundleVersion`, and Shape A `preview` resolution
Proves the riskiest technical assumption first: that binaries and `Loopflow.app` stamp an arbitrary release/candidate version (`0.17.0-rc.1`, `0.17.0`) without bumping `Cargo.toml`, that `CFBundleVersion` is strictly numeric and monotonic for Sparkle + `notarytool` + `is_current()`, and that `preview` installs prerelease candidates across both `lf install` and `release/install.sh`.
- Update `rust/loopflow/build.rs`, `rust/loopflow/src/build_info.rs`, `rust/loopflow/src/lf/navigation.rs`, `rust/loopflow/src/lf/commands/install/published.rs`, `scripts/bundle_version.py`, `release/install.sh`, and `scripts/release_install_smoke.py`.
- Fix `LOOPFLOW_MAIN_PACKAGE_RUN` guard in `.github/workflows/package-build.yml`.
- Add/update tests in `python/tests/test_build_provenance.py`, `python/tests/test_bundle_version.py`, `python/tests/test_install_script.py`, and `rust/loopflow/src/lf/commands/install/published.rs`.
- **Shows**: `LOOPFLOW_BUILD_PROVENANCE=release LOOPFLOW_RELEASE_TAG=v0.17.0-rc.1` compiles a clean binary reporting `lf 0.17.0-rc.1` whose `rental_cli` targets `v0.17.0-rc.1`; `bundle_version` orders `0.16.0 < 17000001 < 17000002 < 17000999`; `newest_release` and `install.sh --channel preview` select `v0.17.0-rc.1`.

### Pass 2 — `scripts/ci_release.py` and full unit tests
Build the deterministic Python driver for `release.yml` (`plan`, `stage`, `publish-r2`, `notes`, `verify`), covering candidate vs promotion semantics, `origin/main` ancestry checks, `previous_tag` selection for notes, R2 + Sparkle EdDSA appcast generation/verification, and draft→finalize GitHub Release idempotency.
- Create `scripts/ci_release.py` and `python/tests/test_ci_release.py` (mocking external `gh`/R2/Docker boundaries only).
- **Shows**: Every subcommand works end-to-end against realistic fixtures, including candidate cutting, candidate promotion (exact commit, notes since previous real tag, stable DMG + both appcasts), cron no-op when no commits landed, and rerun recovery.

### Pass 3 — `.github/workflows/release.yml`, `.github/workflows/website-deploy.yml`, security tests, and docs
Wire the workflows with SHA-pinned actions, `main`-only protected environments, least-privilege permissions, and updated documentation.
- Replace `.github/workflows/release.yml`; add `.github/workflows/website-deploy.yml`; update `.github/workflows/package-build.yml` (`run_acceptance` input).
- Update `python/tests/test_release_automation.py` and `python/tests/test_workflow_secrets.py`.
- Update `release/README.md`, `.github/CI.md`, and `release/SCHEDULE.md` (including outside-the-repo setup and host-retirement steps).
- Run `lf security-review` and the full local acceptance check.

## Outside-the-repository steps

### Before first `release.yml` run (GitHub Admin)
1. Create `release` environment (`main`-only branch policy) and copy `R2_ACCOUNT_ID`, `R2_ACCESS_KEY_ID`, `R2_SECRET_ACCESS_KEY`, `SPARKLE_ED_PRIVATE_KEY` from Doppler `loopflow`/`prd` via pipe (never printing values).
2. Create `website` environment (`main`-only branch policy) and set `FLY_API_TOKEN` (scoped `fly tokens create deploy -a loopflow-website`).
3. Delete stray repository-level secret `DEPENDABOT_MERGE_TOKEN` (currently flagged by `check_actions_secrets.py`).
4. Confirm `uv run python scripts/check_actions_secrets.py` exits 0 with no output.

### After first real release ships from GitHub Actions (Cron Host & Doppler retirement)
1. On the maintained release host: remove the `loopflow.cron.infrastructure.release-run` LaunchAgent (`launchctl bootout` + delete plist, or Linux `# loopflow:infrastructure:release-run` crontab line) while keeping `telemetry-daily` if desired; remove host-local `loopflow-release-publisher` once `lf release` is deleted.
2. In Doppler `loopflow`/`prd`: delete `CARGO_REGISTRY_TOKEN` (and revoke on crates.io). Keep signing/R2/Sparkle/Fly secrets in Doppler only as rotation backups (matching `.github/CI.md`), and remove any dedicated release-only Keychain/CLI credentials on the Mac mini.

## Done when

- Dispatching `release.yml` on `main` with a candidate version (`0.17.0-rc.1`) or real version (`0.17.0`, optionally `-f from=v0.17.0-rc.1`) runs test → build → sign → R2/appcast publish → tag & GitHub Release → public install smoke with no release PR and no cron host.
- Promoting a candidate rebuilds its exact `main` commit with the final version, advances `Loopflow-latest.dmg`, `appcast-stable.xml`, and GitHub `Latest`, and automatically triggers `website-deploy.yml` to deploy that exact tag to Fly with `/healthz` proof and rollback protection.
- `lf install --preview` and `install.sh --channel preview` install prerelease candidates; `lf install --stable` and `install.sh` install only promoted real versions; Sparkle sees strictly increasing numeric `CFBundleVersion` from `0.15.1`/`0.16.0` through `-rc.N` to final `X.Y.Z`.
- Every release credential lives in a `main`-only protected environment (`signing`, `release`, `website`), every workflow action is commit-pinned, `test_workflow_secrets.py` and the local acceptance suite pass, and `lf security-review` is clean.
