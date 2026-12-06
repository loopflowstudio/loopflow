# Plan: Update a remote Machine to a build its driver can talk to

## Outcome & demo

One command — `lf machine update <name>` — updates an added remote Machine (macOS with or without `Loopflow.app`, Linux, or live Modal/Daytona rental) to the driving Machine's own build over a non-login SSH shell, leaving both Machines speaking the same protocol revision. Version-mismatch and incompatible-protocol hints name `lf machine update <name>` (or `lf install` when the driving Machine is behind), and raw SSH fallbacks for unadded targets include `lf_remote_path()`. Additionally, `lf install --version <tag>` and `lf install --revision <sha>` install a pinned build locally without changing the recorded stream, and protocol `MIN_REVISION` moves to `17` (`17–18`) so a pair skewed by one minor protocol step can still read status and run Tasks.

**Headless acceptance check (demo):**
1. Over loopback OpenSSH with a stripped non-login `PATH=/usr/bin:/bin:/usr/sbin:/sbin` (as in `rust/loopflow/tests/transport/ssh_shells.rs`), an added remote Machine running an older `lf` in `~/.local/bin` is probed by `lf machine status fixture`: stderr warns versions differ and prints `lf machine update fixture` (never bare `ssh -- ... 'lf install'`). Running `lf machine update fixture` updates the remote `~/.local/bin/lf` to the driving build and verifies its `MachineId` and version; a follow-up `lf machine status fixture` reports matching versions with no warning.
2. Focused Rust + Swift tests confirm a rev-17 client talking to the rev-18 server (and a rev-18 client talking to a rev-17 server fixture) negotiates revision 17, reads `task.status` / `machine.status`, and runs `task.run`, while a rev-18-only request (`session.transcript` missing `task`) fails per-request without dropping the connection, and a >1-step mismatch (`10–15` vs `17–18`) fails with `incompatible` naming the Machine and exact update command.

## Source of truth & affected surfaces

- **Installed build & promotion:** `lf install promote` on the target Machine remains the sole owner of the promotion lock, SQLite migration preflight (`Compatibility`), atomic CLI/app swap, and server refresh/fencing (`rust/loopflow/src/lf/commands/install.rs`). `lf machine update` never bypasses `promote` or mutates remote `config.yaml`'s recorded `stream`.
- **Artifact resolution:** `rust/loopflow/src/lf/commands/install/published.rs` owns mapping the current build (or a pinned `--version` / `--revision`) to verified release assets (`SHA256SUMS` + `lf-<target>.tar.gz` + optional `Loopflow.dmg`) or `Packages (main)` CI artifacts (`LOOPFLOW_MAIN_PACKAGE_RUN` / `gh run list --commit <40-hex-sha>`). Both `rental.rs` and `lf machine update` call one shared `matching_package` helper.
- **Version hints & connection status:**
  - `rust/loopflow-execution/src/machine/connection.rs` (`report_version`, `update_command`, `ssh_update_command`, `probe_as`, `verify_target_as`)
  - `rust/loopflow-execution/src/machine/ssh.rs` (`Pipe::outdated`)
  - `rust/loopflow-execution/src/machine/client.rs` (`unavailable_on` enriching `ErrorCode::Incompatible` with Machine name + command)
  - `rust/loopflow/src/lf/commands/machine.rs` (`MachineCommand::Update`, `Add`, `Status`, `connection_status`, `MachineStatus.update_command`)
  - `rust/loopflow/src/lf/mod.rs` (`MachineCommand::Update`, `SelfCommand::Install` `--version`/`--revision`) and `rust/loopflow/src/bin/lf.rs`
  - `swift/LoopflowMac/Views/MachineConnections.swift` (decodes `MachineStatus.update_command: String`; wire shape unchanged)
- **Protocol compatibility window:**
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
  - Remote ahead by `version_key` OR remote `promote` rejects because the remote store already applied migrations unknown to this build -> leave remote untouched and instruct `"update this Machine with \`lf install\`"`.
  - Remote has `Loopflow.app` and driver is an unpushed/expired dev build with no CI `Loopflow.dmg` -> fail clearly before SSH (`"CI packages for <sha> are unavailable; update this Machine with \`lf install --dev\` first"`).

