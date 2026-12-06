# Plan: Update a remote Machine to a build its driver can talk to

## Outcome & demo

One command — `lf machine update <name>` — updates an added remote Machine (macOS with or without `Loopflow.app`, Linux, or live Modal/Daytona rental) to the driving Machine's own build over a non-login SSH shell, leaving both Machines speaking the same protocol revision. **The rule: repair means making the two builds identical, and each direction has one command that does it.** Version-mismatch and incompatible-protocol hints name both: `lf machine update <name>` (this build goes to the remote) and `lf install --revision <sha>` / `lf install --version <tag>` derived from the remote's version string (the remote's build comes here). lf never orders two versions to guess which side is behind. Raw SSH fallbacks for unadded targets include `lf_remote_path()`. `lf install --version` / `--revision` install a pinned build locally without changing the recorded stream.

The one-step protocol window (`MIN_REVISION = 17`) from the Task brief is challenged by concept review and isolated as Pass 4; see `questions.md` question 5 before building it.

**Headless acceptance check (demo):**
1. Over loopback OpenSSH with a stripped non-login `PATH=/usr/bin:/bin:/usr/sbin:/sbin` (as in `rust/loopflow/tests/transport/ssh_shells.rs`), an added remote Machine running an older `lf` in `~/.local/bin` is probed by `lf machine status fixture`: stderr warns versions differ and prints both `lf machine update fixture` and the matching `lf install --revision <sha>` / `--version <tag>` (never bare `ssh -- ... 'lf install'`, never bare `lf install`). Running `lf machine update fixture` updates the remote `~/.local/bin/lf` to the driving build and verifies its `MachineId` and version; a follow-up `lf machine status fixture` reports matching versions with no warning.
2. (Pass 4 only) Focused Rust + Swift tests confirm a rev-17 client talking to the rev-18 server (and a rev-18 client talking to a rev-17 server fixture) negotiates revision 17, reads `task.status` / `machine.status`, and runs `task.run`, while a rev-18-only request (`session.transcript` missing `task`) fails per-request without dropping the connection, and a >1-step mismatch (`10–15` vs `17–18`) fails with `incompatible` naming the Machine and exact update command.

## Source of truth & affected surfaces

- **Installed build & promotion:** `lf install promote` on the target Machine remains the sole owner of the promotion lock, SQLite migration preflight (`Compatibility`), atomic CLI/app swap, and server refresh/fencing (`rust/loopflow/src/lf/commands/install.rs`). `lf machine update` never bypasses `promote` or mutates remote `config.yaml`'s recorded `stream`.
- **Artifact resolution:** `rust/loopflow/src/lf/commands/install/published.rs` owns mapping the current build (or a pinned `--version` / `--revision`) to verified release assets (`SHA256SUMS` + `lf-<target>.tar.gz` + optional `Loopflow.dmg`) or `Packages (main)` CI artifacts (`LOOPFLOW_MAIN_PACKAGE_RUN` / `gh run list --commit <40-hex-sha>`).
- **Putting a build on a remote Machine:** one function owns fetch (`matching_package`), stream over bounded SSH stdin, `install promote`, and verification of the installed `source_revision` via `install preflight --json`. Rental `attach` and `lf machine update` both call it; `INSTALL_PACKAGED_CLI` in `rental.rs` is absorbed. (`lf machine add`'s published-installer path stays as is; see Deferred findings.)
- **Version hints & connection status:**
  - `rust/loopflow-execution/src/machine/connection.rs` (`report_version` printing both repair commands, `update_command`, `ssh_update_command`, `probe_as`, `verify_target_as`)
  - `rust/loopflow-execution/src/machine/ssh.rs` (`Pipe::outdated`; the `ssh {} lf server status` hint at `:215` becomes `lf machine status <name>`)
  - `rust/loopflow-execution/src/machine/client.rs` (`unavailable_on` enriching `ErrorCode::Incompatible` with Machine name + both repair commands; the two `ssh {} lf server status` hints at `client.rs:876` and `:902` become `lf machine status <name>`)
  - `rust/loopflow/src/lf/commands/machine.rs` (`MachineCommand::Update`, `Add`, `Status`, `connection_status`, `MachineStatus.update_command`)
  - `rust/loopflow/src/lf/mod.rs` (`MachineCommand::Update`, `SelfCommand::Install` `--version`/`--revision`) and `rust/loopflow/src/bin/lf.rs`
  - `swift/LoopflowMac/Views/MachineConnections.swift` (decodes `MachineStatus.update_command: String`; wire shape unchanged)
- **Protocol compatibility window (Pass 4 only):**
  - `rust/loopflow-execution/src/machine/wire.rs` (`MIN_REVISION = 17`, `REVISION = 18`)
  - `swift/Loopflow/Services/ServerProtocol.swift` (`minRevision = 17`, `revision = 18`; must match `server_schema.json`'s `x-min-revision` per `ServerProtocolTests.theMirrorSpeaksTheDescribedRevision`)
  - `rust/loopflow/src/server/service.rs` (`negotiate`, `refused_operation`)
  - Fixtures: `tests/fixtures/dto/server_schema.json`, `tests/fixtures/dto/machine_status.json`, `rust/loopflow-execution/tests/fixtures/dto/server/{hello,welcome,status}.json`
- **Sibling hosts & session launches:**
  - **macOS SSH host with `Loopflow.app` (e.g., Mac mini):** remote probe detects `app_path` via symlink resolution (`*/Loopflow.app/Contents/MacOS/lf`) or `/Applications/Loopflow.app`; driver fetches `lf-<target>` + `Loopflow.dmg`, streams both in a tar archive over SSH stdin, verifies `hdiutil verify` + `codesign --verify --deep --strict` + `spctl --assess --type execute`, and passes `--app-source`/`--app-target`/`--legacy-app-target` to `install promote` (satisfying `include_installed_app` in `install.rs:2942`).
  - **Headless macOS (no `Loopflow.app`) & Linux SSH host:** `app_path` is empty; driver streams the `lf` binary only and runs `"$dir/lf" install promote --cli-target "$install_dir/lf" --sync-skills`.
  - **Modal & Daytona rentals:** live rentals are Linux hosts registered with pinned SSH routes (`lf-rental-<hex>` via `bounded_ssh_args`). `lf machine update` works on live rentals through the same path while suppressing the raw route in errors (`private = true`) so Daytona lease tokens never leak; ended rentals are refused before SSH. Initial attach in `rental.rs` shares `matching_package`.
  - **Local Machine (`route == "local"`):** refused with `"run \`lf install\` to update this Machine"`.
  - **Chat vs work sessions during update:** `promote` restarts/fences `lf server` cleanly without killing existing held work-session holders (`lf holder run`) or running Graphs; active agents keep their build and new launches use the promoted build.
- **Absent / error states:**
  - Unregistered selector -> `"machine <name> is not added; run \`lf machine add <name>\` first"`.
  - Identity mismatch on pre-update probe -> abort before transferring anything (`verify_identity`).
  - Remote already at exact build -> report already current, exit 0.
  - Remote on a different build, newer or older -> print `<name>: <remote version> → <local version>` and converge it. No version ordering and no "remote ahead" refusal.
  - Remote `promote` rejects because the remote store already applied migrations unknown to this build -> remote untouched; the message names `lf install --revision <remote sha>` (or `--version <remote tag>`) for this Machine. This preflight is the only downgrade guard.
  - Remote has `Loopflow.app` and driver is an unpushed/expired dev build with no CI `Loopflow.dmg` -> fail clearly before SSH (`"CI packages for <sha> are unavailable; update this Machine with \`lf install --dev\` first"`).

## Boundaries & security

- **Latency & bounds:** pre-update probe uses `bounded_ssh_args` (`BatchMode=yes`, `StrictHostKeyChecking=yes`, `ConnectTimeout=10`, `ServerAliveInterval=10`, `ServerAliveCountMax=3`) with a 20s timeout; remote upload + promotion uses a bounded timeout (300s) and `kill_on_drop(true)`. Remote `mktemp -d` and mounted DMG are cleaned up in a POSIX `trap ... EXIT`.
- **No downgrades past migrations:** `lf machine update` always runs the candidate's `install promote`, which fails closed under the exclusive promotion lock if the remote's SQLite store has migrations the candidate does not know, or if the candidate carries unmerged migrations on a shared store.
- **Zero wire defaults (Pass 4 only):** lowering `MIN_REVISION` from `18` to `17` adds no `#[serde(default)]` or fallback fields. Unchanged rev-17/18 operations (`task.status`, `task.run`, `run.admit`, `plan.*`, `machine.status`, `session.attach`) work across the 1-step window; the 4 rev-18-only operations (`session.transcript`, `session.transcript.chunk`, `session.steer`, `steer.delivery`) fail per-request via `refused_operation` / `ServerLink.answered` without closing the connection.
- **Security & privacy note:**
  - **Install & release publishing:** release assets are verified against `SHA256SUMS` before transfer; dev CI packages come only from `loopflowstudio/loopflow` `main-packages.yml` (`branch: main`, `status: success`) via authenticated `gh`; `Loopflow.dmg` on macOS is always verified with `hdiutil verify`, `codesign --verify --deep --strict`, and `spctl --assess --type execute` before promotion (no unsigned `.app` copy fallback).
  - **Untrusted input & shell safety:** `--version` is validated as `v?X.Y.Z(-rc.N)?`; `--revision` is validated as `7..=40` ASCII hex chars (short SHAs resolved to 40-hex via `gh api` only after hex validation); remote `install_dir` and `app_path` are validated as absolute paths without NUL/newlines and passed through `sh_quote`.
  - **Modal & Daytona credential forwarding / Tailscale auth:** `lf machine update` never forwards agent keys (`forward_agent = false`) or provider secrets, uses `bounded_ssh_args` with pinned rental host keys, and redacts raw rental routes in errors so Daytona lease tokens stay private. Mobile/Tailscale auth is unchanged.
  - **Test isolation:** all tests use disposable `HOME` + `LF_HOME` so `select_private_bin()` routes `install promote` into tempdirs and never touches `/Applications/Loopflow.app` or `~/.lf`.
  - Run `lf security-review` before publishing because installation/promotion and remote SSH scripting change.

## What goes

- Delete `release_number()` and its test in `rust/loopflow-execution/src/machine/connection.rs` with no replacement: nothing orders versions outside `published.rs`, whose `version_key` stays private to release selection.
- Delete `pub(crate) fn rental_cli` in `rust/loopflow/src/lf/commands/install/published.rs` (replaced by generalized `matching_package`), and `INSTALL_PACKAGED_CLI` in `rental.rs` (absorbed by the one remote-install function).
- Delete the broken bare `ssh -- '<target>' 'lf install'` string in `update_command()` and `tests/fixtures/dto/machine_status.json` (and update `rust/loopflow/tests/machine_commands.rs:783`).
- Delete the three `ssh <route> lf server status` hints (`client.rs:876`, `client.rs:902`, `ssh.rs:215`); they fail with `command not found: lf` in a non-login shell exactly like the hint in the repro.
- **Exclusions:** no rev-15/16 backwards-compatibility adapters (breaking Work-tree schema), no unsigned `.app` streaming when CI DMG artifacts expired, and no new Desktop UI button in this Task.

## Passes

### Pass 1: Hints that work and name both directions
- Delete `release_number`. `report_version(name, remote)` prints both repair commands when `remote != local`: `lf machine update <name>` and the pinned local install derived from the remote version string (`X.Y.Z+<sha>` -> `lf install --revision <sha>`; `X.Y.Z` / `X.Y.Z-rc.N` -> `lf install --version X.Y.Z`). `update_command(label)` emits `lf machine update <label>` (shell-quoted only when needed); `ssh_update_command(target)` includes `lf_remote_path()` for unadded `probe_as` failures. Pass the Machine's label in `machine.rs` (`Add`, `Status`, `connection_status`), `connection.rs` (`verify_target_as`), and `ssh.rs` (`Pipe::outdated`); update `tests/fixtures/dto/machine_status.json`.
- Enrich `ErrorCode::Incompatible` in `machine/client.rs` (`unavailable_on`) with the Machine name and both repair commands. The server's error `data.update` (`client` / `server`) only orders the two lines; when the remote build is unknown the local line is plain `lf install`.
- Replace the three `ssh <route> lf server status` hints with `lf machine status <name>`.
- **Verify:** unit tests for the derived commands (dev sha, release, rc) and a `machine_commands.rs` test that `lf machine status` on a skewed pair prints both commands and no bare `ssh … lf`.

### Pass 2: One owner for putting a build on a remote, and `lf install --version` / `--revision`
- Generalize `rental_cli` in `rust/loopflow/src/lf/commands/install/published.rs` into `matching_package(os, arch, needs_app, dir)` returning the staged CLI binary and optional verified `Loopflow.dmg` (GitHub Release + `SHA256SUMS`, `Packages (main)` via `LOOPFLOW_MAIN_PACKAGE_RUN` or `main_run(Some(sha))`, plus same-OS/arch CLI-only fallback to `current_exe()` when no CI package exists).
- Add one remote-install function (fetch -> stream over bounded SSH stdin -> `install promote` -> verify `source_revision` from `install preflight --json`) and move rental `attach` onto it, deleting `INSTALL_PACKAGED_CLI`. Rental-specific pieces (`first_contact` accept-new host key, lease redaction, `LF_RENT_LINUX_BIN` private wrapper) stay parameters of `attach`, not forks of the script.
- Add `--version <VERSION>` and `--revision <SHA>` to `SelfCommand::Install` (in the `stream` group, validated, short SHA resolved via `gh api`, never overwriting `~/.lf/config.yaml`'s `stream`), reusing `install_release_tag` and `main_build(Some(sha), ...)`.
- **Verify:** unit tests in `published.rs` covering release/dev/local-fallback target resolution, `--version`/`--revision` validation, and non-mutation of recorded `stream`; existing rental attach tests pass on the shared function.

### Pass 3: `lf machine update <name>`, loopback SSH tests, and docs
- Add `MachineCommand::Update { label: String }` in `rust/loopflow/src/lf/mod.rs` and implement it in `rust/loopflow/src/lf/commands/machine.rs`:
  - Resolve Machine, refuse local Machine and ended rentals, preserve `private` redaction for live rentals.
  - Run one bounded remote probe (`lf_remote_path()`): verify `MachineId`, read `os`, `arch`, `version`, `install_dir`, `app_path`.
  - Short-circuit if remote already matches driver build; otherwise print `<name>: <remote> → <local>` and converge, whichever is newer.
  - Call Pass 2's remote-install function: raw binary for CLI-only, or tar (`lf` + `Loopflow.dmg`) with `hdiutil verify` + read-only mount + `codesign` + `spctl` when `app_path` is present.
  - Surface store-ahead promotion refusals with the pinned `lf install --revision` / `--version` command for this Machine.
- Add integration tests in `rust/loopflow/tests/machine_commands.rs` and `rust/loopflow/tests/transport/ssh_shells.rs`:
  - End-to-end `lf machine update` over loopback OpenSSH with stripped non-login `PATH` (proving `lf machine status` -> `lf machine update` -> `lf machine status` succeeds).
  - Store-ahead promotion refusal, already-current no-op, MachineId mismatch abort, and ended-rental refusal.
- Reconcile the drafted user docs (listed under **User docs** below) with the final CLI output and flags.
- **Verify:** focused `cargo test`, `scripts/check_architecture.py`, `scripts/check_repo_rules.py`, and `lf security-review`.

### Pass 4 (challenged; build only if `questions.md` question 5 is answered "keep"): one-step protocol skew
- Lower `MIN_REVISION` to `17` in `rust/loopflow-execution/src/machine/wire.rs` and `ServerProtocol.minRevision` to `17` in `swift/Loopflow/Services/ServerProtocol.swift`; regenerate `tests/fixtures/dto/server_schema.json` and update `rust/loopflow-execution/tests/fixtures/dto/server/{hello,welcome,status}.json`.
- Write the rule beside the constant: a bump that only changes named operations leaves `MIN_REVISION`; a bump that changes a shape shared by status, lists or run moves it.
- **Verify:** Rust unit + server tests proving rev-17 client <-> rev-18 server negotiates 17, runs `task.status` and `task.run`, refuses rev-18-only `session.transcript` per-request without dropping the connection, and rejects rev-15 with `incompatible` + both repair commands; Swift `ServerProtocolTests` passes. A fixture written from this tree proves only the arithmetic, so also record one observed run of this build against the published `0c85961b13` package (a real rev-17 build) in `.lf/scratch/`.

## User docs

Drafted in place (Pass 4's challenged 1-step protocol window is intentionally omitted until `questions.md` question 5 is answered):

- `docs/ops.md` — `lf machine status` / `lf machine update <name>` workflow, example output, both-direction hints, macOS `Loopflow.app` / local-binary fallback, and migration-ahead refusal.
- `docs/getting-started.md` — `lf install --version <tag>` and `lf install --revision <sha>` (leaving `~/.lf/config.yaml`'s `stream` unchanged) and pointer to `lf machine update`.
- `docs/server.md` — quick-pick table entry and remote Machine build/protocol mismatch repair directions.
- `docs/workspaces.md` — unreachable Machine table row updated from `ssh <route> lf server status` to `lf machine status <name>`.
- `docs/troubleshooting.md` — remote Machine build/protocol mismatch bullet under **Desktop cannot connect**.
- `release/unreleased/session-chat-routing.md` — names `lf machine update <name>` and `lf install --version` / `--revision` for upgrading Machines together.

## Deferred findings

- **`lf machine add` installs the latest published release, not the driver's build** (`install_remote`, `machine.rs:626`), so first contact can create the skew this Task repairs. Could call Pass 2's function once it is confirmed that `install promote` covers what the installer does on a bare host (shell `PATH`, app on macOS). Separate outcome, small.
- **Revision 18 names two wire shapes on `main`:** `e85d51c4d3` and `e7966415a2` both say 18–18, and the second added required `effect` / `duration_ms` to transcript tool items. A repo rule failing when `tests/fixtures/dto/server_schema.json` changes against `origin/main` without a `REVISION` change would prevent it. Separate outcome, small; required if Pass 4 is kept.
- **Note, no case seen:** the iPhone app compiles its own revision range and is outside `lf machine update`; a laptop on an older build that updates the mini can leave a newer iPhone app refused.
