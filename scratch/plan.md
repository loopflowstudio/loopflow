# LOO-1223: Publish Loopflow releases from GitHub Actions

A release is a run of `.github/workflows/release.yml` started by hand on `main`. Binaries and `Loopflow.app` stamp the Git tag as their version at build time. Candidates (`vX.Y.Z-rc.N`, GitHub prereleases) feed `preview`. A promotion rebuilds its candidate's exact commit as `vX.Y.Z`, advances `stable`, and ends by deploying the website from that tag.

The host path (`lf release run` on the cron host + `scripts/publish_release.py`) stops publishing in this change: its publisher moves into the workflow, and its schedule leaves the host. The `lf release` command and `ops/release.rs` stay until the follow-up Task deletes them (the brief's fence).

## Review targets

None open. Pass 8's target held in the seventh review (2026-12-03, `abddc9c506`): `.lf/config.yaml` completes on `workflow`, `lf release promote` refuses, and live state matches decision F (Latest and `appcast-stable.xml` `v0.15.1`, preview and `/healthz` `v0.16.0`). That review found the model holds; its findings are below the bar and wait under Deferred findings for ship-review.

## Decisions

Settled in kickoff and confirmed by the concept review:

- **Promotion rebuilds the candidate's commit with the final version** (passed over: re-labeling candidate bytes). The version is inside signed bytes: `lf --version`, `Info.plist`, `is_current()`, `rental_cli()`, Sparkle.
- **Triggers: `workflow_dispatch` on `main` only.** No `push: tags` (the tag is created by the run, not before it), so `signing`, `release` and `website` stay `main`-only; no tag ruleset exists on the repo and none is needed.
- **Streams under shape A, derived from GitHub flags, no stored pointer.** Candidates: `Loopflow-<version>.dmg`, `appcast-preview.xml`, GitHub prerelease. Real versions: additionally `Loopflow-latest.dmg`, `appcast-stable.xml`, GitHub `Latest`. `lf install --preview` / `install.sh --channel preview` = newest non-draft release including prereleases; `--stable` / default = `releases/latest`. The 7-day soak and `regressed-in:` gate retire: candidates soak on `preview` until promoted; fixes ship forward as the next `-rc.N`.
- **`CFBundleVersion` / `<sparkle:version>` is numeric**: `((major*1000 + minor)*1000 + patch)*1000 + stage`, `stage` = N for `-rc.N` (1..=998), 999 for a final (`0.17.0-rc.1` → `17000001`, `0.17.0` → `17000999`). Sparkle stops comparing at `-` and Apple requires numeric components. `CFBundleShortVersionString` carries the full version.
- **Website: deployed by the promotion run** (pass 6) through `website-deploy.yml` as a called workflow with the promoted tag; `workflow_dispatch` stays for a hand-started redeploy and, from pass 7, takes the tag too. `GITHUB_TOKEN`-created releases don't fire `on: release`.
- **Credentials**: GitHub Releases via `GITHUB_TOKEN`; crates.io already retired (#1951, `publish = false`); R2 and Fly have no native GitHub OIDC, so bucket-scoped R2 keys + `SPARKLE_ED_PRIVATE_KEY` live in `release`, an app-scoped `FLY_API_TOKEN` in `website`, Apple in the existing `signing`. All three `main`-only.

Taken from the concept review in this headless run, **for ship-review** (each is the review's recommendation; alternative named):

- **A. The host publisher and schedule go in this change** (Q1; alternative: leave them broken in the tree for the follow-up). Pass 3's new `release.yml` breaks `lf release run` regardless: it dispatches `release.yml -f tag=…` from a release branch, which the new inputs and `main`-only environments refuse, *after* merging a version-bump PR. The brief's fence ("Deleting `lf release`") is kept: the command and `ops/release.rs` stay. What leaves is the publisher script and cron entry, which the brief did not name. Note: deleting `.lf/config.yaml`'s whole `release:` block is worse than trimming it — with no targets, `ops/release.rs:645` falls back to `default_release_target` (completion `Tag`, auto-detected manifests), which would bump and tag. Keep the block's `workflow`/`verify`/`prepare` and drop the `publisher` lines, so a stray `lf release run` fails at dispatch; the real guard is removing the host's crontab line **before merge**.
- **B. Always candidate, then promote** (Q2; alternative: a direct-final input for urgent fixes, ~25 min instead of ~50). Input names are what people script against, so this is the hardest to change later.
- **C. Notes are generated, edited on GitHub** (Q3; alternative: a real version takes a notes file as input).
- **D. No daily candidate** (Q4; alternative: keep the timer). Matches the 2026-12-03 release-shape direction ("nightlies are separate dated builds, not numbered releases"). Preview moves when someone cuts a candidate; daily builds stay `lf install --dev`.

- **E. A failed attempt keeps its number** (2026-12-03 review Q3, taken headless; alternative: every attempt gets the next `-rc.N`, counted from drafts and R2 objects too). Passed over because it leaves an orphan draft and a public R2 file for a version nobody could install, and makes the first published candidate `rc.2`. Reversible until people script against rc numbers.
- **F. Stable stays at `v0.15.1` until `v0.17.0` is promoted** (review Q2, taken headless; alternative: mark `v0.16.0` Latest and hand-write `appcast-stable.xml` before merge). Every site deploy names its tag after pass 7, so stable's position no longer decides what the website shows.

Known and accepted: an installed 0.16.0 on `preview` skips prereleases in `lf install` (its own `newest_release` filters them) until 0.17.0; its Desktop app sees candidates through Sparkle and brings the new `lf` with it.

## Live state probed at kickoff

- `signing` environment exists (`main`-only, 5 Apple/notary secrets); `release` and `website` do not exist yet.
- Repository-level secret `DEPENDABOT_MERGE_TOKEN` is flagged by `scripts/check_actions_secrets.py`.
- `v0.15.1` is still GitHub `Latest`; `v0.16.0` is on `appcast-preview.xml` and `loopflow.studio/healthz`. The only `regressed-in:` issue (#1864) is closed.
- Hidden couplings to fix: `rust/loopflow/build.rs` panics unless `LOOPFLOW_RELEASE_TAG == v{CARGO_PKG_VERSION}`; `published.rs` `rental_cli` fetches `v{CARGO_PKG_VERSION}` and `newest_release` drops prereleases (so does `release/install.sh`); `package-build.yml` sets `LOOPFLOW_MAIN_PACKAGE_RUN` whenever `inputs.revision != ''`, which must also require `inputs.release_tag == ''`.

## Shape of the workflow

`release.yml`, `concurrency: release` (no cancel), workflow `permissions: {}`, every action pinned to a 40-char SHA, inputs passed via `env:` and validated in Python:

1. `plan` — validate the inputs; resolve `ref=`, else the newest successful main package run, or the published candidate tag; verify the commit is on `origin/main`; compute the tag and previous tag for notes.
2. `build` — `package-build.yml` with `release_tag`: stamp and smoke-test all four `lf` tarballs, then build, sign and notarize the DMG (`signing` env) — after pass 6 the same job the dev build uses.
3. `publish` — `release` env + `contents: write`: create (or replace a stale) draft GitHub Release, upload 7 assets (4 tarballs, `Loopflow.dmg`, `install.sh`, `SHA256SUMS`) with `--clobber`, verify digests, flip public (creates the tag); then upload `Loopflow-<version>.dmg`, sign and write the appcast(s) and, for finals, `Loopflow-latest.dmg`; read back public URLs, EdDSA signatures, container `install.sh` smoke. Each step is idempotent so "Re-run failed jobs" finishes a partial run.

One publishing job keeps this order (questions.md 9). 4. `website` (promotions only, pass 6) — calls `website-deploy.yml` with the tag.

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

The review paused because this changes the brief's literal "test → build → sign → publish" shape and the meaning of `candidate=`. The decision was "newest dev build" (`scratch/questions.md` 14).

Other findings from this review: `release/SCHEDULE.md` duplicated the README. "Re-run all jobs" on a published candidate cuts `rc.2` (README names "Re-run failed jobs"); until `v0.17.0` is promoted, candidates reach only Macs whose app follows preview via Sparkle, or an install by exact version.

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

### Pass 5 — Cut the newest dev build

Built in `164bfb9d3`. All 107 focused Python tests passed, along with actionlint,
the action pin check, and the architecture check. The live read-only planner
selected `dc202b50b7` while `main` was at `03907e4313`, which was still packaging.
The run's checkout log matched the planner's SHA. [Packages (main) run](https://github.com/loopflowstudio/loopflow/actions/runs/47172216250)

Ship-review takes the remaining R2 download decision in `questions.md` and the
cutover steps below. The live settings check still reports the missing `release`
and `website` environments and repository-level `DEPENDABOT_MERGE_TOKEN`. The
first hosted candidate and promotion cover native packaging, signing, public
installation, and Fly deployment.

### Fourth build review (2026-12-03, `a6256411a0`), for pass 6

All pass-5 targets held (`_newest_dev_commit` uses the same filter as `published.rs`; the last 30 `Packages (main)` runs report the commit CI passed). Findings taken into pass 6: the `ref=` steer, the promotion as two runs joined by a title (the biggest mismatch: `gh run watch` ends before the site deploys, and the deploy reads Latest instead of the tag), and the `desktop-app`/`sign` copy (60 lines, differing in four). Notes left as they are: "newest" means newest-started package run (seen 0 times in 30); "Re-run all jobs" on a published candidate cuts the next rc; Apple's reaction to `0.17.0-rc.1` and an eight-digit build number waits for the first candidate. 

### Pass 6 — Named commits, one app build, in-run deploy

Built in `95b01c637`. The live read-only planner chose `03907e4313` by
default and `dc202b50b7` with `ref=origin/main^`. The tests also covered a
named commit without a dev build, off-main refs, ref with promotion, the
shared DMG build, and manual and called website tag selection. All 80 focused
Python tests passed, along with actionlint, Ruff, the architecture check, and
the action pin check. The live settings check still found both missing
environments and `DEPENDABOT_MERGE_TOKEN`. The original hosted candidate and
promotion remain the checks for notarization, public installation, and Fly.
[Packages (main) run](https://github.com/loopflowstudio/loopflow/actions/runs/47206221748)

### Fifth build review (2026-12-03, `000dee051a`), for pass 7

All pass-6 targets held. Biggest mismatch: the website had two rules for which version to show (promotion: its tag; by hand: GitHub Latest). Live on 2026-12-03: `/healthz` `v0.16.0`, GitHub Latest `v0.15.1`, so a hand-started deploy before `v0.17.0` would go backward; the PR-body warning existed only because the manual path guessed. Pass 7 target 1. `package-build.yml` kept an optional `revision` and a `release-acceptance` name from before pass 6: target 2. Filing the `lf release` removal Task stays with ship-review (finding 3). Notes left: a wrong R2 key on the first candidate leaves `v0.17.0-rc.1` public on GitHub with no DMG until `--failed` rerun; environment secrets forwarded by name to called workflows are unexercised until the first `Packages (main)` after merge; `gh run watch` without an id needs a terminal.

### Pass 7 — Every site deploy names a tag

Built in `7d1786371`. Both website triggers use their required tag for checkout,
CLI download, and deployment. Both callers of the shared package workflow
supply its required revision. All 79 focused Python tests passed, along with
actionlint, Ruff, and the action pin check. The first hosted candidate and
promotion still cover notarization, public install, Fly, and environment secrets.
Ship-review also has the OpenCode signing and R2 credential question in
[questions.md](questions.md).

### Sixth build review (2026-12-03, `7fc0b44541`), for pass 8

Both pass-7 targets held. Biggest mismatch: stable has two writers. The branch deleted the host publisher lines, so `lf release promote` now goes straight to `gh release edit <tag> --latest` with no app files; read-only on 2026-12-03, `lf repo release promote --dry-run` said `Stable: v0.15.1 (would move to v0.16.0)`. That breaks decision F (stable stays `v0.15.1` until `v0.17.0` is promoted): pass 8. `docs/ops.md:170-173` still teaches `lf repo release promote` as "move stable now"; those docs serve other repositories and leave with LOO-1224. Why Latest has not already moved under the old 7-day rule was not determined. `--ref main` in documented `gh workflow run` commands is the default and could go (nicer shape, not taken).

### Pass 8 — Stable moves through the workflow

Built in `dd5b3a970`. The regression test failed on `github-release` and passed
on `workflow` alongside the release workflow test. On 2026-12-03 the branch
build's `lf repo release promote --dry-run` exited 1 with
`release target default has no stable stream: it does not complete on a GitHub Release`.
The check used a temporary Git repository with the branch config because
`lf repo release` reads configuration from the main checkout.

### Seventh build review (2026-12-03, `abddc9c506`)

Pass 8's target held; every concept row matches except two already open for ship-review. Biggest mismatch left: in this repository the only release skill an agent is offered is the builtin `release-run`, which runs `lf repo release run`; after merge that bumps manifests off `0.0.0`, restores `RELEASE_NOTES.md`, lands a version PR on `main`, then fails at dispatch with nothing published. The review recommends a repo override `.lf/skills/release-run.md` (two dispatches, each followed by `gh run watch <id> --exit-status`) and asks it as question 1. Not taken here: pass 8 was scoped to one finding, the release itself works, and the previous review sent the skill to LOO-1224. Deferred below for ship-review to decide (questions.md 23).

## Docs written up front

(`release/README.md` failure promise and install wording corrected in the build-review realign.)

- `release/README.md`
- `.github/CI.md`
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

After the `release` and `website` environments exist and `Packages (main)` has
successfully built the merged release workflow commit or a newer one:

```bash
gh workflow run release.yml --ref main -f candidate=0.17.0 && gh run watch
```
Prerelease `v0.17.0-rc.1` with 7 assets; `appcast-preview.xml` serves `0.17.0-rc.1` (`17000001`); `appcast-stable.xml` and `/releases/latest` unchanged; `lf install --preview` installs `lf 0.17.0-rc.1`.

```bash
gh workflow run release.yml --ref main -f promote=v0.17.0-rc.1 && gh run watch
```
`v0.17.0` at the same commit, `Latest`, notes since `v0.16.0`; R2 serves `Loopflow-0.17.0.dmg`, `Loopflow-latest.dmg` and both appcasts at `17000999`; `website-deploy.yml` runs and `loopflow.studio/healthz` reports `v0.17.0`.

## Outside the repository

Before merge, all done 2026-12-03: the host's `release-run` crontab line is gone (telemetry kept); `release` and `website` exist, `main`-only, with `R2_*`, `SPARKLE_ED_PRIVATE_KEY` and an app-scoped Fly deploy token; repository secret `DEPENDABOT_MERGE_TOKEN` is deleted (value kept in Doppler); `scripts/check_actions_secrets.py` exits 0 (rechecked in QA).

After merge:
- Remove the mini-heart crontab line running `studio/hosts/release-weekly.sh` (`lf op release run patch`); it has failed since `op` was removed.
- After the first CI release: remove the host-local `loopflow-release-publisher`; delete Doppler's `CARGO_REGISTRY_TOKEN` and revoke it on crates.io.

## QA (2026-12-03)

Planner, staging and the flip, preview selection and a stamped build were checked against live GitHub and the probe repository ([qa page](qa.html), `.lf/qa/release.md`). Nothing in the branch needed fixing. Running `release/install.sh` here replaced `/Applications/Loopflow.app` despite `--cli-only` and isolated homes; that bug is LOO-1237.

## Not in this Task

- Deleting `lf release` / `ops/release.rs`: LOO-1224 ("Remove lf release; release notes become a skill", unstarted). That follow-up also owns the thin front door the release-shape direction keeps: two verbs, candidate and promote, each a dispatch and a wait.
- A public nightly feed (separate dated builds).
- Other repositories, dev artifact selection in `lf install --dev`, and `AppUpdater.swift`.

## Done when

- `release.yml` on `main` with `candidate=` or `promote=` runs plan → build → sign → verified draft → public GitHub Release → R2 versioned DMG → appcasts → public install smoke, with no release PR and no host.
- Promotion rebuilds the candidate's commit as the final version, advances `Loopflow-latest.dmg`, `appcast-stable.xml` and GitHub `Latest`, and `website-deploy.yml` deploys that tag with `/healthz` proof and rollback.
- `--preview` / `--channel preview` install candidates; `--stable` / default install only real versions; Sparkle sees strictly increasing `CFBundleVersion` from 0.15.1/0.16.0 through `-rc.N` to final.
- Every release credential sits in a `main`-only environment, every action is SHA-pinned, the acceptance check passes, `lf security-review` is clean, and the review targets above hold.

## Deferred findings

- Promoting an older candidate when a newer one exists, `rc` numbers above 998, artifact retention across a long Apple outage: no design beyond the plan (review: speculative).
- Rename `CandidateIdentity` and the install code's "candidate"/"promotion" vocabulary (~300 uses under `rust/loopflow/src/lf/commands/install/`) to "downloaded build"/"switch"; mechanical, its own Task. Same Task: `CandidateIdentity.package_version` read once as a fallback (`install.rs:76`), and `rental_cli` asking "is this a published release" twice (`is_release()` and `contains('+')`).
- LOO-1224 exists and should own, per the sixth review: the builtin `release-run` skill an agent picks for "cut a release" (it runs `lf repo release run`, which ends at a dispatch `release.yml` refuses); `docs/ops.md:155-173` and `README.md:126`; the rest of the `release:` block; a dispatch-and-wait front door; what LOO-1173 and LOO-524 keep for other repositories. Ship-review checks its brief.
- **Repo `release-run` override** (seventh review Q1, recommended a): `.lf/skills/release-run.md` with the two `gh workflow run release.yml` dispatches and a wait on each run's id, saying `lf repo release run` does not release this repository. One file, no Rust; without it an agent told "cut 0.17.0" after merge lands a manifest-bump PR before failing. Alternative: leave it to LOO-1224, whose brief is only its title today — then ship-review writes the skill, `docs/ops.md:155-173`, `README.md:126`, the `release:` block and the front door onto that Task.
- `run-name` can carry the version: `format('Promote {0}', inputs.promote)` / `format('Cut {0} candidate', inputs.candidate)` (`release.yml:3`). Nothing matches on the title since pass 6. One line; the sixth review recommended fixing here, but it is a nicer shape, below the bar.
- A dispatch-and-wait front door (`gh run watch` without an id needs a terminal) belongs with the `lf release` removal Task.
- Dropping the R2 DMG copies (see Build review): a later deletion if ship-review picks GitHub-only downloads. Raised again as the third review's question 2 (recommended: GitHub only, plus a Cloudflare redirect for `Loopflow-latest.dmg`).
