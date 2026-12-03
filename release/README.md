# Releases

```bash
gh workflow run release.yml --ref main -f candidate=0.17.0 && gh run watch
gh workflow run release.yml --ref main -f promote=v0.17.0-rc.1 && gh run watch
```

```bash
lf install                                   # your stream's newest build (stable by default)
lf install --preview                         # follow release candidates and releases
lf install --dev                             # follow green main builds (needs gh auth)
uv run python scripts/install.py local       # build only under local-bin/
LF_HOME="$(mktemp -d)" local-bin/lf wave list --json # explicit disposable experiment
```

A Loopflow release is a run of `.github/workflows/release.yml` started by hand
on `main`. There is no release PR, no daily release timer, and no release host:
the Git tag is the version, binaries and `Loopflow.app` stamp it at build time,
and workspace `Cargo.toml` and `pyproject.toml` hold `0.0.0`. Untagged builds
report `<nearest tag>+<sha>` from `git describe`.

`lf release run` no longer publishes Loopflow releases. Its host publisher and
scheduled `release-run` job have been retired; historical `release/vX.Y.Z/`
archives end at `v0.16.0`.

## Cutting and promoting a release

Every real version starts as a candidate on `preview`, then promotes by
rebuilding that exact commit with the final version.

**Cut a candidate** from the newest dev build with a bare `X.Y.Z` version:

```bash
gh workflow run release.yml --ref main -f candidate=0.17.0 && gh run watch
```

The workflow uses the commit from the newest successful `Packages (main)` run,
the same build `lf install --dev` selects. To cut a specific commit, pass its
SHA as `ref`. The commit must be on `origin/main`. You can name it even when
there is no successful `Packages (main)` run for that commit.

```bash
gh workflow run release.yml --ref main -f candidate=0.17.0 -f ref=<sha>
```

The release picks the next `vX.Y.Z-rc.N` tag, builds all four native `lf`
tarballs, signs and notarizes `Loopflow.dmg`, publishes a GitHub prerelease
with generated notes since the previous tag, uploads `Loopflow-0.17.0-rc.1.dmg`
to R2, writes `appcast-preview.xml`, and
verifies public downloads and `install.sh`. `appcast-stable.xml`,
`Loopflow-latest.dmg`, GitHub's `Latest` marker, and `loopflow.studio` stay
where they are.

**Promote a candidate** once it has soaked on `preview`, passing its candidate
tag:

```bash
gh workflow run release.yml --ref main -f promote=v0.17.0-rc.1 && gh run watch
```

Promotion checks that the candidate tag's commit is an ancestor of `origin/main`
and rebuilds that exact commit as `v0.17.0` so signed bytes, `lf --version`,
`Info.plist`, and Sparkle all carry the final version. It publishes `v0.17.0`
as GitHub `Latest` with generated notes since the previous real version, writes
both `appcast-preview.xml` and `appcast-stable.xml` plus `Loopflow-latest.dmg`,
and ends by deploying `loopflow.studio` from `v0.17.0` through
`.github/workflows/website-deploy.yml`.

Pass exactly one of `candidate` or `promote`. Only `candidate` accepts
`ref`. GitHub generates release notes. Edit them directly on the GitHub
Release page.

To redeploy the website by hand, pass a published release tag whose commit is
on `main`.

```bash
gh workflow run website-deploy.yml --ref main -f tag=v0.16.0
```

### Failure and retry

`release.yml` stages and verifies the release before making it public.

1. Create a draft GitHub Release, upload the seven assets, and verify their digests.
2. Publish the GitHub Release and create its tag.
3. Upload `Loopflow-<version>.dmg` to R2, then write the signed
   `appcast-preview.xml` and, for promotions, `appcast-stable.xml` and
   `Loopflow-latest.dmg`.
4. Check the public downloads and appcast signatures, then run the containerized
   `install.sh` smoke test. A check can fail after publication.
5. For a promotion, deploy the website and verify its `/healthz` reports the
   promoted tag. A site deployment failure fails the promotion run.

If a run fails before publication, a fresh dispatch can use the same version.
A candidate can pick up a fix on `main`. Promotion still rebuilds the selected
candidate's commit. The new run replaces a draft whose commit or assets differ.

