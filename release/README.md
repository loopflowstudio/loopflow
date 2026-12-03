# Release artifacts

```bash
mkdir -p release/unreleased
$EDITOR release/unreleased/DECISIONS.md
lf release run 0.1.0             # first release; no seed tag needed
lf release run patch
lf release notes 0.13.0 --preview  # inspect the cycle since v0.12.0
lf release run minor             # close the patch cycle, then publish its minor
find release -maxdepth 2 -type f | sort
```

```bash
scripts/bootstrap-cron-host.sh infrastructure  # preflight, schedules, one telemetry run
launchctl list | grep loopflow.cron            # macOS: LaunchAgents; Linux: crontab -l
```

```bash
lf install                                   # your stream's newest build (stable by default)
lf install --preview                         # switch to every release as it ships
lf install --stable                          # switch back (keeps a newer installed build)
curl -fsSL https://loopflow.studio/install.sh | LF_HOME=/tmp/lf-test/.lf LF_INSTALL_DIR=/tmp/lf-test/bin sh -s -- --channel preview  # sandboxed CLI install
uv run python scripts/install.py local        # build only under local-bin/
LF_HOME="$(mktemp -d)" local-bin/lf wave list --json # explicit disposable experiment
cat release/SCHEDULE.md      # hosted-build and cron-host release boundaries
```

`lf install` names each package as it downloads. In a terminal, release downloads
show a progress bar and dev downloads show GitHub CLI's activity indicator.

`scripts/install.py local` builds this worktree's `lf` into `<worktree>/local-bin/`
and `Loopflow.app` into `local-bin/app.noindex/`, which Spotlight never indexes.
Local builds never change the installed CLI and never migrate the main Machine.
Use an explicit disposable `LF_HOME` for schema work.

Older installed CLIs still call `scripts/install.py refresh` after updating
main. That upgrade entry point delegates to `release/install.sh`, which verifies
the published artifacts and promotes them through the same transaction.

Promotion refuses a candidate carrying migrations origin/main has not added, as
well as any candidate whose known migrations are behind the store's applied
migrations. For already-shipped releases, `install.sh` checks the candidate's
`install preflight --json` before `recover-switch` or downloading
`Loopflow.dmg` and refuses when `compatibility.kind` is `current` with a
`frontier` different from `latest_known_migration`. Ordinary store opens remain
tolerant so already-running holders and Graphs survive additive upgrades.
Explicit private Homes migrate themselves. Promotion also snapshots the shared store, applies candidate migrations to the
copy, and expands every lifecycle reachable by placed open Work. An unresolved
flow or skill rejects the candidate before the installed binaries move.

When `LF_HOME` names a directory other than the account's `~/.lf`, or `HOME`
differs from the OS account's home, `install.sh`, `lf install` and `lf install
promote` stay inside that private Home: they verify the CLI archive, place `lf`
at the target CLI path, record `stream:` in `${LF_HOME:-$HOME/.lf}/config.yaml`,
print `Run it with LF_HOME=<private-home>`, and stop. No DMG is downloaded, no
candidate runs `recover-switch`, `promote` or `schedule`, and
`/Applications/Loopflow.app`, `~/.local/bin/lf`, `~/.lf`, `~/.lf-machine/install`,
launchd/cron and the running server stay untouched. With no `LF_INSTALL_DIR`,
the shell installer defaults to `$HOME/.local/bin` for an alternate `HOME`
and `$LF_HOME/bin` for a private `LF_HOME` under the account's usual `HOME`.
Setting `LF_INSTALL_DIR` alone moves the entry on the main Machine.

On a Mac with Loopflow.app, `~/.local/bin/lf` links to the app's bundled
`Contents/MacOS/lf`, so the terminal and Desktop always run one build; elsewhere
it links to the selected build under `~/.lf/bin`. `lf install` promotes the complete
signed bundle through one recoverable installation switch, quitting and reopening
Desktop when necessary, including during scheduled updates. An interrupted switch
finishes recovery before considering another update. `--cli-only` and
`LF_INSTALL_CLI_ONLY=1` install or update only `lf` and never download or
replace `Loopflow.app`, even when an app is already installed. Direct promotion
can reuse an installed bundle only when its helper matches the candidate.
Ordinary updates follow the app reached by the public `lf` entry, preserving custom
locations through ordinary and scheduled updates. `LF_APPLICATIONS_DIR` supplies
an explicit destination; `/Applications` is the default for initial setup.
Freshness checks the public link, bundled helper identity and store compatibility,
as well as the app's release version. A matching version string alone is insufficient.

```console
$ lf install --stable
stable v0.16.0 is older than the installed 0.17.0; keeping it
stream: stable (recorded in ~/.lf/config.yaml)

