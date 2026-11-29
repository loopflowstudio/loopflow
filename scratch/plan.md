# LOO-1128: old sessions still prompt as "superseded.switch-…"

## What can be claimed at publication

Successful promotion and recovery run app convergence after the switch settles.
An already-installed build also runs it after preflight and identity checks
pass. Preview does no cleanup. Convergence nests legacy flat bundles and
removes idle copies. Existing nested `superseded.*` slots can remain while in use.
A slot is idle after the last process using its bundle exits. Closing one
conversation can leave its holder running and the slot on disk.

The macOS fixture kept a helper running through the move. Foundation reported
`Loopflow` for the moved bundle. The label in a live Apple permission dialog
from a pre-upgrade session remains unverified, as does which Apple popup
originally showed `superseded`. The change addresses the legacy bundle layout.

## What is wrong

#2022 changed where `lf install` parks a replaced `Loopflow.app`: from
`.Loopflow.app.noindex/superseded.<id>/Contents` (flat) to
`.Loopflow.app.noindex/superseded.<id>/Loopflow.app/Contents` (nested). It only
changed *future* retirements. A bundle parked flat before that build was
installed stays flat for as long as a process runs from it, and
`converge_release_app` only deletes a flat entry once nothing uses it
(`rust/loopflow/src/lf/commands/install.rs:1355`).

`lf holder run` processes live for days, so that is a long time. Read on this
Machine, 2026-11-29:

| slot | layout | bundle id | holder (started) | live sessions | Finder/`mdls` display name |
|---|---|---|---|---|---|
| `superseded.switch-2a87…` | flat | `com.loopflow.mac.dev` | pid 2409 (Nov 22 05:23) | 13 | `superseded.switch-2a8790…` |
| `superseded.switch-4625…` | flat | `com.loopflow.mac` | pid 12922 (Nov 22 05:31) | 12 | `superseded.switch-4625…` |
| 8 others | nested | `com.loopflow.mac` | one holder each | 1–15 | `Loopflow` |

#2022 merged Nov 22 21:59 UTC, after both flat holders were retired. Holders are
daemonized (ppid 1), so macOS attributes their agents' permission prompts
(`claude --chrome`, `agy`, `codex`) to the holder's bundle and names it by the
bundle directory. The flat one with the dev bundle id is the "Dev App" in the
report: a development-provenance `lf install` of `/Applications/Loopflow.app`.
TCC rows for `com.loopflow.mac.dev` run Nov 22–25.

The nested layout reports `Loopflow` through
`NSFileManager.displayNameAtPath`. `proc_pidpath` reports the moved path for
processes launched from `/Applications/Loopflow.app`. If the permission
dialog uses that name, nesting the bundle fixes the label for running processes.

Not checked: an on-screen prompt from a nested slot. Nobody was at the Machine,
and the unified log kept no TCC lines naming either layout.

## The change

Settled by `scratch/concept-review.html` (2026-11-29), which replaced the
kickoff's two-rename `nest.<id>` design.

1. **Retirement slots drop the word.** `retire_app_bundle` parks every retired
   bundle at `.Loopflow.app.noindex/<uuid>/Loopflow.app`. Existing nested
   `superseded.<id>/Loopflow.app` slots already display as Loopflow and drain
   normally.
2. **Flat slots nest in one rename.** In `converge_release_app`, before the
   existing pass, each scratch entry that is itself a bundle
   (`<entry>/Contents` exists, no `<entry>/<App>.app`): `lsregister -u` the flat
   path when `registered`, `mkdir .noindex/<fresh uuid>`, then one
   `rename(<entry>, <fresh>/<App>.app)`. A crash before the rename leaves the
   flat bundle (plus an empty slot the pass already removes); after it, the
   final layout. The flat branch of the pass (`else { stale.push(path) }`)
   then only sees non-bundle strays (an interrupted `promote.*`), removed as now.
   Running processes follow the rename.
3. **Convergence always runs.** `promote_from_installation` returns early at
   `active_install_matches_candidate` (`install.rs:2830`) without converging,
   still holding the promotion lock; call `converge_release_app` on
   `artifacts.app_target` there before returning. The published-stream path
   (`install/published.rs:121`, what the 09:00 refresh runs) goes through the
   same function, so today's "is already installed" refresh will clean up too.
4. **One owner for retired bundles.** `converge_release_app` owns every
   `.noindex` slot. Promotion and recovery settle the receipt's legacy app
   through `commit_installation_switch`, which also runs convergence after
   the receipt settles.
5. **Quiet `lsregister`.** Capture its output instead of inheriting stderr;
   log the failure at `warn` with the captured text. Today every install
   prints seven `failed to scan …: -10814 from spotlight` lines for already
   unregistered copies.

Choices made here, for review:
- A fresh UUID for new retirements and migrated flat slots. The kickoff's
  `superseded.` prefix needed a second rename and kept the word in
  `proc_pidpath`, crash reports and Activity Monitor.
- Existing nested `superseded.*` slots are not renamed; renaming them buys
  only path cosmetics and adds churn on every live holder.
- The two flat holders on this Machine are not renamed by hand; the next
  `lf install` carrying this change does it.

## Done when

- After `lf install`, every entry under `/Applications/.Loopflow.app.noindex/`
  holds a `Loopflow.app`, including slots whose processes are still running.
- Re-running `lf install` when the build is already installed does the same.
- A permission prompt raised by an agent in a session that predates the upgrade
  names Loopflow.
- Sessions in those slots keep running across the install.
- Idle slots, flat or nested, are still removed, and the `.noindex` container
  goes when the last one does.
- An install prints no `-10814` lines.

## Acceptance check

