# Plan: Install the driver's build on bare hosts in `lf machine add`

Task `900b91` · Follow-up from LOO-1291 (`28f73a847`).

## Outcome & demo

When interactive `lf machine add <target>` hits a bare SSH host with no `lf`, confirming the prompt installs the **driving Machine's exact build** (release, `main` dev build, or matching-platform local binary) through `rust/loopflow/src/lf/commands/install/remote.rs` instead of running `curl …/releases/latest/download/install.sh | sh`. After `lf machine add` finishes, `lf machine ls --check <label>` immediately reports matching builds with no version-mismatch warning.

### Headless acceptance check

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib lf::commands::install::remote:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test machine_commands interactive_add_offers_install_defaults_yes_and_records_the_new_identity broken_existing_lf_and_failed_installer_do_not_register_a_machine missing_lf_never_installs_from_status_batch_json_or_nonterminal < /dev/null
```

And on Linux (or directly with `--ignored` on macOS when `sshd` is available), real loopback OpenSSH bare-host add:

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test transport_tests ssh_shells::machine_add_bare_host_over_ssh_installs_the_drivers_build -- --ignored < /dev/null
```

## Probed facts (bare-host first-install steps)

Checked `release/install.sh`, `rust/loopflow/src/lf/commands/install.rs`, `rust/loopflow/src/lf/commands/install/published.rs`, `rust/loopflow/src/lf/commands/install/remote.rs`, `rust/loopflow/src/lf/commands/machine.rs`, `rust/loopflow-execution/src/installation/server.rs`, and `rust/loopflow-execution/src/runtime.rs`:

1. **Shell `PATH` setup:** `release/install.sh` never edits shell startup files (`.zshrc`/`.bashrc`/`.profile`). It only places `lf` in `$HOME/.local/bin/lf` and prints an `Add to PATH` hint if absent from `$PATH` (which never even fired in old `install_remote` because `remote_path()` had already added `$HOME/.local/bin` to `$PATH`). `lf install promote` creates `$HOME/.local/bin` via `commit_cli_symlink` (`fs::create_dir_all`), and all Loopflow SSH preambles (`lf_remote_path()` / `remote_path()` / `os_process::TOOL_DIRS`) already include `$HOME/.local/bin`.
2. **Initial `Loopflow.app` placement on macOS:** `lf install promote` already handles bare macOS first-install (`prior == None`, no `~/.lf/loopflow.db`, no existing `Loopflow.app`) when given `--app-source`, `--app-target`, and `--legacy-app-target`: it stages into `.Loopflow.app.noindex`, atomically commits to `/Applications/Loopflow.app` (or `$LF_APPLICATIONS_DIR/Loopflow.app`), registers with Launch Services (`lsregister -f`), links `~/.local/bin/lf -> Loopflow.app/Contents/MacOS/lf`, creates and migrates `~/.lf/loopflow.db` (seeding the local `MachineId`), and syncs skills. Installing `Loopflow.app` on macOS default Home is required for `SMAppService` server registration (`installed_cli_at` / `register_bundled`). On private Homes (`HOME != ~user` or custom `LF_HOME`), `install promote` enforces standalone CLI only (`app_source.is_none()`), matching `release/install.sh`.
3. **Server startup:** Neither `release/install.sh` nor `lf install promote` starts the server on a bare host (`refresh_after_promotion()` returns early when `~/.lf/machine.sock` is absent). `docs/server.md` explicitly states *"An inactive server stays off until needed"*; the first peer connection (`lf server connect`) calls `installation::server::ensure()` on demand (systemd/detached on Linux, `SMAppService` on macOS). Keeping lazy startup avoids failing `lf machine add` on macOS hosts awaiting Login Items approval and avoids leaking detached daemons on private Homes.
4. **Scheduling:** `release/install.sh` runs `LF_INSTALL_DIR="$install_dir" "$dst" install schedule` best-effort (non-fatal warning on failure) so persistent hosts get both daily updates and the 1-minute `lf machine cleanup` job. `InstallCommand::Schedule` is automatically a no-op on private Homes, and `kept_release_version` ensures `stable` never downgrades a newer `dev` build. Adding an optional `schedule` flag to `PROMOTE` gives bare persistent hosts parity with `install.sh` without scheduling anything on ephemeral rentals (`bootstrap_rental`) or re-scheduling on `lf machine update`.
5. **Tokio runtime hazard (critical):** `MachineCommand::Add` currently runs inside `runtime::block_on(run_async(...))`, while `remote.rs::run_ssh` calls `runtime::block_on(...)` and `published.rs::matching_package` uses `reqwest::blocking::Client` on release builds. Calling either inside an active Tokio runtime panics. Moving `MachineCommand::Add` dispatch before `block_on(run_async(...))` — matching `MachineCommand::Update` — eliminates nested `block_on` and blocking-client panics on both dev and release builds.

