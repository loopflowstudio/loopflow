# LOO-1223: Publish Loopflow releases from GitHub Actions

A release is a run of `.github/workflows/release.yml` started by hand on `main`. Binaries and `Loopflow.app` stamp the Git tag as their version at build time. Candidates (`vX.Y.Z-rc.N`, GitHub prereleases) feed `preview`. A promotion rebuilds its candidate's exact commit as `vX.Y.Z`. A direct `final=` cuts that version from the newest dev build or a named commit on `main`. Both ways of cutting a final advance `stable` and deploy the website from that tag.

The host path (`lf release run` on the cron host + `scripts/publish_release.py`) stops publishing in this change: its publisher moves into the workflow, and its schedule leaves the host. The `lf release` command and `ops/release.rs` stay until the follow-up Task deletes them (the brief's fence).

## Review targets

Pass 9 implements the two outstanding ship-review answers and the concept review's fixes (`scratch/concept-review.html`, reviewed at `90eb5e7f29`).

1. **Mac app downloads come from the GitHub Release** (ship-review Q2b). Appcast enclosures point at `https://github.com/loopflowstudio/loopflow/releases/download/<tag>/Loopflow.dmg` with the same EdDSA signature and length. `_upload_dmg`, `_upload_versioned_dmg` and `ReleasePlan.dmg_name` are gone; R2 receives only `appcast-preview.xml` and, for stable, `appcast-stable.xml`. Verification checks the feeds against the GitHub asset and no longer reads R2 DMGs. `docs/getting-started.md:20` and every website download link use `https://github.com/loopflowstudio/loopflow/releases/latest/download/Loopflow.dmg`. The `release/README.md` artifact table, its failure steps and `.lf/directions/release-evidence.md` lose the R2 DMG lines. Built first: it deletes the `Loopflow-latest.dmg` branch the direct path would otherwise carry.
2. **`final=X.Y.Z` cuts a stable version directly** (ship-review Q1b). The workflow then publishes `vX.Y.Z` from the newest dev build, or from `ref=`. It becomes Latest, writes both feeds, uses notes since the previous stable version, and deploys the site. Exactly one of `candidate`, `promote` and `final` is accepted. `ref` is refused only with `promote`. An existing `vX.Y.Z` is refused. The run title names the version for all three inputs. The input name follows the recorded answer. Concept-review question 1 recommends `stable=`; the choice is marked below.
3. **The site deploy follows the planned tag, not the input.** Use `if: ${{ !contains(needs.plan.outputs.tag, '-rc.') }}` or equivalent, so promotion and the direct path share one rule.
4. **One word for a stable version.** `release/README.md` drops "real version" in favor of the input's word, and the skill and planner messages match it.
5. **The run page names the tag and commit.** `ci_release.py plan` emits one `::notice::` line, such as `v0.17.0-rc.2 from <sha>`. `.lf/skills/release-run.md` reads it from `gh run view RUN_ID` instead of a job log.
6. **README waits by run ID.** The opening commands in `release/README.md` use the run URL from the dispatch and `gh run watch RUN_ID --exit-status`, matching the skill and the demo. Bare `gh run watch` does not appear.
7. **The hotfix skill knows there is no release PR.** `.lf/skills/hotfix.md:14` and `:156-159` stop checking for a `release: v…` PR and the `lf release` command. They check for a candidate on preview, or a release run in progress, whose commit lacks the fix.
8. **Tests cover the new behavior:** the direct path's plan, including a ref or the newest dev build, notes since the last stable version, and refusals; a `final` site deploy; feeds whose enclosures point at GitHub; and no R2 DMG writes.

At pr-message, not in this pass, the PR body's "After merge" section lists every step outside the repository from the section below (concept-review finding 6), because landing clears `scratch/`.

## Decisions

Settled in kickoff and confirmed by the concept review:

- **Promotion rebuilds the candidate's commit with the final version** (passed over: re-labeling candidate bytes). The version is inside signed bytes: `lf --version`, `Info.plist`, `is_current()`, `rental_cli()`, Sparkle.
- **Triggers: `workflow_dispatch` on `main` only.** No `push: tags` (the tag is created by the run, not before it), so `signing`, `release` and `website` stay `main`-only; no tag ruleset exists on the repo and none is needed.
- **Streams under shape A, derived from GitHub flags, no stored pointer.** Candidates: `appcast-preview.xml`, GitHub prerelease. Stable versions also get `appcast-stable.xml` and GitHub `Latest`. The DMG is the Release's `Loopflow.dmg` (decision G). `lf install --preview` / `install.sh --channel preview` = newest non-draft release including prereleases; `--stable` / default = `releases/latest`. The 7-day soak and `regressed-in:` gate retire: candidates soak on `preview` until promoted; fixes ship forward as the next `-rc.N`.
- **`CFBundleVersion` / `<sparkle:version>` is numeric**: `((major*1000 + minor)*1000 + patch)*1000 + stage`, `stage` = N for `-rc.N` (1..=998), 999 for a final (`0.17.0-rc.1` → `17000001`, `0.17.0` → `17000999`). Sparkle stops comparing at `-` and Apple requires numeric components. `CFBundleShortVersionString` carries the full version.
- **Website: deployed by the run that publishes a final** through `website-deploy.yml` with the planned tag. A hand-started redeploy also takes a tag. `GITHUB_TOKEN`-created releases don't fire `on: release`.
- **Credentials**: GitHub Releases via `GITHUB_TOKEN`; crates.io already retired (#1951, `publish = false`); R2 and Fly have no native GitHub OIDC, so bucket-scoped R2 keys + `SPARKLE_ED_PRIVATE_KEY` live in `release`, an app-scoped `FLY_API_TOKEN` in `website`, Apple in the existing `signing`. All three `main`-only.

Taken from the concept review in this headless run, **for ship-review** (each is the review's recommendation; alternative named):

- **A. The host publisher and schedule go in this change** (Q1; alternative: leave them broken in the tree for the follow-up). Pass 3's new `release.yml` breaks `lf release run` regardless: it dispatches `release.yml -f tag=…` from a release branch, which the new inputs and `main`-only environments refuse, *after* merging a version-bump PR. The brief's fence ("Deleting `lf release`") is kept: the command and `ops/release.rs` stay. What leaves is the publisher script and cron entry, which the brief did not name. Note: deleting `.lf/config.yaml`'s whole `release:` block is worse than trimming it — with no targets, `ops/release.rs:645` falls back to `default_release_target` (completion `Tag`, auto-detected manifests), which would bump and tag. Keep the block's `workflow`/`verify`/`prepare` and drop the `publisher` lines, so a stray `lf release run` fails at dispatch; the real guard is removing the host's crontab line **before merge**.
- **B. Revised at ship-review:** "add a direct `final=` input for urgent fixes" (Q1b). A promoted version still rebuilds its candidate's commit. The direct path is one run of about 25 minutes. A stable version no longer means a candidate soaked on preview.
  - **For ship-review: the input's name.** Pass 9 builds `final=` as answered. Concept-review question 1 recommends `stable=`: it names the stream the input moves (`lf install --stable`, `appcast-stable.xml`), and "final" appears nowhere a person types today. The review reads the page's wording as the source of the name, not the choice. Renaming before merge is mechanical: the input, run title, planner, README, and skills. After merge, people and agents may script against it.
  - **Default commit, taken headless** (concept-review Q2a): with no `ref`, `final=` uses the newest dev build, like `candidate=`. Docs and the skill show the urgent command with `-f ref=<sha>`. The run page names the commit (target 5). Rejected alternative: requiring `ref` for `final`, which gives one input two rules. Counterexample: if the fix merged minutes ago and its dev build has not finished, a run without `ref` ships without the fix and uses up the number.
- **C. Notes are generated, edited on GitHub** (Q3; alternative: a real version takes a notes file as input).
- **D. No daily candidate** (Q4; alternative: keep the timer). Matches the 2026-12-03 release-shape direction ("nightlies are separate dated builds, not numbered releases"). Preview moves when someone cuts a candidate; daily builds stay `lf install --dev`.

- **E. A failed attempt keeps its number** (2026-12-03 review Q3, taken headless; alternative: every attempt gets the next `-rc.N`, counted from drafts and R2 objects too). Passed over because it leaves an orphan draft and a public R2 file for a version nobody could install, and makes the first published candidate `rc.2`. Reversible until people script against rc numbers.
- **F. Stable stays at `v0.15.1` until `v0.17.0` is promoted** (confirmed at ship-review Q3a: "promote 0.17.0 soon after merge"). Every site deploy names its tag after pass 7, so stable's position no longer decides what the website shows.
- **G. The Mac app downloads from the GitHub Release; R2 keeps only the two feeds** (ship-review Q2b, replacing the R2 DMG copies kept in passes 2–8). On 2026-12-03, `downloads.loopflow.studio/Loopflow-latest.dmg` was last written on 2026-11-08 04:52 UTC, when `v0.15.2` was published, while Latest and the stable feed were `v0.15.1`. GitHub's latest-download URL follows the Latest flag without a write. `v0.15.1` and `v0.16.0` both have a `Loopflow.dmg` asset. Existing R2 DMGs stay, and the current feeds point at them until the next release rewrites each feed. Rejected alternative: serving `appcast-stable.xml` as a redirect too, because preview has no GitHub URL for "newest including prereleases".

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
3. `publish` — `release` env + `contents: write`: create (or replace a stale) draft GitHub Release, upload 7 assets (4 tarballs, `Loopflow.dmg`, `install.sh`, `SHA256SUMS`) with `--clobber`, verify digests, flip public (creates the tag); then sign and write the appcast(s), whose enclosures point at the Release's DMG; read back public URLs, EdDSA signatures, container `install.sh` smoke. Each step is idempotent so "Re-run failed jobs" finishes a partial run.

One publishing job keeps this order (questions.md 9). 4. `website` calls `website-deploy.yml` with the final's tag after publication and verification.

## Passes

### Built so far

Passes 1–8 (`67cd70fdce` … `dd5b3a970`) and the ship-review follow-ups (`19d4b1b763`) built the workflow. Pass 9 implemented the review targets above (`c86b63b867`, `6fe124c05`). Results the code can't show:

- The pinned Sparkle 2.10.1 comparator orders `0.15.1 < 0.16.0 < 17000001 < 17000002 < 17000999`. `git describe` picks `v0.17.0` when both lightweight tags point to one commit.
- The live read-only planner chose the newest *successful* `Packages (main)` commit (`03907e4313`). With `ref=origin/main^`, it chose `dc202b50b7`. The last 30 `Packages (main)` runs report the commit that CI passed.
- On pass 9, the read-only `FINAL=0.17.1` planner selected `a702a33944` by default and `e720e8dbdb` with `RELEASE_REF=origin/main^`. Both chose `v0.16.0` for notes and emitted the run notice.
- The branch build's `lf repo release promote --dry-run` exits 1 here (`completion: workflow`), so only a release run moves stable.
- Waiting on the first hosted run: Apple's handling of `0.17.0-rc.1` and an eight-digit build number, notarization, R2 and Sparkle writes, the container install smoke, Fly, and environment secrets reaching called workflows. A wrong R2 key on the first candidate would leave `v0.17.0-rc.1` public on GitHub until a `--failed` rerun. After target 1, only the feeds can be missing.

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

Pass 9 adds: `gh workflow run release.yml -f final=0.17.1 -f ref=<sha>` → `v0.17.1` Latest in one run, both feeds, site deployed.

After the `release` and `website` environments exist and `Packages (main)` has
successfully built the merged release workflow commit or a newer one, take
`RUN_ID` from each dispatch URL.

```bash
gh workflow run release.yml --ref main -f candidate=0.17.0
gh run watch RUN_ID --exit-status
```
Prerelease `v0.17.0-rc.1` with 7 assets; `appcast-preview.xml` serves `0.17.0-rc.1` (`17000001`); `appcast-stable.xml` and `/releases/latest` unchanged; `lf install --preview` installs `lf 0.17.0-rc.1`.

```bash
gh workflow run release.yml --ref main -f promote=v0.17.0-rc.1
gh run watch RUN_ID --exit-status
```
`v0.17.0` at the same commit, `Latest`, notes since `v0.16.0`; both appcasts on R2 are at `17000999` with enclosures on the GitHub Release; GitHub's latest-download `Loopflow.dmg` is 0.17.0; `website-deploy.yml` runs and `loopflow.studio/healthz` reports `v0.17.0`.

## Outside the repository

Before merge, all done on 2026-12-03: the host's `release-run` crontab line is gone (telemetry kept); `release` and `website` exist, `main`-only, with `R2_*`, `SPARKLE_ED_PRIVATE_KEY` and an app-scoped Fly deploy token; repository secret `DEPENDABOT_MERGE_TOKEN` is deleted (value kept in Doppler); `scripts/check_actions_secrets.py` exits 0 (rechecked in QA).

The mini-heart crontab line for `studio/hosts/release-weekly.sh` was removed on 2026-12-03.

After merge, these also go in the PR body (concept-review finding 6):
- Add a Cloudflare redirect from `downloads.loopflow.studio/Loopflow-latest.dmg` to `https://github.com/loopflowstudio/loopflow/releases/latest/download/Loopflow.dmg` (decision G).
- Promote `v0.17.0` soon after the first candidate (decision F).
- After the first CI release, remove the host-local `loopflow-release-publisher`. Delete Doppler's `CARGO_REGISTRY_TOKEN` and revoke it on crates.io. This is recorded only here.

## QA (2026-12-03)

Planner, staging and the flip, preview selection and a stamped build were checked against live GitHub and the probe repository ([qa page](qa.html), `.lf/qa/release.md`). Nothing in the branch needed fixing. Running `release/install.sh` here replaced `/Applications/Loopflow.app` despite `--cli-only` and isolated homes; that bug is LOO-1237.

## Not in this Task

- Deleting `lf release` / `ops/release.rs`: LOO-1224 ("Remove lf release; release notes become a skill", unstarted). That follow-up also owns the thin front door the release-shape direction keeps: two verbs, candidate and promote, each a dispatch and a wait.
- A public nightly feed (separate dated builds).
- Other repositories, dev artifact selection in `lf install --dev`, and `AppUpdater.swift`.

## Done when

- `release.yml` on `main` with `candidate=`, `promote=` or the direct stable input runs plan → build → sign → verified draft → public GitHub Release → appcasts on R2 pointing at the Release's DMG → public install smoke, with no release PR and no host.
- Promotion rebuilds the candidate's commit as the stable version, and the direct path builds its named or newest dev commit. Both advance `appcast-stable.xml` and GitHub `Latest`, and `website-deploy.yml` deploys that tag with `/healthz` proof and rollback.
- `--preview` / `--channel preview` install candidates; `--stable` / default install only real versions; Sparkle sees strictly increasing `CFBundleVersion` from 0.15.1/0.16.0 through `-rc.N` to final.
- Every release credential sits in a `main`-only environment, every action is SHA-pinned, the acceptance check passes, `lf security-review` is clean, and the review targets above hold.

## Deferred findings

- **`install.sh --channel` vs "stream"** (concept-review finding 7, recommended File Task). This predates the branch and appears at first contact. It needs `install.sh` to accept `--preview`/`--stable`, doc updates, and a decision on how long to read `--channel`, because old copies of the command are still in use.
- **`release/CRON_HOST.md` is no longer about releases** (finding 8, recommended File Task, LOO-1224's sweep). Once the host publisher is removed, its retirement section goes and the file moves beside `scripts/bootstrap-cron-host.sh`.
- **Task 06a739 shrinks** (short-lived R2 credentials). After target 1, R2 keys can replace only two feed files whose items carry EdDSA signatures. Add that to the Task before anyone builds an OIDC token issuer.
- **Two orderings of "newest."** `lf install --preview` takes the last release published. The app's updater takes the highest build number. They differ only if an older line is published after a newer one, such as `final=0.17.1` while `0.18.0-rc.1` is on preview. Nothing breaks, and this has not been seen.
- **`lf install promote`** switches this Machine to a built binary and shares its verb with a `promote=` run. The internal "candidate"/"promotion" rename was dropped at ship-review; this command is the visible part.
- **Not designed:** promoting an older candidate while a newer one is on preview moves `lf install --preview` back. "Re-run all jobs" on a published candidate cuts the next `-rc.N`. There is also no plan for `rc` numbers above 998 or artifact retention through a long Apple outage.
- **LOO-1224:** the builtin `release-run` skill, `docs/ops.md:155-173`, `README.md:126`, and the rest of the `release:` block. A hand-typed `lf repo release run` still opens and lands a version PR before failing at dispatch.
