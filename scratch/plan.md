# LOO-1223: Publish Loopflow releases from GitHub Actions

A release becomes a run of one workflow, `.github/workflows/release.yml`, started by hand on `main`. The Git tag is the version; binaries and `Loopflow.app` stamp it at build time; no release PR lands first. Candidates (`vX.Y.Z-rc.N`, GitHub prerelease) feed `preview`; promoting a candidate rebuilds its exact commit as `vX.Y.Z`, which feeds `stable`. The website deploys from a separate workflow after a real version publishes.

The host path (`lf release run` on the cron host + `scripts/publish_release.py`) stops publishing in this change: its publisher moves into the workflow, and its schedule leaves the host. The `lf release` command and `ops/release.rs` stay until the follow-up Task deletes them (the brief's fence).

## Review targets

What the next concept review must find true. Targets 1 and 6 held in the 2026-12-03 build review (`scratch/concept-review.html`) and are dropped; they are pass 1's, and the acceptance-check greps keep them.

1. **Promotion is unspellable wrong.** `release.yml` takes exactly one of `candidate=X.Y.Z` (main's head as the next `vX.Y.Z-rc.N`, N counted from tags) or `promote=vX.Y.Z-rc.N` (that commit rebuilt as `vX.Y.Z`). No free `version` + `from` pair; no direct final. Both inputs accept an optional leading `v`.
2. **No timer.** No `schedule:` in `release.yml`; `release-run` is gone from `scripts/bootstrap-cron-host.sh`; no cron branch or version derivation in the planner.
3. **One publisher.** `scripts/publish_release.py` is deleted; its R2 upload, appcast signing, checksum and public-verify functions live in `scripts/ci_release.py`; the host-only parts (receipts, repair stages, host check, promote, soak) are gone with it. `.lf/config.yaml` keeps `release:` `workflow`/`verify`/`prepare` and drops the `publisher` lines (decision A).
4. **Notes from GitHub only.** One `generate-notes` call: a candidate since the previous tag, a real version since the previous real version. No `release/unreleased/DECISIONS.md` read; `release/vX.Y.Z/` ends at `v0.16.0`.
5. **One tag grammar.** The planner is the only code that validates a release tag (bounds included). `build.rs` strips the `v` and trusts `LOOPFLOW_RELEASE_TAG` or `git describe --match 'v[0-9]*'`; `bundle_version.py` reads one variable (the `RELEASE_TAG` fallback goes with `publish_release.py`).
6. **Pointers move last, and the docs promise what the order keeps.** Order: (`Loopflow-<version>.dmg` to R2) → GitHub Release draft → 7 assets → verify → public → appcast(s) → for finals `Loopflow-latest.dmg`. Every stream always names a complete, verified release; a failed run can leave the app's updater one version behind `lf install` until rerun, and a rerun finishes. The public read-back and container smoke are checks after publication, not gates (`release/README.md` says so now).

## Decisions

Settled in kickoff and confirmed by the concept review:

- **Promotion rebuilds the candidate's commit with the final version** (passed over: re-labeling candidate bytes). The version is inside signed bytes: `lf --version`, `Info.plist`, `is_current()`, `rental_cli()`, Sparkle.
- **Triggers: `workflow_dispatch` on `main` only.** No `push: tags` (the tag is created by the run, not before it), so `signing`, `release` and `website` stay `main`-only; no tag ruleset exists on the repo and none is needed.
- **Streams under shape A, derived from GitHub flags, no stored pointer.** Candidates: `Loopflow-<version>.dmg`, `appcast-preview.xml`, GitHub prerelease. Real versions: additionally `Loopflow-latest.dmg`, `appcast-stable.xml`, GitHub `Latest`. `lf install --preview` / `install.sh --channel preview` = newest non-draft release including prereleases; `--stable` / default = `releases/latest`. The 7-day soak and `regressed-in:` gate retire: candidates soak on `preview` until promoted; fixes ship forward as the next `-rc.N`.
- **`CFBundleVersion` / `<sparkle:version>` is numeric**: `((major*1000 + minor)*1000 + patch)*1000 + stage`, `stage` = N for `-rc.N` (1..=998), 999 for a final (`0.17.0-rc.1` → `17000001`, `0.17.0` → `17000999`). Sparkle stops comparing at `-` and Apple requires numeric components. `CFBundleShortVersionString` carries the full version.
- **Website: `website-deploy.yml` on `workflow_run` (`Release` completed, guarded on `conclusion == success`) + `workflow_dispatch`.** `GITHUB_TOKEN`-created releases don't fire `on: release`. On candidates it sees `/healthz` already at `releases/latest` and exits unchanged.
- **Credentials**: GitHub Releases via `GITHUB_TOKEN`; crates.io already retired (#1951, `publish = false`); R2 and Fly have no native GitHub OIDC, so bucket-scoped R2 keys + `SPARKLE_ED_PRIVATE_KEY` live in `release`, an app-scoped `FLY_API_TOKEN` in `website`, Apple in the existing `signing`. All three `main`-only.

Taken from the concept review in this headless run, **for ship-review** (each is the review's recommendation; alternative named):

- **A. The host publisher and schedule go in this change** (Q1; alternative: leave them broken in the tree for the follow-up). Pass 3's new `release.yml` breaks `lf release run` regardless: it dispatches `release.yml -f tag=…` from a release branch, which the new inputs and `main`-only environments refuse, *after* merging a version-bump PR. The brief's fence ("Deleting `lf release`") is kept: the command and `ops/release.rs` stay. What leaves is the publisher script and cron entry, which the brief did not name. Note: deleting `.lf/config.yaml`'s whole `release:` block is worse than trimming it — with no targets, `ops/release.rs:645` falls back to `default_release_target` (completion `Tag`, auto-detected manifests), which would bump and tag. Keep the block's `workflow`/`verify`/`prepare` and drop the `publisher` lines, so a stray `lf release run` fails at dispatch; the real guard is removing the host's crontab line **before merge**.
- **B. Always candidate, then promote** (Q2; alternative: a direct-final input for urgent fixes, ~25 min instead of ~50). Input names are what people script against, so this is the hardest to change later.
- **C. Notes are generated, edited on GitHub** (Q3; alternative: a real version takes a notes file as input).
- **D. No daily candidate** (Q4; alternative: keep the timer). Matches the 2026-12-03 release-shape direction ("nightlies are separate dated builds, not numbered releases"). Preview moves when someone cuts a candidate; daily builds stay `lf install --dev`.

Known and accepted: an installed 0.16.0 on `preview` skips prereleases in `lf install` (its own `newest_release` filters them) until 0.17.0; its Desktop app sees candidates through Sparkle and brings the new `lf` with it.

## Live state probed at kickoff

- `signing` environment exists (`main`-only, 5 Apple/notary secrets); `release` and `website` do not exist yet.
- Repository-level secret `DEPENDABOT_MERGE_TOKEN` is flagged by `scripts/check_actions_secrets.py`.
- `v0.15.1` is still GitHub `Latest`; `v0.16.0` is on `appcast-preview.xml` and `loopflow.studio/healthz`. The only `regressed-in:` issue (#1864) is closed.
- Hidden couplings to fix: `rust/loopflow/build.rs` panics unless `LOOPFLOW_RELEASE_TAG == v{CARGO_PKG_VERSION}`; `published.rs` `rental_cli` fetches `v{CARGO_PKG_VERSION}` and `newest_release` drops prereleases (so does `release/install.sh`); `package-build.yml` sets `LOOPFLOW_MAIN_PACKAGE_RUN` whenever `inputs.revision != ''`, which must also require `inputs.release_tag == ''`.

## Shape of the workflow

`release.yml`, `concurrency: release` (no cancel), workflow `permissions: {}`, every action pinned to a 40-char SHA, inputs passed via `env:` and validated in Python:

1. `plan` — validate the one input; resolve commit (`main` head, or the candidate tag's commit, checked as an `origin/main` ancestor); compute version, tag, `prerelease`, previous tag for notes.
2. `test` — acceptance, `check_migrations.py`, `third_party.py check`.
3. `build` — `package-build.yml` with `release_tag` (four `lf` tarballs; `run_acceptance: false`).
4. `sign` — `macos-26`, `signing` env: build, sign, notarize the DMG with the stamped version.
5. `publish` — `release` env + `contents: write`: upload `Loopflow-<version>.dmg`; create the draft GitHub Release, upload 7 assets (4 tarballs, `Loopflow.dmg`, `install.sh`, `SHA256SUMS`) with `--clobber`, verify digests, flip public (creates the tag); then sign and write the appcast(s) and, for finals, `Loopflow-latest.dmg`; read back public URLs, EdDSA signatures, container `install.sh` smoke. Each step is idempotent so "Re-run failed jobs" finishes a partial run.

Whether `publish` is one job holding both R2 secrets and `contents: write`, or splits at the Release boundary, is for pass 3 to settle against target 7; splitting needs the draft step before the appcast step either way.

## Passes

### Pass 1 — The tag is the version

Built in `67cd70fdce`. Both preview installers choose by GitHub's `published_at`. The pinned Sparkle 2.10.1 comparator ordered `0.15.1 < 0.16.0 < 17000001 < 17000002 < 17000999`.

### Build review (2026-12-03), settled

- **Failure promise** (plan's "Review before Pass 2"): the planned order is right; the promise was wrong. No order across GitHub and R2 keeps every install still. Target 6 now carries the promise that can be kept; `release/README.md` updated in this realign.
- **R2 DMG copies — kept, for ship-review.** The review recommends dropping `Loopflow-<version>.dmg` and `Loopflow-latest.dmg` from R2: the appcast enclosure would point at `https://github.com/loopflowstudio/loopflow/releases/download/<tag>/Loopflow.dmg`, the website button at GitHub's latest-download URL, and Cloudflare would redirect the old `Loopflow-latest.dmg` path. That revisits the brief's line "It does what the host publisher does today: … R2 uploads", so this headless run keeps the fence: pass 2 moves `_upload_dmg` as planned. Dropping the copies later is a deletion in `ci_release.py` plus two website links and a Cloudflare rule. Surfaced as the first question for ship-review (`scratch/questions.md` 5).
- **"candidate"/"promote" named two ideas.** The release keeps the words (they are the workflow inputs). The install sections of `release/README.md` now say "downloaded build" and "switch" (done in this realign). Renaming `CandidateIdentity` and ~300 uses under `rust/loopflow/src/lf/commands/install/` is deferred (below).
- **Apple version formats:** `0.17.0-rc.1` short version and an eight-digit `CFBundleVersion` are outside Apple's documented shapes; notarization's reaction is unverified. Signing runs before anything is public, so the first candidate run answers it with nothing published. Deferred to that run.
- Checked fine: `git describe` with both lightweight tags on one commit picks `v0.17.0` in either creation order.

### Pass 2 — `scripts/ci_release.py` from the moved publisher
Move `publish_release.py`'s R2/appcast/checksum/verify functions into `ci_release.py` (`plan`, `stage`, `publish`, `verify`); delete `publish_release.py`, its host-only stages and tests; `plan` implements the `candidate`/`promote` inputs with optional `v` (target 1) and owns the tag grammar, so `build.rs`'s `release_version` check and `bundle_version.py`'s `RELEASE_TAG` fallback go (target 5); notes are one `generate-notes` call (target 4); ordering per target 6. Tests mock only `gh`, R2 and Docker.
- **Shows**: candidate cut (rc.N counted), promotion (same commit, notes since previous real tag, stable DMG + both appcasts), rerun after each failure point leaves installs unmoved and then finishes.

### Pass 3 — Workflows, host retirement, docs
Replace `release.yml` (targets 1, 2); add `website-deploy.yml`; `run_acceptance` input on `package-build.yml`; remove `release-run` from `bootstrap-cron-host.sh` and the `publisher` lines from `.lf/config.yaml` (decision A); update `test_release_automation.py` (drop host-publisher tests) and `test_workflow_secrets.py`; update `website/main.py` `llms.txt` release-notes link from `RELEASE_NOTES.md` to GitHub Releases; reconcile the docs written up front against the shipped implementation; run `lf security-review` and the acceptance check.

## Docs written up front

(`release/README.md` failure promise and install wording corrected in the build-review realign.)

- `release/README.md`
- `.github/CI.md`
- `release/SCHEDULE.md`
- `release/CRON_HOST.md`
- `docs/getting-started.md`
- `README.md`

## Acceptance check

```bash
uv run pytest python/tests/test_ci_release.py python/tests/test_release_automation.py python/tests/test_workflow_secrets.py python/tests/test_bundle_version.py python/tests/test_build_provenance.py python/tests/test_install_script.py
cargo test -p loopflow --lib lf::commands::install::published::
cargo test -p loopflow --lib build_info::
grep -rhE 'uses: +[^. ]' .github/workflows | grep -vE '@[0-9a-f]{40}( |$)'   # prints nothing
grep -rn 'CARGO_PKG_VERSION' rust --include='*.rs' | grep -v '/tests/'      # only build.rs / build identity
```

## Demo

After the `release` and `website` environments exist:

```bash
gh workflow run release.yml --ref main -f candidate=0.17.0 && gh run watch
```
Prerelease `v0.17.0-rc.1` with 7 assets; `appcast-preview.xml` serves `0.17.0-rc.1` (`17000001`); `appcast-stable.xml` and `/releases/latest` unchanged; `lf install --preview` installs `lf 0.17.0-rc.1`.

```bash
gh workflow run release.yml --ref main -f promote=v0.17.0-rc.1 && gh run watch
```
`v0.17.0` at the same commit, `Latest`, notes since `v0.16.0`; R2 serves `Loopflow-0.17.0.dmg`, `Loopflow-latest.dmg` and both appcasts at `17000999`; `website-deploy.yml` runs and `loopflow.studio/healthz` reports `v0.17.0`.

## Outside the repository

Before merge:
1. Remove the host's `release-run` LaunchAgent (`loopflow.cron.infrastructure.release-run`) or crontab line; keep `telemetry-daily`.
2. Create `release` (`main`-only) with `R2_ACCOUNT_ID`, `R2_ACCESS_KEY_ID`, `R2_SECRET_ACCESS_KEY`, `SPARKLE_ED_PRIVATE_KEY` piped from Doppler `loopflow`/`prd`.
3. Create `website` (`main`-only) with `FLY_API_TOKEN` from `fly tokens create deploy -a loopflow-website`.
4. Delete repository secret `DEPENDABOT_MERGE_TOKEN`; `uv run python scripts/check_actions_secrets.py` exits 0.

After the first CI release: remove the host-local `loopflow-release-publisher`; delete Doppler's `CARGO_REGISTRY_TOKEN` and revoke it on crates.io.

## Not in this Task

- Deleting `lf release` / `ops/release.rs` (follow-up). That follow-up also owns the thin front door the release-shape direction keeps: two verbs, candidate and promote, each a dispatch and a wait.
- A public nightly feed (separate dated builds).
- Other repositories; `main-packages.yml` / `lf install --dev`; `AppUpdater.swift` (feed URLs unchanged).

## Done when

- `release.yml` on `main` with `candidate=` or `promote=` runs test → build → sign → DMG upload → GitHub Release → appcasts → public install smoke, with no release PR and no host.
- Promotion rebuilds the candidate's commit as the final version, advances `Loopflow-latest.dmg`, `appcast-stable.xml` and GitHub `Latest`, and `website-deploy.yml` deploys that tag with `/healthz` proof and rollback.
- `--preview` / `--channel preview` install candidates; `--stable` / default install only real versions; Sparkle sees strictly increasing `CFBundleVersion` from 0.15.1/0.16.0 through `-rc.N` to final.
- Every release credential sits in a `main`-only environment, every action is SHA-pinned, the acceptance check passes, `lf security-review` is clean, and the review targets above hold.

## Deferred findings

- Promoting an older candidate when a newer one exists, `rc` numbers above 998, artifact retention across a long Apple outage: no design beyond the plan (review: speculative).
- Rename `CandidateIdentity` and the install code's "candidate"/"promotion" vocabulary (~300 uses under `rust/loopflow/src/lf/commands/install/`) to "downloaded build"/"switch"; mechanical, its own Task. Same Task: `CandidateIdentity.package_version` read once as a fallback (`install.rs:76`), and `rental_cli` asking "is this a published release" twice (`is_release()` and `contains('+')`).
- Dropping the R2 DMG copies (see Build review): a later deletion if ship-review picks GitHub-only downloads.