If publication succeeds and a later step fails, `lf install` can see the
release while the app's updater is still behind. Re-run the failed jobs to
finish publishing with the original artifacts. If only the site deploy fails,
the same command retries that job with the promoted tag.

```bash
gh run rerun <run-id> --failed
```

## Shipped artifacts

Every release publishes `lf` and the **Loopflow desktop app** as peers — the
app is not a side artifact.

| Artifact | Where | Versioned by |
|----------|-------|--------------|
| `lf-<target>.tar.gz` (4 targets) | GitHub Release | Release tag |
| `Loopflow.dmg` | GitHub Release | Release tag |
| `install.sh` | GitHub Release | Release tag |
| `SHA256SUMS` | GitHub Release | Release artifact bytes |
| `Loopflow-<version>.dmg` | R2 `downloads/` | Release tag |
| `Loopflow-latest.dmg` | R2 `downloads/` | Promoted `stable` release |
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
| `preview` | Newest published release or candidate | Every `candidate=` or `promote=` run |
| `stable` | Newest promoted real version (GitHub `Latest`) | Every `promote=` run |

```bash
lf install --dev        # follow green main (needs gh auth)
lf install --preview    # follow release candidates and releases
lf install --stable     # back to the default
curl -fsSL https://loopflow.studio/install.sh | sh -s -- --channel preview
```

Stream pointers are derived directly from GitHub Releases rather than a
separate store: `--preview` and `install.sh --channel preview` pick the newest
non-draft release including prereleases, while `--stable` and the default
follow `releases/latest`. Candidates soak on `preview` until promoted, and
fixes ship forward as the next `-rc.N` — there is no automatic 7-day soak timer
and no `regressed-in:` hold.

A Machine follows one stream, recorded as `stream:` in `~/.lf/config.yaml`. A
flag switches it; `lf install` with no flag, `lf schedule`, and a rerun of
`install.sh` follow it, defaulting to `stable`. `install.sh` installs `stable`
or `preview`; `dev` comes from CI artifacts through `lf install --dev`, which
on a Mac installs that run's signed, notarized `Loopflow.app` with its `lf`.

The installed `Loopflow.app` updates itself through Sparkle from its stream's
appcast. `dev` has no appcast and runs no updater: each `lf install --dev`
replaces the app itself, quitting and reopening it when it runs. `release.yml`
writes `appcast-preview.xml` on every candidate and real version, and
`appcast-stable.xml` on promotion, signed with `SPARKLE_ED_PRIVATE_KEY` from
the `release` GitHub Actions environment against `SUPublicEDKey` in
`swift/LoopflowMac/Info.plist`. The app's first launch after an update runs
`lf install adopt`, which migrates the store and links `lf` into the new bundle
without moving files.

## Installing and local builds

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
transaction.

An install refuses a downloaded build carrying migrations `origin/main` has not added.
Explicit private Homes migrate themselves. The switch also snapshots the shared
store, applies the build's migrations to the copy, and expands every lifecycle
reachable by placed open Work. An unresolved flow or skill rejects the
downloaded build before the installed binaries move. On a Mac with `Loopflow.app`,
`~/.local/bin/lf` links to the app's bundled `Contents/MacOS/lf`, so the
terminal and Desktop always run one build; elsewhere it links to the selected
build under `~/.lf/bin`. `lf install` switches to the complete signed bundle
through one recoverable installation switch, quitting and reopening Desktop
when necessary, including during scheduled updates. An interrupted switch
finishes recovery before considering another update. `LF_INSTALL_CLI_ONLY=1`
skips initial Desktop setup on an app-free Machine; an existing app always
updates with the CLI. A direct switch can reuse an installed bundle only when
its helper matches the downloaded build. Updates follow the app reached by the public
`lf` entry, preserving custom locations through ordinary and scheduled updates.
`LF_APPLICATIONS_DIR` supplies an explicit destination; `/Applications` is the
default for initial setup. Freshness checks the public link, bundled helper
identity, and store compatibility, as well as the app's release version. A
matching version string alone is insufficient.