Unit test beside `bundle_replacement_stops_desktop_and_preserves_a_live_session_helper`
(`install.rs:1746`), same `TestProcess` fixture: start a helper from
`Applications/.Loopflow.app.noindex/superseded.switch-legacy/Contents/MacOS/lf`,
run `converge_release_app`, then:

- the process is alive and its executable path now ends
  `.Loopflow.app.noindex/<id>/Loopflow.app/Contents/MacOS/lf`
- `superseded.switch-legacy` is gone
- kill it, converge again: the slot and `.Loopflow.app.noindex` are gone

Update tests that assert a `superseded.` slot name for new retirements
(`installation.rs:1553` is a fixture path for `is_app_helper`, not a name
assertion; leave it). The already-installed convergence (item 3) has no unit
seam; cover it if an existing promote fixture reaches the early return,
otherwise the Demo shows it.

`cargo test -p loopflow --lib install::` (macOS; `running_app_processes` is a
stub elsewhere). `repeated_installs_leave_one_bundle_in_the_applications_folder`
keeps covering the idle flat entry.

## Demo

On this Machine, after installing the branch build:

```bash
ls /Applications/.Loopflow.app.noindex/*/          # Loopflow.app in all ten
for a in /Applications/.Loopflow.app.noindex/*/Loopflow.app; do
  mdls -raw -name kMDItemDisplayName "$a"; echo; done   # "Loopflow" each
ps -p 2409,12922 -o pid,lstart                     # both holders still up
lf install                                         # already installed: no -10814 lines
```

Then, in one of pid 2409's sessions, anything that raises a prompt (an agent
listing `~/Desktop` after `tccutil reset SystemPolicyDesktopFolder com.loopflow.mac.dev`)
shows "Loopflow". That prompt is the one fact only a person at the screen can
read; neither #2022 nor this Task has seen one from a nested slot.

## Surfaces

- `converge_release_app` and its tests, `rust/loopflow/src/lf/commands/install.rs`.
- `installation::is_app_helper` (`rust/loopflow-execution/src/installation.rs:799`)
  already excludes `.<App>.noindex/<slot>/<App>`; a flat helper never matched
  (`superseded.switch-x` does not end in `.app`), so nesting changes no answer.
- The switch receipt stores the current and legacy app targets. Retirement
  slots belong to the filesystem and convergence runs after the switch settles.

## Errors

A failed rename is logged and the slot stays flat for the next install, like
every other convergence failure. Unknown process ownership still retains the
bundle.

## Exclusions

- `~/Applications/Loopflow Dev.app` (`scripts/loopflow-dev.py`) is replaced in
  place and never parked; its prompts already say "Loopflow Dev".

## Security and privacy

Touches install, but only renames inside a directory `lf install` already owns
and already renames within. No credentials, no outbound data. `lf
security-review` not needed.

## Passes

**Pass 1 (done, 4401ef2b76):** items 1–5, the acceptance test
(`converge_release_app` tests at `install.rs:1815–1880`), `docs/dev/machines.md`.
A temp bundle with the installed plist displayed `superseded.switch-fixture`
before the rename and `Loopflow` after it (`displayName(atPath:)`).

**Pass 2 (done, 347d513a6):** one UUID retirement path and one switch
settlement path, including recovery from a persisted Settled receipt. The
recovery fixture checks that the installed bundle stays usable while old
bundles and `Concerto.app` are cleaned up. On macOS,
`cargo test -p loopflow --lib install::` passed 47 tests, with two
fixture entry points ignored.

The on-screen permission prompt remains for the Demo on this Machine.

**QA (ad8f123e29):** convergence on clones of the real signed app with a live
`lf server run` in a flat slot nests it, keeps it running and displays
"Loopflow". The first run deleted the live bundle: `proc_pidpath` reports
`/private/tmp`, the target said `/tmp`. `running_app_processes` now resolves
paths. The live `lf install` stays for the Demo: install authority follows the
OS account, so it cannot be sandboxed (`.lf/qa/mac-install.md`).

Concept review at 284b89364c: "No code mismatches remain in the area LOO-1128
owns." No implementation pass remains; its two other findings are the
Deferred findings below.

Choice for review (concept review Q2): the two flat holders on this Machine
are nested by installing this build (2a), not renamed by hand now (2b). 2b
fixes today's prompts sooner but is a hand edit the install does anyway.

Open, only a person can answer (review Q1): which popup showed
"superseded" — a permission prompt, a System Settings list, or a prompt from
a session started after Nov 22. The plan assumes the first.

## Deferred findings

- **Dev bundle id shared by two apps.** `scripts/install.py local` builds a
  `Loopflow.app` with `com.loopflow.mac.dev` (`swift/LoopflowMac/Info.plist`),
  the id of `~/Applications/Loopflow Dev.app`. One such build was promoted into
  `/Applications/Loopflow.app` on Nov 21 (slot `superseded.switch-2a87…`);
  `NSWorkspace.urlsForApplications(withBundleIdentifier:)` returns both, and
  they share TCC grants. Would take: a distinct id for `install.py local`
  builds, or `lf install` declining to place a non-`com.loopflow.mac` bundle at
  `/Applications/Loopflow.app`. Small PR in `install.rs` + `scripts/install.py`.
- **Retired bundles pile up behind long-lived holders.** 10 live `lf holder run`
  processes (Nov 21–28) pin 1.6 GB of retired apps and a 700 MB
  `loopflow.db.backup-remove_chapters-…`. Would take a holder rollover design:
  how idle sessions move to the current build's holder.
- **Stale install message.** `binaries.rs:394` tells people an
  `lf session serve` restarts on `lf resume`; sessions are now held by
  `lf holder run`. Text fix; belongs with the holder rollover work.