## Boundaries & security

- **Latency & bounds:** pre-update probe uses `bounded_ssh_args` (`BatchMode=yes`, `StrictHostKeyChecking=yes`, `ConnectTimeout=10`, `ServerAliveInterval=10`, `ServerAliveCountMax=3`) with a 20s timeout; remote upload + promotion uses a bounded timeout (300s) and `kill_on_drop(true)`. Remote `mktemp -d` and mounted DMG are cleaned up in a POSIX `trap ... EXIT`.
- **No downgrades past migrations:** `lf machine update` always runs the candidate's `install promote`, which fails closed under the exclusive promotion lock if the remote's SQLite store has migrations the candidate does not know, or if the candidate carries unmerged migrations on a shared store.
- **Zero wire defaults:** lowering `MIN_REVISION` from `18` to `17` adds no `#[serde(default)]` or fallback fields. Unchanged rev-17/18 operations (`task.status`, `task.run`, `run.admit`, `plan.*`, `machine.status`, `session.attach`) work across the 1-step window; the 4 rev-18-only operations (`session.transcript`, `session.transcript.chunk`, `session.steer`, `steer.delivery`) fail per-request via `refused_operation` / `ServerLink.answered` without closing the connection.
- **Security & privacy note:**
  - **Install & release publishing:** release assets are verified against `SHA256SUMS` before transfer; dev CI packages come only from `loopflowstudio/loopflow` `main-packages.yml` (`branch: main`, `status: success`) via authenticated `gh`; `Loopflow.dmg` on macOS is always verified with `hdiutil verify`, `codesign --verify --deep --strict`, and `spctl --assess --type execute` before promotion (no unsigned `.app` copy fallback).
  - **Untrusted input & shell safety:** `--version` is validated as `v?X.Y.Z(-rc.N)?`; `--revision` is validated as `7..=40` ASCII hex chars (short SHAs resolved to 40-hex via `gh api` only after hex validation); remote `install_dir` and `app_path` are validated as absolute paths without NUL/newlines and passed through `sh_quote`.
  - **Modal & Daytona credential forwarding / Tailscale auth:** `lf machine update` never forwards agent keys (`forward_agent = false`) or provider secrets, uses `bounded_ssh_args` with pinned rental host keys, and redacts raw rental routes in errors so Daytona lease tokens stay private. Mobile/Tailscale auth is unchanged.
  - **Test isolation:** all tests use disposable `HOME` + `LF_HOME` so `select_private_bin()` routes `install promote` into tempdirs and never touches `/Applications/Loopflow.app` or `~/.lf`.
  - Run `lf security-review` before publishing because installation/promotion and remote SSH scripting change.

## What goes

- Delete `release_number()` in `rust/loopflow-execution/src/machine/connection.rs` (replaced by a shared version comparator that orders `major.minor.patch`, `-rc.N` < final, and final < `+sha`, shared with `published.rs`).
- Delete `pub(crate) fn rental_cli` in `rust/loopflow/src/lf/commands/install/published.rs` (replaced by generalized `matching_package` used by both `rental.rs` and `lf machine update`).
- Delete the broken bare `ssh -- '<target>' 'lf install'` string in `update_command()` and `tests/fixtures/dto/machine_status.json` (and update `rust/loopflow/tests/machine_commands.rs:783`).
- **Exclusions:** no rev-15/16 backwards-compatibility adapters (breaking Work-tree schema), no unsigned `.app` streaming when CI DMG artifacts expired, and no new Desktop UI button in this Task.

## Passes