## Noun inventory

| Noun | Disposition | Reason |
|---|---|---|
| `machine::install_remote` | **deleted** | Replaced by `install::remote::install_bare`; removes the `curl … install.sh \| sh` code path from `lf machine add`. |
| `RemoteInstall` (`remote.rs`) | **survives** (reshaped) | Owns probed existing-host identity (`id`, `version`) plus shared `RemoteTarget` for `lf machine update`. |
| `RemoteTarget` (`remote.rs`, private) | **survives** | Distinct value shared by `RemoteInstall` and `install_bare`: validated `(os, arch, cli, app)` describing where a package lands and whether `Loopflow.dmg` travels with it. |
| `install_bare` (`remote.rs`) | **survives** | Distinct entry point for bare SSH hosts: runs `BARE_PROBE` (with race check if `lf` appeared during prompt, private-Home detection, and macOS `/Applications` writability check) then calls shared `transfer_and_promote(..., expected: None, schedule: true, private: false)`. |
| `bootstrap_rental` (`remote.rs`) | **survives** | Distinct Linux-only rental bootstrap returning the transferred CLI's SHA-256 digest for `rental.rs` server verification; shares `promote_remote` / `PROMOTE` (`schedule: false`). |
| `PROMOTE` / `promotion_script` (`remote.rs`) | **survives** (extended) | Single remote staging/verification/promotion script across `update`, `install_bare`, and `bootstrap_rental`; gains a `schedule` toggle (`1` for bare hosts, empty for updates and rentals). |
| `confirm_install` (`machine.rs`) | **survives** (updated) | Prompt text updated from "with the published installer" to `Install lf <BUILD_VERSION>? [Y/n]: `. |
| `INSTALL_COMMAND` / `install_command` (`connection.rs`) | **survives** | Still used by `FailureKind::MissingLf` diagnostics for non-interactive `lf machine add` and `lf machine ls --check`; no longer imported by `machine.rs`. |

Migration-only pieces: **none** (no SQLite schema or wire DTO changes).

## Source of truth & affected surfaces

- **Canonical remote installer:** `rust/loopflow/src/lf/commands/install/remote.rs`, using `published::matching_package` as the single package resolver for release builds (`SHA256SUMS`-verified GitHub Release assets), `main` dev builds (`Packages (main)` via `gh`), and same-platform CLI-only fallback (`current_exe()`).
- **Consumers & sibling paths:**
  - **Bare SSH host (`lf machine add <target>`, interactive terminal, not `-b`, not `--json`):** probes via `connection::probe`; on `FailureKind::MissingLf`, prompts via `confirm_install`, calls `install::install_bare`, then re-runs `connection::probe` to read the new `MachineId` and version and register the Machine.
  - **Existing SSH host (`lf machine update <label>`):** calls `RemoteInstall::probe` + `RemoteInstall::update` (unchanged behavior; shares `parse_platform`, `validate_paths`, `transfer_and_promote`, and `PROMOTE` with `schedule: false`).
  - **Cloud rentals — Modal, Daytona, RunPod, AWS (`rental.rs`):** calls `install::bootstrap_rental` (unchanged behavior; Linux CLI-only, `schedule: false`, Daytona `private: true` redacting SSH diagnostics, followed by `lf install server --profile-stdin` + digest check).
  - **Non-interactive `MissingLf` (`lf machine add -b`, `--json`, non-terminal, or `lf machine ls --check`):** never installs; returns `ConnectionFailure { kind: FailureKind::MissingLf }` with manual `install_command(target)`.
  - **Direct host bootstrap (`lf install`, `release/install.sh`):** unchanged; remains the standalone public installer when no driving Machine is involved.