Running holders and Graphs keep their process images. A switch never kills
bundled `lf` processes; renamed bundles remain while they are in use. An
earlier build's holder keeps its terminals until their agents quit, and the new
server keeps speaking to it. Installed files and already-running processes can
therefore report different builds during an update. A switch retains the prior
published artifacts, which are
[not a rollback path](../docs/dev/machines.md#one-main-machine), and does not
restart Tasks or Graphs.

Installation schedules `lf install` daily with launchd or cron, keeping any
existing cadence. On Linux without crontab, installation reports that updates
and cleanup are unscheduled.
[Turning it off](../docs/ops.md#updates-and-scheduling) is a launchd step; on
Linux the next install adds the line back.

Installation also provisions a separate minute-based cleanup job:
`lf task retire` reads completed Tasks' local retirement queue and exits after
one pass. It pins the installed executable and Machine home; alternate `HOME`
or `LF_HOME` skips account-wide scheduling. Cleanup does not update LF, and the
updater does not execute cleanup. See
[Task shell cleanup](../rust/loopflow-execution/src/transport/README.md#task-shells-and-completed-workspaces).

## Automation rhythm

| Cadence | Workflow / command | What it does | Ships? |
|---------|--------------------|--------------|--------|
| Green `main` | `Packages (main)` | Builds all four native `lf` tarballs and signs/notarizes `Loopflow.dmg` bundling ARM64 `lf` | `lf install --dev` installs it; artifacts expire after 14 days |
| Manual (`main`) | `Release` (`release.yml`) | Builds and signs packages, publishes the release, DMG and appcasts, then deploys the site on promotion | Yes (`candidate=` → `preview`, `promote=` → `stable`) |
| During promotion or manual (`main`) | `Website deploy` (`website-deploy.yml`) | Deploys the supplied tag to Fly, verifies `/healthz`, rolls back on failure | Yes |
| Daily (13:17 UTC) | `Notarization check` (`notarization-check.yml`) | Checks Apple notarization credentials before a package build hits them | No |
| Local | `scripts/install.py local` | Builds `lf` and `Loopflow.app` into `local-bin/` | No |
| Local | `lf install` | Downloads, verifies, and switches to your stream's CLI and Mac app | Yes, installed Machine |

All signing, publishing, and website credentials sit in `main`-only GitHub
Actions environments (`signing`, `release`, `website`); see
[Signing secrets](../.github/CI.md#signing-secrets).

## What we took from other projects

Surveyed 2026-10-28 for LOO-669 (ideas only; no code taken); updated for
LOO-1223.

| Practice | Seen in | Here |
|----------|---------|------|
| Cut every release from `main`; no paired minor/patch snapshot | Docker, opencode, Codex alphas, Ghostty tip | Adopted: candidates default to the newest dev build, and promotion rebuilds the candidate's commit |
| Sign and publish in CI behind protected environments | Codex, OpenCode, t3code | Adopted: `signing`, `release`, and `website` are `main`-only GitHub Actions environments |
| Skip bad builds instead of yanking them | Claude Code, Rust | Adopted: candidates soak on `preview` until promoted; fixes ship forward as the next `-rc.N` |
| One appcast per stream, chosen by a setting | Ghostty | Adopted: `appcast-preview.xml` and `appcast-stable.xml` |
| Signed, notarized builds of `main` (`tip`) | Ghostty, Deno canary | Adopted: `Packages (main)` signs and notarizes the app for `dev` |
| Refuse newer-format data and name which side to update | Rex, Firefox | Declined: older `lf` keeps opening a newer store, and destructive changes are staged |
| A channel switch never installs older | 1Password, Claude Code `minimumVersion` | Partly: no install compares versions, so a switch, or a scheduled run on a Machine ahead of its stream, may install older |
| One install per machine; the app carries its CLI | Rex; Atuin's duplicate-install bugs | Adopted: `~/.local/bin/lf` links into `Loopflow.app` |
| Separate data per channel | Zed, Warp, VS Code | Declined: the store is the work model, and Tasks must not split by stream |
| Release branches and cherry-picks for hotfixes | Zed, Tailscale | Declined for now: fix forward on `main`; branch only when `main` can't carry the fix (Docker's rule) |

Evidence and links: `git show e03537f7ca:scratch/release-research.md`.
