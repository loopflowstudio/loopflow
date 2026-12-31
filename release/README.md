# Releases

```bash
lf release-run 'ship 0.17.0'
```

The agent cuts a candidate if preview has none, writes and lands the release
notes on `main`, promotes the newest candidate, and reports the release tag,
commit, and URL. Each step is also one command you can run yourself:

```bash
gh workflow run release.yml --ref main -f candidate=0.17.0     # 1. cut v0.17.0-rc.N
gh run watch RUN_ID --exit-status
git fetch origin main
git switch -c release-notes-0.17.0 origin/main                 # 2. write the notes
lf release-notes 0.17.0
git add -- release/                                            #    stage the notes and absorbed files
git commit -m 'Write v0.17.0 release notes'
lf land                                                        #    land them on main
gh workflow run release.yml --ref main -f promote=v0.17.0-rc.1  # 3. ship it
gh run watch RUN_ID --exit-status
```

Take each `RUN_ID` from the end of the dispatch URL (or `gh run list --workflow release.yml --branch main --event workflow_dispatch`).
The candidate dispatch cuts the next `v0.17.0-rc.N` from the newest successful
`Packages (main)` run, the build selected by `lf install --dev`. If migrations
merged since the last refresh, land a [packaged migration order](#packaged-migration-order)
refresh PR first so release planning accepts the commit. Run
`gh run view RUN_ID` to see the planned tag and commit in the annotations.
To draft notes during the build, pass that commit to `lf release-notes`. Use
the published candidate tag for promotion, which rebuilds its exact commit as
`v0.17.0`.

## Release notes

Every final ships with notes a person would read: what changed for people
using Loopflow, grouped by what they can do now, each claim linked to the PRs
behind it. [v0.16.0](v0.16.0/NOTES.md) is the model.

If a change needs upgrade steps, add a file under `release/unreleased/`.

`lf release-notes 0.17.0` writes `release/v0.17.0/NOTES.md` in the current
checkout. It reports the range from the previous final through the commit you
pass. With no commit, it uses the first available of the published `v0.17.0`
tag, the newest `v0.17.0-rc.N`, and the default branch tip. It reads the PRs
and Tasks in that range and folds the upgrade guidance from
`release/unreleased/` at the target commit into the notes. It removes the
files it folds in, keeping any with later history or local edits. Edit the
draft like any other file and land it from a branch.

Promotion and `final` use `release/vX.Y.Z/NOTES.md` from the dispatch commit
on `main` as the GitHub Release body. Sparkle shows that body as the
"what's new" page in `Loopflow.app`. Missing or empty notes stop the run
before building and print the command to run (`lf release-notes X.Y.Z`).
Candidates can build while the notes PR lands. Promotion rebuilds the
candidate's exact commit.

Candidates keep GitHub's generated list of PRs since the previous tag; preview
users get the full notes with the final.

To fix the notes of a published release, edit its `NOTES.md`, land it, and
republish the body:

```bash
gh release edit v0.17.0 --notes-file release/v0.17.0/NOTES.md
```

## Cutting and promoting a release

Loopflow publishes through manual `.github/workflows/release.yml` runs on
`main`. Pass exactly one of `candidate`, `promote`, or `final`.
A version alone means a candidate, and a version with candidates on preview
ships by promoting the newest one. `final` skips the candidate.
For an urgent fix on a version without a candidate, write and land the notes
for that commit, then cut a final in one run. Both `candidate` and `final`
use the newest dev build by default. Pass the fix's SHA on `origin/main` to
include it before its dev build finishes.
Every final must be newer than all published finals.

```bash
git fetch origin main
git switch -c release-notes-0.17.1 origin/main
lf release-notes 0.17.1 SHA
git add -- release/
git commit -m 'Write v0.17.1 release notes'
lf land
gh workflow run release.yml --ref main -f final=0.17.1 -f ref=SHA
gh run watch RUN_ID --exit-status
```

The Git tag sets the version in the signed binaries and `Loopflow.app`.
Workspace manifests stay at `0.0.0`. Untagged development builds report
`<nearest version>+<sha>`.

Each final deploys the website from its tag. To redeploy by hand,
pass a published release tag on `main`.

```bash
gh workflow run website-deploy.yml --ref main -f tag=v0.16.0
```

### Packaged migration order

GitHub tag archives rely on `rust/loopflow-storage/migration-order.txt` for
migration order. PR CI allows the file to trail `origin/main` as long as it
remains a prefix of the first-parent order. Release planning checks the full
order at the selected commit before building a candidate, promotion or final.

To check or refresh the snapshot from a full clone, run

```bash
git fetch origin main
git switch -c refresh-migration-order origin/main
uv run python scripts/check_migrations.py --write-package-order
git diff --exit-code rust/loopflow-storage/migration-order.txt
```

If the file changed, land it in a separate PR. Cut from the landed commit
with `-f ref=SHA` or wait for its `Packages (main)` run to succeed. If another
migration merged ahead of the refresh, repeat on updated `origin/main`.
Promotion keeps the candidate commit, so a stale candidate needs a new cut.

### Failure and retry

The build produces four native CLI packages and a signed, notarized Mac app.
Publication uses the credentials in the protected GitHub Actions environments.
[Signing and publishing credentials](../.github/CI.md#signing-secrets)

1. Create a draft GitHub Release, upload the seven assets, and verify their digests.
2. Publish the GitHub Release and create its tag.
3. Write the signed `appcast-preview.xml` and, for a final,
   `appcast-stable.xml` to R2. Both point to `Loopflow.dmg` on the GitHub Release.
4. Check the public downloads and appcast signatures, then run the containerized
   `install.sh` smoke test. A check can fail after publication.
5. For a final, deploy the website and verify its `/healthz` reports the
   final tag. A site deployment failure fails the release run.

If a run fails before publication, a fresh dispatch can use the same version.
The `candidate` and `final` inputs can pick up a fix on `main`. Promotion
rebuilds the selected candidate's commit. The new run replaces a draft whose
commit, notes, or assets differ.

If publication succeeds and a later step fails, `lf install` can see the
release while the app's updater is still behind. Re-run the failed jobs to
finish publishing with the original artifacts. If only the site deploy fails,
the same command retries it while the final is still GitHub Latest.

```bash
gh run rerun <run-id> --failed
```

## Shipped artifacts

| Artifact | Where | Versioned by |
|----------|-------|--------------|
| `lf-<target>.tar.gz` (4 targets) | GitHub Release | Release tag |
| `Loopflow.dmg` | GitHub Release | Release tag |
| `install.sh` | GitHub Release | Release tag |
| `SHA256SUMS` | GitHub Release | Release artifact bytes |
| `appcast-preview.xml`, `appcast-stable.xml` | R2 `downloads/` | That stream's release, EdDSA-signed |

`Loopflow.app` stamps `CFBundleShortVersionString` with the full version
(`0.17.0-rc.1` or `0.17.0`) and `CFBundleVersion` / `<sparkle:version>` with a
strictly increasing integer computed by `scripts/bundle_version.py`:

```text
((major * 1000 + minor) * 1000 + patch) * 1000 + stage
```

`stage` is `N` for `-rc.N` (`1`–`998`) and `999` for a final (`0.17.0-rc.1` →
`17000001`, `0.17.0` → `17000999`), because Sparkle stops comparing at `-` and
Apple requires numeric components.

## Streams

| Stream | What it is | How it moves |
|--------|------------|--------------|
| `dev` | Newest green `main` build | Every green `main` (`Packages (main)`) |
| `preview` | Newest published candidate or final | Every release |
| `stable` | Published final marked GitHub `Latest` | Every `promote=` or `final=` run |

```bash
lf install --dev        # follow green main (needs gh auth)
lf install --preview    # follow candidates and finals
lf install --stable     # switch back, keeping any newer installed build
curl -fsSL https://loopflow.studio/install.sh | sh -s -- --channel preview
```

A successful `lf install` with a stream flag saves the choice in the Home's
`config.yaml`, even when it keeps the installed build. Subsequent installs and
scheduled updates follow that stream. Fresh installs default to stable.
`install.sh` supports stable and preview.

On stable and preview, `Loopflow.app` checks its stream's appcast through
Sparkle. The release workflow signs the DMG with `SPARKLE_ED_PRIVATE_KEY` and
verifies the signature against `SUPublicEDKey` from the release commit.
The first launch after an update runs `lf install adopt` to migrate the store
and link the CLI into the bundle.

On dev or with `--revision <sha>`, `lf install` compares the green
`Packages (main)` commit with the main Machine's settled installation record.
If that revision is active, it skips downloads, promotion, and schedule updates.

```console
$ lf install
Checking the dev stream…
main: b0af86ad121f4167c918fa8fa61ed56a1c6a2acd is already installed.
```

Otherwise it downloads and promotes the CLI and, for macOS app installs, the
signed, notarized app. It reopens `Loopflow.app` if it was running. Private
Homes (`LF_HOME` or an alternate `HOME`) always download the CLI directly.

## Installing and local builds

```bash
uv run python scripts/install.py local         # build under local-bin/
LF_HOME="$(mktemp -d)" local-bin/lf work ls --all --json
```

`lf install` names each package as it downloads. In a terminal, release
downloads show a progress bar and dev downloads show GitHub CLI's activity
indicator.

`scripts/install.py local` builds this worktree's `lf` into
`<worktree>/local-bin/` and `Loopflow.app` into `local-bin/app.noindex/`, which
Spotlight never indexes. Local builds never change the installed CLI and never
migrate the main Machine. Use an explicit disposable `LF_HOME` for schema work.

Older installed CLIs still call `scripts/install.py refresh` after updating
`main`. That upgrade entry point delegates to `release/install.sh`, which
verifies the published artifacts and switches to them through the same
transaction. Stable and preview updates on the main Machine use the running
CLI's bundled installer with the selected release's checksums.

A private `LF_HOME` or an alternate `HOME` installs a standalone CLI.
[One main Machine](../docs/dev/machines.md#one-main-machine)

On the main Machine, installation refuses builds whose migrations are ahead
of `origin/main` or behind the store's applied migrations. The installer
checks the store before recovering a switch or downloading `Loopflow.dmg`.
The switch also snapshots the shared store, applies the build's migrations
to the copy, and expands every lifecycle reachable by placed open Work.
An unresolved flow or skill rejects the downloaded build before the installed
binaries move.

On a Mac with `Loopflow.app`,
`~/.local/bin/lf` links to the app's bundled `Contents/MacOS/lf`, so the
terminal and Desktop always run one build; elsewhere it links to the selected
build under `~/.lf/bin`. `lf install` switches to the complete signed bundle
through one recoverable installation switch, quitting and reopening Desktop
when necessary, including during scheduled updates. An interrupted switch
finishes recovery before considering another update. `--cli-only` and
`LF_INSTALL_CLI_ONLY=1` skip first-time Desktop setup. An existing app
updates with the CLI. A direct switch can reuse an installed bundle only when
its helper matches the downloaded build. Updates follow the app reached by the public
`lf` entry, preserving custom locations through ordinary and scheduled updates.
`LF_APPLICATIONS_DIR` supplies an explicit destination; `/Applications` is the
default for initial setup. On release streams, freshness checks the public link,
bundled helper identity, and store compatibility, as well as the app's release
version. A matching version string alone is insufficient.

`lf install` on stable or preview keeps a newer installed build and prints
both versions. An explicit `install.sh --version <X>` on the main Machine can
install an older build that knows the store's applied migrations and prints
the versions when replacing the installed CLI.

Running holders and Graphs keep their process images. A switch never kills
bundled `lf` processes; renamed bundles remain while they are in use. An
earlier build's holder keeps its terminals until their agents quit, and the new
server keeps speaking to it. Installed files and already-running processes can
therefore report different builds during an update. The switch retains prior
published artifacts for [installation recovery](../docs/dev/machines.md#one-main-machine).

If the planning protocol changes or a migration sets a reader floor,
`lf install` stops the server before migration and holds both Machine locks
until it selects the candidate. Additive updates restart the server after
migration. See [server updates and recovery](../docs/server.md#updates-and-disabled-background-access).

For a main Machine with a settled installation, `lf install --hold` or
`install.sh --hold` (also `LF_INSTALL_HOLD=1`) stops the previous server
before migration and keeps Desktop closed. A candidate must support the
flag. For an exact build, follow [Cutover verification](../docs/dev/cutover-verification.md).
Start the selected server with `lf install server` for local checks. Only
`lf server resume` ends the hold.

Installation schedules `lf install` daily with launchd or cron, keeping any
existing cadence. On Linux without crontab, installation reports that updates
and cleanup are unscheduled.
[Turning it off](../docs/ops.md#updates-and-scheduling) is a launchd step; on
Linux the next install adds the line back.

Installation also provisions a separate minute-based cleanup job:
`lf machine cleanup` reads completed Tasks' local retirement queue and exits after
one pass. It pins the installed executable and Machine home. Private Homes
skip account-wide scheduling. Cleanup does not update LF, and the updater
does not execute cleanup. See
[Task shell cleanup](../rust/loopflow-execution/src/transport/README.md#task-shells-and-completed-workspaces).

## What we took from other projects

Surveyed 2026-10-28 for LOO-669 (ideas only; no code taken); updated for
LOO-1223.

| Practice | Seen in | Here |
|----------|---------|------|
| Cut every release from `main`; no paired minor/patch snapshot | Docker, opencode, Codex alphas, Ghostty tip | Adopted: `candidate` and `final` default to the newest dev build, and promotion rebuilds the candidate's commit |
| Sign and publish in CI behind protected environments | Codex, OpenCode, t3code | Adopted: `signing`, `release`, and `website` are `main`-only GitHub Actions environments |
| Skip bad builds instead of yanking them | Claude Code, Rust | Adopted: candidates soak on `preview` until promoted; fixes ship forward as the next `-rc.N` |
| One appcast per stream, chosen by a setting | Ghostty | Adopted: `appcast-preview.xml` and `appcast-stable.xml` |
| Signed, notarized builds of `main` (`tip`) | Ghostty, Deno canary | Adopted: `Packages (main)` signs and notarizes the app for `dev` |
| Refuse newer-format data and name which side to update | Rex, Firefox | Installation refuses builds behind the store's applied migrations. Running holders and Graphs survive additive upgrades |
| A channel switch never installs older | 1Password, Claude Code `minimumVersion` | Stream updates keep newer builds. An explicit version can install an older build at the same store frontier |
| One install per machine; the app carries its CLI | Rex; Atuin's duplicate-install bugs | Adopted: `~/.local/bin/lf` links into `Loopflow.app` |
| Separate data per channel | Zed, Warp, VS Code | Declined: the store is the work model, and Tasks must not split by stream |
| Release branches and cherry-picks for hotfixes | Zed, Tailscale | Declined for now: fix forward on `main`; branch only when `main` can't carry the fix (Docker's rule) |

Evidence and links: `git show e03537f7ca:scratch/release-research.md`.
