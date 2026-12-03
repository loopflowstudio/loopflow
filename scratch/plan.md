# LOO-1223: Publish Loopflow releases from GitHub Actions

A release becomes a run of one workflow, `.github/workflows/release.yml`, started by hand on `main`. The Git tag is the version; binaries and `Loopflow.app` stamp it at build time; no release PR lands first. Candidates (`vX.Y.Z-rc.N`, GitHub prerelease) feed `preview`; promoting a candidate rebuilds its exact commit as `vX.Y.Z`, which feeds `stable`. The website deploys from a separate workflow after a real version publishes.

The host path (`lf release run` on the cron host + `scripts/publish_release.py`) stops publishing in this change: its publisher moves into the workflow, and its schedule leaves the host. The `lf release` command and `ops/release.rs` stay until the follow-up Task deletes them (the brief's fence).

## Review targets

All four pass-4 targets held in the 2026-12-03 review of `26892725ab` (only the public tag holds a version; no hand-started deploy goes backward; "promote" means only the release; no host-publisher leftovers). Targets 1–6 of the earlier pass held at `d6d137205b`.

**Open decision before another pass (blocks the loop):** which commit `candidate=X.Y.Z` cuts. See "Third build review" below and `scratch/questions.md` 14. If (a) is chosen, the next pass's targets are:

1. **A candidate is the newest dev build.** `plan_release` (`scripts/ci_release.py:113-119`) takes the commit of the newest successful `Packages (main)` run on `main` (the same query as `published.rs:268` `main_run`), not `HEAD`; the `plan` job gains `actions: read`; the run log names the commit. One fixture in `python/tests/test_ci_release.py`: `main`'s head is newer than the newest dev build, and the plan names the dev build's commit. Promotion is unchanged.
2. **One idea of "tested".** The `test` job, the `origin/main` rewrite and `package-build.yml`'s `run_acceptance` input are gone; `third_party.py check` runs in CI (or one step in `plan`). This drops the brief's literal "test →" stage, so it needs the decision.
3. README, `.github/CI.md` and the workflow input description say "newest dev build" where they say "main's head".

If (b) is chosen, no pass is needed for this finding; the loop advances to ship-review.

## Decisions

Settled in kickoff and confirmed by the concept review:

- **Promotion rebuilds the candidate's commit with the final version** (passed over: re-labeling candidate bytes). The version is inside signed bytes: `lf --version`, `Info.plist`, `is_current()`, `rental_cli()`, Sparkle.
- **Triggers: `workflow_dispatch` on `main` only.** No `push: tags` (the tag is created by the run, not before it), so `signing`, `release` and `website` stay `main`-only; no tag ruleset exists on the repo and none is needed.
- **Streams under shape A, derived from GitHub flags, no stored pointer.** Candidates: `Loopflow-<version>.dmg`, `appcast-preview.xml`, GitHub prerelease. Real versions: additionally `Loopflow-latest.dmg`, `appcast-stable.xml`, GitHub `Latest`. `lf install --preview` / `install.sh --channel preview` = newest non-draft release including prereleases; `--stable` / default = `releases/latest`. The 7-day soak and `regressed-in:` gate retire: candidates soak on `preview` until promoted; fixes ship forward as the next `-rc.N`.
- **`CFBundleVersion` / `<sparkle:version>` is numeric**: `((major*1000 + minor)*1000 + patch)*1000 + stage`, `stage` = N for `-rc.N` (1..=998), 999 for a final (`0.17.0-rc.1` → `17000001`, `0.17.0` → `17000999`). Sparkle stops comparing at `-` and Apple requires numeric components. `CFBundleShortVersionString` carries the full version.
- **Website: `website-deploy.yml` on successful promotions via `workflow_run` + `workflow_dispatch`.** `GITHUB_TOKEN`-created releases don't fire `on: release`. The promotion check keeps candidates from deploying an older GitHub Latest during cutover.
- **Credentials**: GitHub Releases via `GITHUB_TOKEN`; crates.io already retired (#1951, `publish = false`); R2 and Fly have no native GitHub OIDC, so bucket-scoped R2 keys + `SPARKLE_ED_PRIVATE_KEY` live in `release`, an app-scoped `FLY_API_TOKEN` in `website`, Apple in the existing `signing`. All three `main`-only.

Taken from the concept review in this headless run, **for ship-review** (each is the review's recommendation; alternative named):

- **A. The host publisher and schedule go in this change** (Q1; alternative: leave them broken in the tree for the follow-up). Pass 3's new `release.yml` breaks `lf release run` regardless: it dispatches `release.yml -f tag=…` from a release branch, which the new inputs and `main`-only environments refuse, *after* merging a version-bump PR. The brief's fence ("Deleting `lf release`") is kept: the command and `ops/release.rs` stay. What leaves is the publisher script and cron entry, which the brief did not name. Note: deleting `.lf/config.yaml`'s whole `release:` block is worse than trimming it — with no targets, `ops/release.rs:645` falls back to `default_release_target` (completion `Tag`, auto-detected manifests), which would bump and tag. Keep the block's `workflow`/`verify`/`prepare` and drop the `publisher` lines, so a stray `lf release run` fails at dispatch; the real guard is removing the host's crontab line **before merge**.
- **B. Always candidate, then promote** (Q2; alternative: a direct-final input for urgent fixes, ~25 min instead of ~50). Input names are what people script against, so this is the hardest to change later.
- **C. Notes are generated, edited on GitHub** (Q3; alternative: a real version takes a notes file as input).
- **D. No daily candidate** (Q4; alternative: keep the timer). Matches the 2026-12-03 release-shape direction ("nightlies are separate dated builds, not numbered releases"). Preview moves when someone cuts a candidate; daily builds stay `lf install --dev`.

- **E. A failed attempt keeps its number** (2026-12-03 review Q3, taken headless; alternative: every attempt gets the next `-rc.N`, counted from drafts and R2 objects too). Passed over because it leaves an orphan draft and a public R2 file for a version nobody could install, and makes the first published candidate `rc.2`. Reversible until people script against rc numbers.
- **F. Stable stays at `v0.15.1` until `v0.17.0` is promoted** (review Q2, taken headless; alternative: mark `v0.16.0` Latest and hand-write `appcast-stable.xml` before merge). That is a release decision outside this change; target 2 keeps the manual deploy from acting on the gap.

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
5. `publish` — `release` env + `contents: write`: create (or replace a stale) draft GitHub Release, upload 7 assets (4 tarballs, `Loopflow.dmg`, `install.sh`, `SHA256SUMS`) with `--clobber`, verify digests, flip public (creates the tag); then upload `Loopflow-<version>.dmg`, sign and write the appcast(s) and, for finals, `Loopflow-latest.dmg`; read back public URLs, EdDSA signatures, container `install.sh` smoke. Each step is idempotent so "Re-run failed jobs" finishes a partial run.

One publishing job keeps this order (questions.md 9).

## Passes

### Pass 1 — The tag is the version

Built in `67cd70fdce`. Both preview installers choose by GitHub's `published_at`. The pinned Sparkle 2.10.1 comparator ordered `0.15.1 < 0.16.0 < 17000001 < 17000002 < 17000999`.

### Build review (2026-12-03), settled

- **Failure promise** (plan's "Review before Pass 2"): the planned order is right; the promise was wrong. No order across GitHub and R2 keeps every install still. Target 6 now carries the promise that can be kept; `release/README.md` updated in this realign.
- **R2 DMG copies — kept, for ship-review.** The review recommends dropping `Loopflow-<version>.dmg` and `Loopflow-latest.dmg` from R2: the appcast enclosure would point at `https://github.com/loopflowstudio/loopflow/releases/download/<tag>/Loopflow.dmg`, the website button at GitHub's latest-download URL, and Cloudflare would redirect the old `Loopflow-latest.dmg` path. That revisits the brief's line "It does what the host publisher does today: … R2 uploads", so this headless run keeps the fence: pass 2 moves `_upload_dmg` as planned. Dropping the copies later is a deletion in `ci_release.py` plus two website links and a Cloudflare rule. Surfaced as the first question for ship-review (`scratch/questions.md` 5).
- **"candidate"/"promote" named two ideas.** The release keeps the words (they are the workflow inputs). The install sections of `release/README.md` now say "downloaded build" and "switch" (done in this realign). Renaming `CandidateIdentity` and ~300 uses under `rust/loopflow/src/lf/commands/install/` is deferred (below).
- **Apple version formats:** `0.17.0-rc.1` short version and an eight-digit `CFBundleVersion` are outside Apple's documented shapes; notarization's reaction is unverified. Signing runs before anything is public, so the first candidate run answers it with nothing published. Deferred to that run.
- Checked fine: `git describe` with both lightweight tags on one commit picks `v0.17.0` in either creation order.

### Second build review (2026-12-03, `d6d137205b`)

All six targets held. One model mismatch: a version was held by whichever of the R2 file, the draft or the tag was written first, so after a pre-flip failure neither a rerun (same broken script) nor a new dispatch (new commit, new bytes) could finish without deleting an R2 object and a draft by hand. The fixtures retried with the same bytes and missed it. Pass 4 target 1. Three doc leftovers (targets 2–4). The R2 copies (questions.md 5) are still open; if ship-review picks GitHub-only, target 1's R2 step disappears and only the draft rule remains.

Notes the review raised and left: candidates are cut from `main`'s head whether or not its CI is green (the person cutting looks first); the `release:` block in `.lf/config.yaml` makes a stray `lf release run` open one noise PR before failing at dispatch — goes with the follow-up that deletes `lf release`.

### Third build review (2026-12-03, `26892725ab`)

All four targets held. One model mismatch, raised as the review's question 1: the streams read as a ladder (dev → preview → stable), but a candidate is `main`'s head at dispatch, green or not, not a dev build. On 2026-12-03 one of the last 20 `main` pushes failed CI, and the newest had passed CI with its `Packages (main)` run still queued. The release's `test` job is a second, thinner "tested" (migration check against a rewritten `origin/main`, third-party inventory, one cargo test), and this branch added `run_acceptance` to `package-build.yml` to avoid running acceptance twice. Recommended: cut from the newest dev build and delete the `test` job. Passed over by the review: refusing a non-green head (a refusal people work around), and a `commit=` input (nobody asked).

Not taken headless: the brief's outcome names the shape "test → build → sign → publish", and the change redefines what `candidate=` selects, the input people script against. This is also the third review in a row that settled its targets and raised a new model finding. The loop stops for a person (`scratch/questions.md` 14).

Other findings from this review, below the bar: `release/SCHEDULE.md` duplicates the README (deferred below). Notes left as notes: "Re-run all jobs" on a published candidate cuts `rc.2` (README names "Re-run failed jobs"); until `v0.17.0` is promoted, candidates reach only Macs whose app follows preview via Sparkle, or an install by exact version.

### Passes 2 and 3 — Publisher and workflow

Built together in `e082e64afb`. `scripts/ci_release.py` plans, stages, publishes,
and verifies releases. The Actions workflow replaces the host publisher,
and a separate workflow deploys the website after promotion. The tests cover
interrupted publication, a late retry after preview moves, and promotion
after another migration merges.

The settings check still reports the missing `release` and `website`
environments and the repository-level `DEPENDABOT_MERGE_TOKEN`. The first
hosted candidate and promotion exercise notarization and public installs.
See [security review](security-review.md) and [decisions](questions.md).

### Pass 4 — A failed attempt holds nothing

Built in `a95a749292`. Fresh dispatches replace stale drafts and retain the same version. The versioned DMG goes to R2 after GitHub publication. All 65 focused Python tests passed, along with actionlint and the architecture check. The first hosted candidate and promotion still need to verify Apple's version handling, notarization, the public install smoke, and Fly.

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
3. Do not start `Website deploy` by hand before `v0.17.0` is promoted: it deploys GitHub `Latest` (`v0.15.1`) over production's `v0.16.0`.
4. Create `website` (`main`-only) with `FLY_API_TOKEN` from `fly tokens create deploy -a loopflow-website`.
5. Delete repository secret `DEPENDABOT_MERGE_TOKEN`; `uv run python scripts/check_actions_secrets.py` exits 0.

After the first CI release: remove the host-local `loopflow-release-publisher`; delete Doppler's `CARGO_REGISTRY_TOKEN` and revoke it on crates.io.

## Not in this Task

- Deleting `lf release` / `ops/release.rs` (follow-up). That follow-up also owns the thin front door the release-shape direction keeps: two verbs, candidate and promote, each a dispatch and a wait.
- A public nightly feed (separate dated builds).
- Other repositories; `main-packages.yml` / `lf install --dev`; `AppUpdater.swift` (feed URLs unchanged).

## Done when

- `release.yml` on `main` with `candidate=` or `promote=` runs test → build → sign → verified draft → public GitHub Release → R2 versioned DMG → appcasts → public install smoke, with no release PR and no host.
- Promotion rebuilds the candidate's commit as the final version, advances `Loopflow-latest.dmg`, `appcast-stable.xml` and GitHub `Latest`, and `website-deploy.yml` deploys that tag with `/healthz` proof and rollback.
- `--preview` / `--channel preview` install candidates; `--stable` / default install only real versions; Sparkle sees strictly increasing `CFBundleVersion` from 0.15.1/0.16.0 through `-rc.N` to final.
- Every release credential sits in a `main`-only environment, every action is SHA-pinned, the acceptance check passes, `lf security-review` is clean, and the review targets above hold.

## Deferred findings

- Promoting an older candidate when a newer one exists, `rc` numbers above 998, artifact retention across a long Apple outage: no design beyond the plan (review: speculative).
- Rename `CandidateIdentity` and the install code's "candidate"/"promotion" vocabulary (~300 uses under `rust/loopflow/src/lf/commands/install/`) to "downloaded build"/"switch"; mechanical, its own Task. Same Task: `CandidateIdentity.package_version` read once as a fallback (`install.rs:76`), and `rental_cli` asking "is this a published release" twice (`is_release()` and `contains('+')`).
- Delete the `Promote release` run-title match in `release.yml`/`website-deploy.yml` once the site and `Latest` agree after the first promotion (a candidate deploy is then a no-op): one `if` and two lines.
- Dropping the R2 DMG copies (see Build review): a later deletion if ship-review picks GitHub-only downloads. Raised again as the third review's question 2 (recommended: GitHub only, plus a Cloudflare redirect for `Loopflow-latest.dmg`).
- **One page for how releases work** (third review, finding 2, recommended fix here). `release/SCHEDULE.md` is a "schedule contract" whose first paragraph says there is no schedule; its cadence table restates README "Automation rhythm" and only the README links it. Delete it (keep the file map in the README if it earns its place; the "no deploy before the first promotion" warning goes in the PR body), and shrink `.github/CI.md` "Releases and website deploy" to the two commands, a link and the credentials table. Small; fold into the next pass if one runs, otherwise ship-review decides.
