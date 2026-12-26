# Skip downloading dev-stream artifacts when target main SHA is already installed

## Outcome & demo

When `lf install` runs on the `dev` stream (including the 5-minute `com.loopflow.refresh` LaunchAgent / cron schedule) or with `lf install --revision <sha>` on the main Machine, it compares the resolved `Packages (main)` run's `headSha` against the revision the Machine's installation record (`~/.lf-machine/install/active.json`) says is installed, before downloading `lf-<target>` or `Loopflow-dmg`. When the record is settled on that revision and the public `lf` still points at it, `lf install` downloads nothing, starts no promotion, leaves the schedule alone, prints `main: <sha> is already installed.`, and finishes in about a second (the `gh run list` call, measured at ~0.84s).

Anything else — different revision, no record, a record that is not settled or not activated — takes today's path unchanged: download, verify, promote. Promotion already repairs every such state.

**What a person sees in `~/.lf/logs/refresh.log`**, per no-op tick. Today:

```
Checking the dev stream…
Downloading lf-aarch64-apple-darwin…
Downloading Loopflow-dmg…
build b0af86ad1 on v0.16.1 is already installed (store /Users/jack/.lf/loopflow.db)
main: b0af86ad121f4167c918fa8fa61ed56a1c6a2acd
installed: /Users/jack/.local/bin/lf
Installation already scheduled: /Users/jack/Library/LaunchAgents/com.loopflow.refresh.plist
```

After:

```
Checking the dev stream…
main: b0af86ad121f4167c918fa8fa61ed56a1c6a2acd is already installed.
```

