# LOO-1128: old sessions still prompt as "superseded.switch-…"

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

The nested layout does what #2022 intended: `mdls -name kMDItemDisplayName` and
`NSFileManager.displayNameAtPath` both answer `Loopflow` for every nested slot.
macOS reads the path at prompt time (`proc_pidpath` already reports the
`superseded.…` path for processes launched from `/Applications/Loopflow.app`),
which is how the rename caused the bug, and why a second rename cures it for
processes already running.

Not checked: an on-screen prompt from a nested slot. Nobody was at the Machine,
and the unified log kept no TCC lines naming either layout.

## The change

`converge_release_app` nests a flat slot that is still in use instead of
leaving it: `superseded.<id>/Contents` becomes
`superseded.<id>/<App>.app/Contents`, the layout new retirements already get.
Two renames inside `.Loopflow.app.noindex`, every intermediate state a valid
nested slot under some name:

1. `mkdir .noindex/nest.<id>`; rename `superseded.<id>` → `nest.<id>/<App>.app`
2. rename `nest.<id>` → `superseded.<id>`

A crash between them leaves `nest.<id>/<App>.app`, which the existing nested
branch already unregisters, retains while live and removes when idle. Running
processes follow the rename, as they did the first one.

Order inside `converge_release_app`: nest flat entries first, then run the
existing pass, so there is one layout by the time anything is unregistered or
removed. The flat branch of that pass (`else { stale.push(path) }`) goes; a
non-bundle stray in the scratch directory (an interrupted `promote.*` copy)
keeps being removed as now.

Choices made here, for review:
- Nest in place, keep the `superseded.` slot name. Passed over: renaming slots
  to an opaque id so the word cannot appear anywhere. It adds a third layout to
  clean up and nothing observed shows the slot name once the bundle is `.app`.
- No retirement-time change. `commit_app_bundle` and `retired_app_path` are
  already nested for both the switch id and the `pid-uuid` fallback.
- The two holders on this Machine were not renamed by hand; the next
  `lf install` carrying this change does it.

## Done when

- After `lf install`, every entry under `/Applications/.Loopflow.app.noindex/`
  holds a `Loopflow.app`, including slots whose processes are still running.
- A permission prompt raised by an agent in a session that predates the upgrade
  names Loopflow.
- Sessions in those slots keep running across the install.
- Idle slots, flat or nested, are still removed, and the `.noindex` container
  goes when the last one does.

## Acceptance check

Unit test beside `bundle_replacement_stops_desktop_and_preserves_a_live_session_helper`
(`install.rs:1746`), same `TestProcess` fixture: start a helper from
`Applications/.Loopflow.app.noindex/superseded.switch-legacy/Contents/MacOS/lf`,
run `converge_release_app`, then:

- the process is alive and its executable path now ends
  `superseded.switch-legacy/Loopflow.app/Contents/MacOS/lf`
- `superseded.switch-legacy/Contents` is gone
- kill it, converge again: the slot and `.Loopflow.app.noindex` are gone

`cargo test -p loopflow --lib install::` (macOS; `running_app_processes` is a
stub elsewhere). `repeated_installs_leave_one_bundle_in_the_applications_folder`
keeps covering the idle flat entry.

## Demo

On this Machine, after installing the branch build:

```bash
ls /Applications/.Loopflow.app.noindex/*/          # Loopflow.app in all ten
mdls -name kMDItemDisplayName \
  /Applications/.Loopflow.app.noindex/superseded.switch-2a87*/Loopflow.app   # "Loopflow"
ps -p 2409,12922 -o pid,lstart                     # both holders still up
```

Then, in one of pid 2409's sessions, anything that raises a prompt (an agent
listing `~/Desktop` after `tccutil reset SystemPolicyDesktopFolder com.loopflow.mac.dev`)
shows "Loopflow". That prompt is the one fact only a person at the screen can
read.

## Surfaces

- `converge_release_app` and its tests, `rust/loopflow/src/lf/commands/install.rs`.
- `installation::is_app_helper` (`rust/loopflow-execution/src/installation.rs:799`)
  already excludes `.<App>.noindex/<slot>/<App>`; a flat helper never matched
  (`superseded.switch-x` does not end in `.app`), so nesting changes no answer.
- Nothing stores a flat slot path: switch receipts carry `app_superseded` only
  while a switch is in flight, and convergence runs with none.

## Errors

A failed rename is logged and the slot stays flat for the next install, like
every other convergence failure. Unknown process ownership still retains the
bundle.

## Exclusions

- `~/Applications/Loopflow Dev.app` (`scripts/loopflow-dev.py`) is replaced in
  place and never parked; its prompts already say "Loopflow Dev". It shares
  `com.loopflow.mac.dev` with development `lf install` bundles, so one TCC grant
  covers both. Left alone.
- Ten holders across ten retired bundles is its own question (why sessions
  never move to the current build); not this Task.

## Security and privacy

Touches install, but only renames inside a directory `lf install` already owns
and already renames within. No credentials, no outbound data. `lf
security-review` not needed.

## Passes

One.