- **Absent & error states:**
  - `lf` appears on the remote while waiting at the prompt -> `BARE_PROBE` prints `present\0`, `install_bare` returns `Ok(())` without overwriting, and `machine.rs`'s subsequent `probe` registers it.
  - Bare macOS main Home with unwritable `/Applications` (or `$LF_APPLICATIONS_DIR`) and `LF_INSTALL_CLI_ONLY != 1` -> `BARE_PROBE` fails fast before downloading `Loopflow.dmg`, naming the path and `LF_INSTALL_CLI_ONLY=1`.
  - Bare macOS main Home when driver is an unpushed local dev build without CI `Loopflow.dmg` -> `matching_package` returns the existing guidance (`update this Machine with 'lf install --dev' first`), matching `lf machine update` on Macs with `Loopflow.app`.
  - Bare host with a leftover `~/.lf/loopflow.db` ahead of the driver's build -> `lf install promote` refuses promotion before touching targets; local registry stays unchanged.
  - Remote `install schedule` fails (e.g., missing `crontab`, headless macOS without GUI launchd domain) -> emits `warning:` line (surfaced to stderr when `!private`), installation still succeeds.
  - Bare host with private Home (`HOME != ~user` or custom `LF_HOME`) and no `loopflow.db` -> `install_private_cli` installs the standalone binary without touching account `~/.lf` or `/Applications/Loopflow.app`; subsequent `lf machine id` requires an initialized private store (same as `install.sh` today; test fixtures seed `remote/.lf`).

## Boundaries & security

- **Timeouts & bounds:** `BARE_PROBE` uses `run_ssh`'s 20s timeout; payload transfer + `PROMOTE` uses `run_remote`'s 300s timeout; `bounded_ssh_args` enforces `BatchMode=yes`, `ConnectTimeout=10`, and `ServerAliveInterval=10`/`ServerAliveCountMax=3`.
- **Security and privacy (install & release publishing):**
  - Removes unpinned `curl …/releases/latest/download/install.sh | sh` execution from `lf machine add`.
  - Release packages are SHA-256 verified against the release's `SHA256SUMS` before SSH transfer; dev packages come from the exact `source_revision`'s green `Packages (main)` workflow run; `PROMOTE` verifies candidate `--version`, `install preflight --json` `source_revision`, and (on macOS) `hdiutil verify` + `codesign --verify --deep --strict` + `spctl --assess --type execute` before promotion, and `promote_remote` verifies the returned preflight receipt revision.
  - Probed `cli` and `app` paths are rejected unless absolute and single-line (`!contains(['\0', '\n', '\r'])`) and POSIX-quoted with `sh_quote`.
  - Private-Home detection in `BARE_PROBE` mirrors `install.rs::select_private_bin()` so private/test homes never write to `/Applications/Loopflow.app` or account `~/.lf`.
  - Daytona/Modal/RunPod credential forwarding, telemetry, and mobile/Tailscale server auth are untouched; `private` diagnostic redaction in `run_ssh` stays intact for rental callers.
  - Run `lf security-review` before shipping since remote SSH shell scripts and package promotion paths change.

## What goes

- Delete `async fn install_remote(target: &str)` in `rust/loopflow/src/lf/commands/machine.rs`.
- Remove unused imports `INSTALL_COMMAND`, `install_command`, and `remote_path` in `rust/loopflow/src/lf/commands/machine.rs`.
- Remove the fake `remote/bin/curl` installer shim from `Machines::missing_remote` and `broken_existing_lf_and_failed_installer_do_not_register_a_machine` in `rust/loopflow/tests/machine_commands.rs`.
- **Exclusions:** Do not modify `release/install.sh`, `connection::INSTALL_COMMAND`, `install_private_cli` store creation (`one_machine_tests.rs`), or server startup semantics (`docs/server.md`).

## Passes