### Pass 1: One-step protocol skew (`MIN_REVISION = 17`), version ordering, and working hints
- Lower `MIN_REVISION` to `17` in `rust/loopflow-execution/src/machine/wire.rs` and `ServerProtocol.minRevision` to `17` in `swift/Loopflow/Services/ServerProtocol.swift`; regenerate `tests/fixtures/dto/server_schema.json` and update `rust/loopflow-execution/tests/fixtures/dto/server/{hello,welcome,status}.json`.
- Replace `release_number` in `connection.rs` with full version ordering (`major.minor.patch`, `-rc.N`, `+sha`) and make `update_command(label)` emit `lf machine update <label>` (shell-quoted only when needed) for registered Machines and `ssh_update_command(target)` include `lf_remote_path()` for unadded `probe_as` failures. Pass the Machine's label in `machine.rs` (`Add`, `Status`, `connection_status`), `connection.rs` (`verify_target_as`), and `ssh.rs` (`Pipe::outdated`); update `tests/fixtures/dto/machine_status.json`.
- Enrich `ErrorCode::Incompatible` in `machine/client.rs` (`unavailable_on`) with the Machine name and exact update command (`lf machine update <name>` vs `lf install`).
- **Verify:** Rust unit + server tests proving rev-17 client <-> rev-18 server negotiates 17, runs `task.status` and `task.run`, refuses rev-18-only `session.transcript` per-request without dropping the connection, and rejects rev-15 with `incompatible` + actionable command; Swift `ServerProtocolTests` passes.

### Pass 2: Generalized matching-build acquisition and `lf install --version` / `--revision`
- Generalize `rental_cli` in `rust/loopflow/src/lf/commands/install/published.rs` into `matching_package(os, arch, needs_app, dir)` returning the staged CLI binary and optional verified `Loopflow.dmg` (GitHub Release + `SHA256SUMS`, `Packages (main)` via `LOOPFLOW_MAIN_PACKAGE_RUN` or `main_run(Some(sha))`, plus same-OS/arch CLI-only fallback to `current_exe()` when no CI package exists). Update `rental.rs` to call it.
- Add `--version <VERSION>` and `--revision <SHA>` to `SelfCommand::Install` (in the `stream` group, validated, short SHA resolved via `gh api`, never overwriting `~/.lf/config.yaml`'s `stream`), reusing `install_release_tag` and `main_build(Some(sha), ...)`.
- **Verify:** unit tests in `published.rs` covering release/dev/local-fallback target resolution, `--version`/`--revision` validation, and non-mutation of recorded `stream`.

### Pass 3: `lf machine update <name>`, loopback SSH tests, and docs
- Add `MachineCommand::Update { label: String }` in `rust/loopflow/src/lf/mod.rs` and implement it in `rust/loopflow/src/lf/commands/machine.rs`:
  - Resolve Machine, refuse local Machine and ended rentals, preserve `private` redaction for live rentals.
  - Run one bounded remote probe (`lf_remote_path()`): verify `MachineId`, read `os`, `arch`, `version`, `install_dir`, `app_path`.
  - Short-circuit if remote already matches driver build; refuse cleanly if remote is strictly ahead by version.
  - Fetch matching artifact(s) via `matching_package` and stream to remote `mktemp -d` over bounded SSH stdin: raw binary for CLI-only, or tar (`lf` + `Loopflow.dmg`) with `hdiutil verify` + read-only mount + `codesign` + `spctl` when `app_path` is present; run `"$dir/lf" install promote ... --sync-skills`.
  - Re-probe to confirm the updated version and `MachineId`; surface store-ahead promotion refusals with `"update this Machine with \`lf install\`"`.
- Add integration tests in `rust/loopflow/tests/machine_commands.rs` and `rust/loopflow/tests/transport/ssh_shells.rs`:
  - End-to-end `lf machine update` over loopback OpenSSH with stripped non-login `PATH` (proving `lf machine status` -> `lf machine update` -> `lf machine status` succeeds).
  - Ahead-remote refusal, already-current no-op, MachineId mismatch abort, and ended-rental refusal.
- Update `release/unreleased/session-chat-routing.md`, `docs/ops.md`, and `docs/server.md` to document `lf machine update <name>`, `lf install --version/--revision`, and one-step protocol skew.
- **Verify:** focused `cargo test`, `swift test`, `scripts/check_architecture.py`, `scripts/check_repo_rules.py`, and `lf security-review`.