$ sh release/install.sh --version 0.16.0
Installing lf (aarch64-apple-darwin)...
replacing 0.16.1 with older 0.16.0
Installed to ~/.local/bin/lf
```

`lf install` on `stable` or `preview` compares the stream's tag against the
installed version before downloading; when the stream is older, it keeps the
installed build, records the stream, and prints both versions. Installing an
explicit older version on the main Machine (`install.sh --version <X>`) succeeds
only while it is still at the store's migration frontier and prints both builds.

Running holders and Graphs keep their process images. Promotion never kills
bundled `lf` processes; renamed bundles remain while they are in use. An earlier
build's holder keeps its terminals until their agents quit, and the new server
keeps speaking to it. Installed files and already-running processes
can therefore report different builds during an update. Promotion retains the
prior published artifacts, which are [not a rollback path](../docs/dev/machines.md#one-main-machine),
and does not restart Tasks or Graphs.

Use `release/` to keep the rationale and notes for each shipped version close
to the code.

`lf release run` owns the portable lifecycle: exact change evidence, version
intent, an isolated release PR, the tag, and observed completion. This
repository owns migration checks and preparation in `.lf/config.yaml`, plus
package builds, signing, notarization, uploads, deployment, smoke tests, and
secrets in its workflows and scripts.

The dedicated release host runs its installed `lf` and follows `dev`, so
release fixes reach it from green main. On a Machine that follows another
stream, `lf install --dev` before releasing with a fix the installed build
lacks: a main build refuses a store missing main's migrations.

Failed release-PR checks enter the same watched CI repair as `lf pr land`.
Release preparation still rebuilds version metadata when main advances.
Blocked repairs retain their checkout so `lf release run` can resume the work.
The scheduled `release-run` Flow executes the release operation directly;
its failed result cannot be hidden by a successful agent report.

The repository names the logical `loopflow-release-publisher` command. The
maintained Machine supplies that executable on PATH and keeps its credential
provider and selectors untracked. `lf release run` invokes its read-only
`check` before changing release state, so missing host authority fails closed.

| Path | What it does |
|------|--------------|
| `release/unreleased/DECISIONS.md` | Append-only ledger for release-worthy intent and policy decisions during the current cycle |
| `release/vX.Y.Z/DECISIONS.md` | Archived copy of that ledger for one shipped version |
| `release/vX.Y.Z/NOTES.md` | Archived copy of the release notes generated for that version |
| `RELEASE_NOTES.md` | Always-latest release notes at the repo root |

## Shipped artifacts

Every tagged release publishes `lf` and the **Loopflow desktop app** as peers —
the app is not a side artifact.

| Artifact | Where | Versioned by |
|----------|-------|--------------|
| `lf-<target>.tar.gz` | GitHub Release | `Cargo.toml` |
| `Loopflow-<version>.dmg` | R2 `downloads/` + GitHub Release | tag |
| `Loopflow-latest.dmg` | R2 `downloads/` | the `stable` release |
| `appcast-preview.xml`, `appcast-stable.xml` | R2 `downloads/` | that stream's release, EdDSA-signed |
| `SHA256SUMS` | GitHub Release | release artifact bytes |
| `loopflow` crate | crates.io | `Cargo.toml` |

`Loopflow.app`'s `CFBundleShortVersionString`/`CFBundleVersion` are stamped from
the release version at build time (`RELEASE_TAG`), so the app reports the same
version as `lf --version` — no separate manifest to bump or drift.

## Streams

| Stream | What it is | How it moves |
|--------|------------|--------------|
| `dev` | Newest green main build | Every green main |
| `preview` | Newest published release | Every release |
| `stable` | GitHub's Latest marker | The daily release run or `lf release promote`, to the newest release published at least 7 days ago that no regression covers |

Publishing never marks a release Latest (`gh release edit --latest=false`).
After each run, including one with nothing to release, `lf release run` moves
`stable` forward for a target with `completion: github-release`, the same move
`lf release promote` makes on demand. Neither moves it back: a Latest set ahead
by hand stays until a newer release soaks.
Before moving the marker it runs the publisher's `promote --tag <tag>`, which
points `Loopflow-latest.dmg` at that release's DMG after checking it against
`SHA256SUMS`. A failed promotion leaves the marker for the next run.
`releases/latest` and the website's download link serve `stable`.

```bash
lf install --dev        # follow green main (needs gh auth)
lf install --preview    # follow every release
lf install --stable     # back to the default
curl -fsSL https://loopflow.studio/install.sh | sh -s -- --channel preview
```

A Machine follows one stream, recorded as `stream:` in `~/.lf/config.yaml` (or
`${LF_HOME:-$HOME/.lf}/config.yaml` in a private Home) once the install or keep
succeeds. A flag switches it; `lf install` with no flag, `lf schedule` and a rerun of
`install.sh` follow it, `stable` when none is recorded. `install.sh` installs
`stable` or `preview`; `dev` comes from CI artifacts through `lf install --dev`,
which on a Mac installs that run's signed, notarized Loopflow.app with its `lf`.
Installation schedules `lf install` daily with launchd or cron, keeping any
existing cadence. On Linux without crontab, installation reports that updates
and cleanup are unscheduled.
[Turning it off](../docs/ops.md#updates-and-scheduling) is a launchd step; on Linux the next
install adds the line back.

Installation also provisions a separate minute-based cleanup job: `lf task retire`
reads completed Tasks' local retirement queue and exits after one pass. It pins
the installed executable and Machine home; private Homes (custom `LF_HOME` or
alternate `HOME`) skip account-wide scheduling. Cleanup does not update LF, and the updater does not
execute cleanup. See [Task shell cleanup](../rust/loopflow-execution/src/transport/README.md#task-shells-and-completed-workspaces).

The installed Loopflow.app updates itself through Sparkle from its stream's
appcast. `dev` has no appcast and runs no updater: each `lf install --dev`
replaces the app itself, quitting and reopening it when it runs. Publishing writes `appcast-preview.xml`;
`promote` writes `appcast-stable.xml`, both signed with the publisher's
`SPARKLE_ED_PRIVATE_KEY` (Doppler) against the `SUPublicEDKey` in
`swift/LoopflowMac/Info.plist`. The app's first launch after an update runs
`lf install adopt`, which migrates the store and links `lf` into the new bundle
without moving files.

```bash
lf release regress v0.15.3 "Sessions lose their name"  # creates the label if needed, files the issue
lf release issues v0.15.3                              # what it carries, and what each issue holds
lf release issues                                      # every open regression
lf release promote --dry-run                           # what would move, or what holds it
lf release promote                                     # checks soak and regressions, then moves stable
gh issue edit 12 --add-label regressed-in:v0.15.3      # mark an existing bug
gh issue close 12 --reason completed                   # the fix landed
gh issue close 12 --reason "not planned"               # it was not a regression
```

A regression is a GitHub issue on the repository being released, labelled with
the release it regressed in; the label is all it takes. While it is open,
`stable` stays below that release. Closing it as completed makes the first
release published afterwards eligible once it soaks; releases in between still
carry the bug and stay skipped. Closing it as not planned or as a duplicate, or
removing the label, drops the hold. Every Machine reads the same issues. The run
logs which issue holds `stable`. When GitHub can't be read, the release still
publishes, `stable` stays put, and `lf release status` says why; `lf release
check` and `lf release promote` fail.

## What we took from other projects

Surveyed 2026-10-28 for LOO-669 (ideas only; no code taken).

| Practice | Seen in | Here |
|----------|---------|------|
| Cut every release from main; no paired minor/patch snapshot | Docker, opencode, Codex alphas, Ghostty tip | Adopted: a minor is a bigger number cut from main like any release |
| Stable is a pointer to a build that already shipped, moved forward, never rebuilt | Claude Code, Rust, Zed, Deno | Adopted: `stable` follows releases ≥ 7 days old |
| Skip bad builds instead of yanking them | Claude Code, Rust's regression labels | Adopted: a `regressed-in:vX.Y.Z` issue holds `stable` below a regression |
| One appcast per stream, chosen by a setting | Ghostty | Adopted: `appcast-preview.xml` and `appcast-stable.xml` |
| Signed, notarized builds of main (`tip`) | Ghostty, Deno canary | Adopted: `Packages (main)` signs and notarizes the app for `dev` |
| Refuse newer-format data and name which side to update | Rex, Firefox | Split: running older `lf` keeps opening a newer store while destructive changes are staged; installation refuses any candidate behind the store's applied migrations |
| A channel switch never installs older | 1Password, Claude Code `minimumVersion` | Adopted for streams: `lf install` keeps a newer installed build when its stream is behind; explicit `install.sh --version` at the same store frontier installs and prints both builds |
| One install per machine; the app carries its CLI | Rex; Atuin's duplicate-install bugs | Adopted: `~/.local/bin/lf` links into Loopflow.app |
| Separate data per channel | Zed, Warp, VS Code | Declined: the store is the work model, and Tasks must not split by stream |
| Release branches and cherry-picks for hotfixes | Zed, Tailscale | Declined for now: fix forward on main; branch only when main can't carry the fix (Docker's rule) |
| Notes accrue as work lands | Zed `Release Notes:`, VS Code | Already here: `release/unreleased/DECISIONS.md` |
| Unsigned build jobs, signing only on attested artifacts | opencode | Already close: the cron host signs and publishes; CI builds |

Evidence and links: `git show e03537f7ca:scratch/release-research.md`.

## Automation rhythm

| Cadence | Workflow | What it does | Ships? |
|---------|----------|--------------|--------|
| Green main | `Packages (main)` | Builds every native `lf` tarball for the commit, extracts each package, and smoke-tests `--version`; signs and notarizes a Loopflow.dmg bundling the ARM64 `lf` | `lf install --dev` installs it; artifacts expire after 14 days |
| Daily | Loopflow host `release-run` crontab line | Checks host credentials and that no GitHub Actions secret can be read from a branch, opens and lands a patch release when commits landed, waits for hosted builds, then publishes and deploys | Yes |
| Tag | `Release build` | Builds and smoke-tests the four native tarballs on GitHub's target machines; stores workflow artifacts for the host publisher | No |
| Local | `scripts/install.py local` | Build `lf` and `Loopflow.app` into `local-bin/` | No |
| Local | `lf install` | Download, verify, and promote the stable control plane and Mac app | Yes, installed Machine |

GitHub owns compilation, credential-free except the `dev` app: `Packages (main)`
signs and notarizes it with the Developer ID and notary secrets of the `signing`
environment, which only `main` can use ([Signing secrets](../.github/CI.md#signing-secrets)).
The maintained Loopflow host owns the release's
credentialed boundary: DMG signing/notarization, crates.io, R2, Fly deployment,
and the GitHub Release. It deploys the website from the exact tag and requires
`/healthz` to report that tag. If the proof fails it restores the previous Fly
image and leaves the release incomplete. Publishing the non-draft GitHub
Release records an external effect.

The publisher controller runs from current main while its source path is the
leased exact-tag worktree. This lets an incomplete immutable tag resume with a
release-plumbing repair without changing the code or artifacts being shipped.
An ambiguous Fly command result is accepted only when `/healthz` and the root
page prove the exact tag; rollback starts only after that production proof
fails.

The daily run is idempotent. No merged changes settles only after the published
baseline and current required verification pass. Selection uses fetched origin
without resetting caller commits, index, or working files. If a tag's hosted
build succeeded but publishing stopped, the next run downloads that run's
artifacts and resumes the same tag instead of cutting another patch.
Scheduled overlap deferrals retain the next due time from the firing
obligation's calendar and Machine. That observation reserves no execution; if the
obligation has closed, the continuation names its opportunity repair command
on the original Machine instead.
Preparation, publication, and public verification retain the publisher checkout
lease in their child processes. If the controller dies, ordinary checkout
removal remains blocked until those children exit; unrelated checkouts remain
independent.
If a publisher launcher exits while a descendant survives, controller cleanup
also preserves the checkout and reports its path for later cleanup.
Configured repository verification and preparation hooks retain both the target
lock and their checkout lease, including preparation during PR rebuild. A
surviving hook keeps cleanup and another release blocked until it exits.
Manifest lockfile updates (`cargo update --workspace` and `uv lock`) retain both
locks during preparation, so their surviving children also keep the checkout
available and competing releases deferred.
Notes generation passes both locks through its nested CLI to the provider.
Its exact JSON input remains in `.lf/prompts/` under a unique name, so a surviving
provider can finish after launcher failure without losing its checkout or input.
PR rebuild uses the same exact-source recovery checks as candidate preparation:
divergent local branches and dirty existing checkouts remain intact for repair.
If creation returns an unexpected HEAD, retain its checkout and branch for
inspection before retry; a creation hook may still own work there.
Source fetches, checkout creation, rebuild resets and cleanup retain their held
locks through surviving Git children. Source checkout creation stays local;
it never synchronizes or resets the caller's main checkout. Release preparation
owns the explicit commit and branch push.
Release PR creation, base/title/body edits, readiness and auto-merge commands
retain the target lock. During preparation they retain the checkout lease too,
so a surviving command keeps that checkout available until it exits. Preparation
stages, commits and pushes with both locks retained by Git children, then shared
PR finalization creates the review surface
with the release title and notes. Resuming a release re-arms a PR whose request
a person removed, retaining the target lock. While waiting, release follows the
landing's merge decision: only a person's dequeue or disable stops it; an
eviction or other dropped request goes to CI repair, which re-arms.
CI repair keeps the same landing and reserved Session/Process. Release-owned
repairs inherit both locks through a direct child launch, so a surviving repair
continues to exclude publication and checkout removal after controller death.
The release waits for that repair’s process evidence before continuing.
Task merge-request revocation and failed-finalization compensation carry the
same held locks. Revocation completes before a new head is pushed or durable
settlement intent is cleared; interrupted attempts retain that intent for retry.

Tag pushes, candidate-ref changes, workflow submissions, and GitHub publication
commands retain the release target's lock in their child process. If the
controller dies during one of these operations, another release invocation
defers until the surviving child exits. Other repositories and targets remain
independent.
Manual tag and publication commands record intervention on pending scheduled
releases. Nested publisher calls reusing the active lock preserve the owning
execution's provenance.

A valid interrupted candidate resumes unchanged. Cached packaged binaries must
still pass candidate installation preflight before reuse or publication. Each
check runs the exact packaged ARM64 Linux CLI in a new Ubuntu 24.04 container,
with networking disabled and no host mounts or forwarded credentials. Preparation
uses the same check. Docker must be running; rejection or failed cleanup stops
preparation/publication. This proves fresh Linux-account preflight, not macOS
installation; native macOS packaging and smoke checks remain separate.

Required headless Desktop checks remain in gate and CI; the optional UI-host
exercise is not a publication prerequisite.
The publisher retains candidate hashes and gate evidence before external writes.
Its `verify --tag <tag>` mode checks the public asset set and hashes, the
versioned DMG, the latest DMG when the tag is `stable`, website release identity,
crate version, and installed `lf` version and selected bytes in a disposable
Linux container. Scheduled settlement uses `reconcile --tag <tag>`:
it repairs missing crate/versioned-DMG publication and stale website/latest-DMG
stages from the exact source and verified public artifacts, then repeats read-back.
Website repair requires this tag to remain the newest published release. Unavailable services
and conflicting immutable bytes fail without overwriting them. A crash after
publication does not require signing again or republishing GitHub assets just to
obtain a receipt. Public assets do not substitute for required verification.

A failed build or publisher preparation keeps the version. Tagged releases must
finish or report their recovery blocker; the controller neither rewrites their
tags nor skips ahead to another version. Publisher progress goes to stderr. The
publisher owns repository-specific source and publication facts; the release
controller owns version selection and retries.
The runner leases that tag's publisher worktree until the publisher exits, so
concurrent re-entry and worktree cleanup cannot remove a checkout still in use.

The first release requires an explicit version, such as `0.1.0` or `1.0.0`.
With no matching target tag, its changes and notes include first-parent history
from repository start through the selected source, including the root commit.
Target areas still filter that history. Existing manifest versions need no reset;
the requested version owns the release. Notes and previews use the same initial
range when no target tag exists, unless `--prev-tag` supplies a base.

A minor release cuts from current main like any other release and runs the
target's `prepare` hooks. It may carry code merged after the latest patch; no
closing patch is published first. Patch notes compare against the preceding
release, while minor notes cover the whole cycle since the preceding `.0` tag.
A missing cycle baseline is reported explicitly. `lf release run minor` and an
explicit minor version such as `lf release run 0.13.0` behave the same.

Notes previews print Markdown to stdout and progress to stderr, without
changing manifests or release archives.
For an existing version, previews end at its tag and read historical release
context. Unreleased versions end at HEAD.

Append to `release/unreleased/DECISIONS.md` only when the change captures durable intent: policy choices, scope calls, paths not taken, or decisions a contributor would cite months later. Skip bug-fix churn and mechanical edits.

Interactive runs may append those decisions as they happen. Headless runs do
not. If `release/unreleased/` exists, `lf release run` promotes it to
`release/v<version>/`, uses `DECISIONS.md` to shape the narrative notes, and
writes the final notes to both `RELEASE_NOTES.md` and
`release/v<version>/NOTES.md`. The exact first-parent commit range is always
the shipped-behavior ledger; matching PRs add narrative context. If the
decisions directory is absent, the same commit evidence still produces notes.

Scheduled releases prefer the same agent-backed `release-notes` skill. Missing
CLIs, provider cooldowns, rate limits, quota exhaustion, authentication loss,
and provider outages select concise deterministic notes instead of stranding a
verified patch release. Release-note source context is capped at 128 KiB and
the resulting notes/merge-queue body at 60 KiB; omission counts travel with the
agent context. Unknown skill failures, stale-version output, missing output,
and oversized notes still block the release gate.

`lf release status` reports narrative notes, degraded-but-safe deterministic
notes, missing unsafe notes, or an unmarked legacy archive separately from the
workflow and GitHub Release status.