### Pass 1 — Shared bare-host installer in `remote.rs` + `lf machine add` cutover + unit & CLI tests

Proves the mechanism end to end, including the Tokio runtime split and macOS/Linux/private-Home probe logic:

1. **`rust/loopflow/src/lf/commands/install/remote.rs`:**
   - Factor `RemoteTarget { os, arch, cli, app }`, `parse_platform`, `validate_paths`, and `transfer_and_promote` shared by `RemoteInstall::update` and new `install_bare`.
   - Add `BARE_PROBE` and `pub(in crate::lf::commands) fn install_bare(mut ssh: impl FnMut() -> Command) -> Result<()>`:
     - Handles `present\0` race check, platform detection, physical `HOME`/`LF_HOME` private-Home check, `$LF_INSTALL_DIR` / `$HOME/.local/bin/lf`, and macOS `Loopflow.app` target + writability check (`LF_INSTALL_CLI_ONLY` / existing bundle parity with `install.sh`).
   - Add `schedule` parameter to `promotion_script` / `PROMOTE` (`1` for `install_bare`, empty for `update` and `bootstrap_rental`), running `LF_INSTALL_DIR="${cli_target%/*}" "$cli_target" install schedule >&2` best-effort before printing the preflight receipt; forward `warning:` lines from `output.stderr` to stderr when `!private`.
   - Add unit tests in `remote.rs`:
     - `bare_probe` on simulated Linux, macOS main Home (writable vs unwritable `/Applications`, `LF_INSTALL_CLI_ONLY=1`, existing `Loopflow.app`), private Home (never selects app), and already-present `lf` race.
     - `promotion_script` with `schedule=1` runs `install schedule` (and keeps stdout receipt clean when scheduling fails) while `schedule=0` skips it.
2. **`rust/loopflow/src/lf/commands/install.rs`:**
   - Re-export `install_bare` alongside `bootstrap_rental`, `run_remote`, `RemoteInstall`.
3. **`rust/loopflow/src/lf/commands/machine.rs`:**
   - Dispatch `MachineCommand::Add` synchronously before `block_on(run_async(...))` (matching `MachineCommand::Update`) so `install_bare` never runs inside Tokio.
   - Replace `install_remote(target).await?` with `super::install::install_bare(ssh)` and delete `install_remote` + unused imports.
   - Update `confirm_install` to offer `lf <BUILD_VERSION>`.
4. **`rust/loopflow/tests/machine_commands.rs`:**
   - Update `missing_remote` (remove `remote/bin/curl` double; seed `remote/.lf` so the transferred real `CARGO_BIN_EXE_lf` reports its real `MachineId`).
   - Verify `interactive_add_offers_install_defaults_yes_and_records_the_new_identity` installs the exact driver binary (`BUILD_VERSION`), records its real `MachineId`, prints no `versions differ` warning on `lf machine ls --check mini`, and does not reinstall when `lf` is already present.
   - Update `broken_existing_lf_and_failed_installer_do_not_register_a_machine` to fail bare-host installation without `curl` (e.g., unwritable target / failing `uname`) and verify the local registry stays unchanged.
   - Keep `missing_lf_never_installs_from_status_batch_json_or_nonterminal` green.

### Pass 2 — Real OpenSSH bare-host test & docs

1. **`rust/loopflow/tests/transport/ssh_shells.rs`:**
   - Add `machine_add_bare_host_over_ssh_installs_the_drivers_build` (same `cfg_attr` as `machine_update_over_ssh_refuses_a_store_ahead_then_matches_the_driver`) over real loopback `sshd` with no `lf` on the destination: drives interactive `lf machine add fixture` over a PTY (`\n`), verifies the installed binary matches `CARGO_BIN_EXE_lf`, and verifies `lf machine ls --check fixture` reports `reachable  remote lf <local> / local lf <local>` with no version warning.
2. **`docs/ops.md`:**
   - Note in **Keep remote Machines on the same build** that interactive `lf machine add` on a host without `lf` offers to install this Machine's build through the same remote installer.
3. Run focused Cargo tests (`remote::`, `machine_commands`, `ssh_shells` as permitted by platform) and `cargo fmt`.