**Headless acceptance check:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --lib lf::commands::install < /dev/null
```
New tests prove, with a stub `gh` that fails on `run download`:
1. A settled main-Machine install (CLI-only, and macOS with `Loopflow.app`) whose record names `headSha` returns `Ok(false)` without `gh run download` and without spawning `install promote`.
2. Each way the record stops answering — another revision, `InstallSource::Development`, another store, no settled receipt, missing entry gate, public `lf` linked elsewhere, lingering `Concerto.app`, app expected but absent from the record (or the reverse), a `Switching` state — falls through to `gh run download` (the stub's failure is the proof).
3. Private-Home installs (`LF_HOME` / alternate `HOME`) keep direct-download behavior (`pinned_revision_installs_only_the_requested_build_without_switching_streams` and `one_machine_tests::private_stream_install_copies_the_cli_and_records_only_a_successful_install` stay green).

## Probes & measurements

Verified against this Machine:
- `gh run list --repo loopflowstudio/loopflow --workflow main-packages.yml --branch main --status success --limit 1 --json databaseId,headSha`: **0.84s**; returns the 40-char `headSha`.
- `~/.lf-machine/install/active.json` on the live Machine: `selection.source = published`, `selection.artifact_set.source_revision = b0af86ad121f4167c918fa8fa61ed56a1c6a2acd` (full 40 chars, same string `gh` returns), roles `cli`, `app`, `app_helper(lf)`. Reading and validating it is a JSON parse.
- `~/.lf/logs/refresh.log` holds 53 no-op ticks against 33 promotions; every no-op downloaded both artifacts, then promotion's own `active_install_matches_candidate` printed `… is already installed`. The answer existed before the download; it only lacked a way to be asked without bytes.
- `~/.lf-machine/install/receipts/` holds 194 receipts (1.7 MB); `active_selection_has_settled_receipt` parses all of them. Milliseconds today; grows with every promotion.
- `Loopflow.app/Contents/MacOS/lf` is 80 MB, `Loopflow` 40 MB. Hashing the bundle tree twice (`verify_selected_app_bundle`) is the seconds-scale part of a no-op promotion; link, gate and receipt checks are not.
- `lf install preflight --json` takes 0.67–1.18s (replays migrations in memory, compiles active Wave graphs).

## Noun inventory

| Noun | Disposition | Role / reason |
|---|---|---|
| `ActiveInstall` / `InstallSelection` / `ArtifactSet.source_revision` (`loopflow-execution::installation`) | survives — **the answer** | The Machine's one record of which build is installed. "Is revision R installed?" reads this and nothing else for identity. |
| `active_install_matches_candidate` (`install.rs`) | survives (split) | Promotion's already-installed predicate. Its non-byte half — published source, production store, settled receipt, entry gate, public link, app role presence, no `Concerto.app` — moves into one shared helper; this function keeps the candidate digest and full bundle verification on top of it. |
| `settled_published_revision` (name open; `install.rs`, `pub(super)`) | new, single owner | Returns the revision of the settled, still-activated published selection, or `None`. Built on the shared helper above. The only new concept. |
| `main_build` (`published.rs`) | survives (reshaped) | `Result<()>` → `Result<bool>` like `install_release`; on a main Machine asks `settled_published_revision` after `main_run` and returns `Ok(false)` on a match. |
| `Stream` / `Selection` / `main_run` (`published.rs`) | survive | Unchanged. |
| `is_current` / `has_release_app` (`published.rs`) | survive, **untouched** | Release-tag currentness. `ArtifactSet` carries no release tag, so a tag cannot be asked of the record without a tag→SHA lookup; see Deferred findings. |
| `InstalledTarget` enum | **deleted from plan** | Existed to push a second identity (revision) through `is_current`'s file probes. The record answers revision identity; the enum had one real variant per caller. |
| `has_installed_app` + `LoopflowSourceRevision` plist read | **deleted from plan** | A parallel identity source for the app. The record's `app` role and the public link already say which bundle is selected. |
| `is_settled_main_install(_at)` in `published.rs` | **deleted from plan** | Re-implemented `active_install_matches_candidate` in the file that does not own settlement. Collapsed into `settled_published_revision`. |
| `store_frontier_is_current` | **deleted from plan** | See Deferred findings: with revision R installed, downloading R again is not the remedy for a store that disagrees. |
| In-place reconcile tier (`is_current` → `promote_build` without download, dev path) | **deleted from plan** | Optimised a rare repair (matching files, unsettled record) that today's download-and-promote already performs. Not asked for; no observed case in `refresh.log`. |

No SQLite tables, columns, migrations, wire DTOs, CLI flags, config keys or files are added or changed.

## Source of truth & affected surfaces

- **Target revision:** `gh run list … --json databaseId,headSha` (`--commit <sha>` for `--revision`), as today.
- **Installed revision:** `installation::read_state(root)` → `Settled(active)` → `active.selection.artifact_set.source_revision`, accepted only when the selection is published, on `store::production_database_path()`, has a settled receipt, and is still activated (entry gate present, public `lf` link names the selected CLI or the app's helper, record's `app` role presence equals `app_destination(..).is_some()`, no `Concerto.app` beside the app target).
- **Absent / error states:** `Legacy`, `Switching`, unreadable or invalid record, or any failed activation check → `None` → download and promote as today. `recover_switch(None)?` still runs first.
- **Install paths:**
  - `dev` stream and `--revision` on a main Machine (macOS with app, macOS CLI-only, Linux): gain the pre-download check.
  - Private Homes: unchanged (`private == true` never reads the Machine's record).
  - `preview` / `stable` / `--version`: unchanged.
  - `lf machine update`, `release/install.sh`: unchanged.
- **Docs (edited):** `release/README.md` (Streams section and release-stream freshness qualifier).

## Boundaries & security

- **Latency & bandwidth per no-op tick:** one `gh run list`; zero `gh run download`, `hdiutil`, `codesign`, `spctl`, preflight subprocesses, tree hashes, `launchctl`/`crontab` calls.
- **No trust change for new bytes:** every download still passes `require_revision`, `require_promotable`, DMG verification and the promotion lock.
- **What the no-op trusts:** the installation record and the public link, both written only by promotion under its lock. It does not re-hash the 128 MB bundle each tick; today's tick does (inside promotion). A bundle whose resources were altered while its record and link stayed intact is repaired at the next green main build instead of within five minutes. Dirty builds cannot match: a `-dirty` revision is not a `headSha`, and a development promote records `InstallSource::Development`.
- No new outbound data, credentials or telemetry.

## What goes

- Nothing is removed from the product. `active_install_matches_candidate` loses the checks that move into the shared helper.
- **Exclusions:** promotion state machine, `is_current`, `has_release_app`, `remote.rs`, `release/install.sh`, `swift/`, `scripts/`, SQLite schema.

## Passes

**1 pass.**

1. In `rust/loopflow/src/lf/commands/install.rs`: extract the byte-free half of `active_install_matches_candidate` into a helper it calls, and add `pub(super) fn settled_published_revision(artifacts: &PromotionArtifacts<'_>) -> Result<Option<String>>` (or equivalent shape) on the same helper. Tests beside the existing `published_set` fixtures cover each `None` cause.
2. In `published.rs`: `main_build` returns `Result<bool>`; when `!private`, after `main_run` it compares `settled_published_revision` with `revision`, prints `main: <sha> is already installed.` and returns `Ok(false)`. Thread the bool through `Selection::Revision` and `Stream::Dev` in `install` so a no-op skips `schedule(None)`, as `install_release` already does when it keeps a build.
3. Stub-`gh` tests in `published::tests` for acceptance items 1–3.
4. `release/README.md` dev section (done in `write-docs`).
5. Focused Cargo tests and `cargo fmt --check`.

## Review targets

Plan review, no code yet. For the built review:

- A no-op dev tick spawns no subprocess other than `gh run list` (stub `gh` fails on `run download`; no `install promote`, no `install preflight`).
- "Already installed" is decided in one place: `published.rs` contains no reader of `active.json`, receipts, gates, `Info.plist` revision keys, or the migration ledger.
- `active_install_matches_candidate` and the new predicate share one helper; neither restates the other's checks.
- `is_current`, `has_release_app` and `install_release_tag` are byte-identical to `main`.

## Deferred findings

- **Store frontier on the no-op path (challenge to the first plan's fail-closed check).** Dropped. A settled record means promotion advanced the store for that build. A store that later disagrees (restored backup, foreign writer) is not fixed by re-downloading the same revision; if it should self-heal, that belongs to the server's startup check or an explicit `lf install` repair, with a real case in hand. Today's tick would re-run a switch on `PromoteAndMigrate`; after this change that waits for the next green main build.
- **Bundle tree not re-verified each tick.** Stated under Boundaries. If five-minute tamper repair matters, the cheaper owner is the entry gate, which already verifies artifacts at launch.
- **Schedule not re-ensured on a no-op.** A person on dev whose LaunchAgent was removed and who types `lf install` on an up-to-date Machine gets "already installed" and no schedule until the next green build. Matches `install_release` keeping a newer build. Alternative: gate the skip on the schedule file existing.
- **Release streams still pay ~5s on a no-op** (`is_current` → `promote_build`). They could ask the record too if `ArtifactSet` knew its release tag or the tag were resolved to a SHA. Separate outcome; daily cadence makes it cheap to leave.
- **Two "already installed" sentences** remain: promotion's `build b0af86ad1 on v0.16.1 is already installed (store …)` and the new `main: <sha> is already installed.` Could print the record's `build_label` to make them one sentence.
- **Receipts accumulate** (194 files, parsed in full on every check). Separate outcome: prune on settle, or have `active.json` reference its receipt.
