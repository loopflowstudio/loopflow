# Plan: Install the driver's build on bare hosts in `lf machine add`

Task `900b91` · Follow-up from LOO-1291 (`28f73a847`).

## Outcome & demo

When interactive `lf machine add <target>` hits a bare SSH host with no `lf`, confirming the prompt installs the **driving Machine's exact build** (release, `main` dev build, or matching-platform local binary) through `rust/loopflow/src/lf/commands/install/remote.rs` instead of running `curl …/releases/latest/download/install.sh | sh`. After `lf machine add` finishes, `lf machine ls --check <label>` immediately reports matching builds with no version-mismatch warning.

### Headless acceptance check

Runs on any Machine, a live Mac included (nothing here promotes a real build):

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib lf::commands::install::remote:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test machine_commands interactive_add_offers_this_build broken_existing_lf_and_failed_install missing_lf_never_installs < /dev/null
```

The confirmed install itself is proven only on Linux CI, over real loopback OpenSSH (ignored on macOS, like the existing update test; do not run it with `--ignored` on a live Mac):

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test transport_tests ssh_shells::machine_add_bare_host_over_ssh_installs_the_drivers_build < /dev/null
```

## Probed facts (bare-host first-install steps)

Checked `release/install.sh`, `rust/loopflow/src/lf/commands/install.rs`, `rust/loopflow/src/lf/commands/install/published.rs`, `rust/loopflow/src/lf/commands/install/remote.rs`, `rust/loopflow/src/lf/commands/machine.rs`, `rust/loopflow-execution/src/installation/server.rs`, and `rust/loopflow-execution/src/runtime.rs`:

1. **Shell `PATH` setup:** `release/install.sh` never edits shell startup files (`.zshrc`/`.bashrc`/`.profile`). It only places `lf` in `$HOME/.local/bin/lf` and prints an `Add to PATH` hint if absent from `$PATH` (which never even fired in old `install_remote` because `remote_path()` had already added `$HOME/.local/bin` to `$PATH`). `lf install promote` creates `$HOME/.local/bin` via `commit_cli_symlink` (`fs::create_dir_all`), and all Loopflow SSH preambles (`lf_remote_path()` / `remote_path()` / `os_process::TOOL_DIRS`) already include `$HOME/.local/bin`.
2. **Initial `Loopflow.app` placement on macOS:** `lf install promote` already handles bare macOS first-install (`prior == None`, no `~/.lf/loopflow.db`, no existing `Loopflow.app`) when given `--app-source`, `--app-target`, and `--legacy-app-target`: it stages into `.Loopflow.app.noindex`, atomically commits to `/Applications/Loopflow.app` (or `$LF_APPLICATIONS_DIR/Loopflow.app`), registers with Launch Services (`lsregister -f`), links `~/.local/bin/lf -> Loopflow.app/Contents/MacOS/lf`, creates and migrates `~/.lf/loopflow.db` (seeding the local `MachineId`), and syncs skills. Installing `Loopflow.app` on macOS default Home is required for `SMAppService` server registration (`installed_cli_at` / `register_bundled`). On private Homes (`HOME != ~user` or custom `LF_HOME`), `install promote` enforces standalone CLI only (`app_source.is_none()`), matching `release/install.sh`.
3. **Server startup:** Neither `release/install.sh` nor `lf install promote` starts the server on a bare host (`refresh_after_promotion()` returns early when `~/.lf/machine.sock` is absent). `docs/server.md` explicitly states *"An inactive server stays off until needed"*; the first peer connection (`lf server connect`) calls `installation::server::ensure()` on demand (systemd/detached on Linux, `SMAppService` on macOS). Keeping lazy startup avoids failing `lf machine add` on macOS hosts awaiting Login Items approval and avoids leaking detached daemons on private Homes.
4. **Scheduling:** `release/install.sh` runs `"$dst" install schedule` best-effort (warning on failure) so persistent hosts get daily updates and the 1-minute `lf machine cleanup` job. `install promote` does not schedule. `InstallCommand::Schedule` is a no-op on private Homes. `install_bare` therefore runs `lf install schedule` as its own SSH command after promotion; rentals and `lf machine update` never do.
5. **Tokio runtime hazard (critical):** `MachineCommand::Add` currently runs inside `runtime::block_on(run_async(...))`, while `remote.rs::run_ssh` calls `runtime::block_on(...)` and `published.rs::matching_package` uses `reqwest::blocking::Client` on release builds. Calling either inside an active Tokio runtime panics. Moving `MachineCommand::Add` dispatch before `block_on(run_async(...))` — matching `MachineCommand::Update` — eliminates nested `block_on` and blocking-client panics on both dev and release builds.

## Noun inventory

Reviewed by `concept-review` before code. The domain has one operation — *put this Machine's build on that SSH host* — and one fact that varies: whether the host already has an identity.

| Noun | Disposition | Reason |
|---|---|---|
| `machine::install_remote` | **deleted** | Replaced by `install::install_bare`; removes `curl … install.sh \| sh` from `lf machine add`. |
| `RemoteTarget` (`remote.rs`, private) | **new, survives** | Where a package lands: validated `(os, arch, cli, app)`. The one value `matching_package` and `PROMOTE` need, whether or not the host had `lf`. |
| `RemoteInstall` (`remote.rs`) | **survives** (reshaped) | A host that already has `lf`: `RemoteTarget` plus its probed `id` and `version`. |
| `install_bare` (`remote.rs`) | **new, survives** | A host with no `lf`: probe a `RemoteTarget`, transfer, promote with no expected identity, then schedule. |
| `bootstrap_rental` (`remote.rs`) | **survives**, unchanged | Same operation with the arch known in advance and a digest returned. Folding it into `install_bare` is a deferred finding. |
| `PROMOTE` / `promotion_script` | **survives**, script unchanged | `promotion_script` takes `(&RemoteTarget, Option<&MachineId>)` in place of `Option<&RemoteInstall>`. No `schedule` toggle. |
| `schedule` flag in `PROMOTE` | **cut before it existed** | Scheduling is one more SSH command from `install_bare`; a flag would touch a script three callers share and need stderr `warning:` parsing. |
| Shell copy of `select_private_bin` in `BARE_PROBE` | **cut before it existed** | Would be the third copy of that rule (`install.sh`, `install.rs`). No SSH host lands in a private Home outside test fixtures, and the candidate's `install promote` already decides. |
| `LF_INSTALL_DIR` / `LF_INSTALL_CLI_ONLY` in `BARE_PROBE` | **cut before it existed** | They are arguments a person gives `install.sh` at that host's terminal. `lf machine add` cannot pass them, and a CLI-only Mac main Home cannot register its server (`SMAppService` needs the bundle). |
| `confirm_install` (`machine.rs`) | **survives** (updated) | Prompt becomes `No lf on <target>. Install lf <BUILD_VERSION>? [Y/n]: `. |
| `INSTALL_COMMAND` / `install_command` (`connection.rs`) | **survives for now** | Still the non-interactive `MissingLf` hint. It still installs the latest release; see Deferred findings. |

Migration-only pieces: **none** (no SQLite schema or wire DTO changes).

## Source of truth & affected surfaces

- **Canonical remote installer:** `rust/loopflow/src/lf/commands/install/remote.rs`, with `published::matching_package` as the single package resolver (release assets checked against `SHA256SUMS`, `Packages (main)` for dev builds via `gh`, same-platform CLI-only fallback to `current_exe()`).
- **The remote candidate owns the destination.** The driver proposes a target; `lf install promote` on the host decides private Home vs main Home, store compatibility, and the switch. The driver never re-derives those rules in shell.
- **Callers:**
  - **Bare SSH host** (`lf machine add <target>`, interactive terminal, not `-b`, not `--json`): `connection::probe` → `MissingLf` → `confirm_install` → `install::install_bare` → `connection::probe` again → register.
  - **Existing SSH host** (`lf machine update <label>`): `RemoteInstall::probe` + `update`, behavior unchanged.
  - **Rentals** (`rental.rs`): `bootstrap_rental`, behavior unchanged, never scheduled.
  - **Non-interactive `MissingLf`** (`-b`, `--json`, non-terminal, `lf machine ls --check`): never installs; returns the existing hint.
  - **`lf install`, `release/install.sh`:** unchanged.
- **What `BARE_PROBE` answers** (20s bound, same `lf_remote_path()` preamble as `PROBE`):
  1. `lf` is now on `PATH` → print `present`; `install_bare` returns `Ok(())` and the caller's second `probe` registers what is there. (Keeps today's recheck: another add may have installed it during the prompt.)
  2. `uname -s` / `uname -m`, parsed by the shared `parse_platform`.
  3. `cli` = `$HOME/.local/bin/lf` expanded.
  4. On Darwin, `app` = `${LF_APPLICATIONS_DIR:-/Applications}/Loopflow.app`; if its directory is missing or unwritable, fail before any download, naming the directory.
- **Absent & error states:**
  - Unsupported OS or arch → error from `parse_platform`; nothing transferred; registry unchanged.
  - Bare Mac, driver is a local build with no CI `Loopflow.dmg` → `matching_package`'s existing `lf install --dev` guidance.
  - Leftover `~/.lf/loopflow.db` ahead of this build → `install promote` refuses; registry unchanged.
  - `lf install schedule` fails after promotion → one `warning:` line naming `lf --machine <label> install schedule`; add still succeeds.
  - Host lands in a private Home (no real case found) → `install promote` takes its private branch and installs a standalone CLI; on a Mac the driver will have fetched a DMG it did not need. Accepted.

## Boundaries & security

- **Timeouts:** probe and schedule use `run_ssh` at 20s; transfer + `PROMOTE` uses `run_remote` at 300s; `bounded_ssh_args` keeps `BatchMode=yes`, `ConnectTimeout=10`, `ServerAliveInterval=10`/`ServerAliveCountMax=3`.
- **Security:**
  - Removes unpinned `curl …/releases/latest/download/install.sh | sh` from `lf machine add`.
  - Package checks are the existing ones: `SHA256SUMS` for releases, the exact revision's green `Packages (main)` run for dev builds, then on the host `--version`, `install preflight --json` revision, and on macOS `hdiutil verify` + `codesign --verify --deep --strict` + `spctl --assess`.
  - Probed `cli` and `app` go through the shared `validate_paths` (absolute, one line) and `sh_quote`.
  - `private` diagnostic redaction in `run_ssh` is untouched for rental callers.
  - Run `lf security-review` before shipping: remote shell and promotion paths change.
- **Tests never run the real `install promote` on a live Mac** (`AGENTS.md`; the existing `machine_update_over_ssh…` test is ignored on macOS for this reason). Anything that transfers the real `CARGO_BIN_EXE_lf` and promotes it carries that same `cfg_attr`.

## What goes

- `async fn install_remote` and the imports `INSTALL_COMMAND`, `install_command`, `remote_path` in `machine.rs`.
- The fake `remote/bin/curl` installer in `Machines::missing_remote` and in `broken_existing_lf_and_failed_installer_do_not_register_a_machine`, with the `installed` / `installer-attempted` marker files.
- The yes-installs half of `interactive_add_offers_install_defaults_yes_and_records_the_new_identity` (it proved the curl stand-in); the real yes path moves to `ssh_shells`.
- **Untouched:** `release/install.sh`, `PROMOTE`'s body, `install_private_cli`, server startup (`docs/server.md`).

## Passes

### Pass 1 — `install_bare` in `remote.rs`, `lf machine add` cutover, Mac-safe tests

1. **`install/remote.rs`:**
   - Factor `RemoteTarget { os, arch, cli, app }`, `parse_platform`, `validate_paths`; `RemoteInstall` holds `id`, `version`, `target`.
   - `promotion_script(&RemoteTarget, Option<&MachineId>, version, revision)`; the `None => "$HOME/.local/bin/lf"` arm goes, and `bootstrap_rental` passes a target whose `cli` is that literal shell word (or keeps a private constructor for it — the one place an unprobed path is allowed).
   - `BARE_PROBE` and `pub(in crate::lf::commands) fn install_bare(ssh: impl Fn() -> Command) -> Result<()>`: probe → `matching_package(os, arch, app.is_some(), dir)` → payload (tar with DMG when `app`) → promote with no expected identity → `"$HOME/.local/bin/lf" install schedule` as a separate `run_ssh`, warning on failure.
   - Unit tests, in the style of the two existing ones (`/bin/sh -c` as ssh, fake `uname`, stub candidate; no real promote, no network):
     - bare probe: Linux → CLI only; Darwin with writable `LF_APPLICATIONS_DIR` → app target; Darwin with unwritable one → error naming it; `lf` already present → no target; `SunOS` → error.
     - `promotion_script` with no expected identity installs to the probed `cli` and returns the receipt (extend `remote_promotion_checks_the_candidate_before_replacing_the_cli` rather than adding a sibling).
2. **`install.rs`:** re-export `install_bare`.
3. **`machine.rs`:**
   - `install_bare` must not run on the thread inside `runtime::block_on(run_async(..))` (probed fact 5). Either dispatch `MachineCommand::Add` before it, as `Update` is, or keep `Add` async and wrap the call in `tokio::task::spawn_blocking`; take whichever is the smaller diff. The failed-probe CLI test below is what proves there is no nested-runtime panic.
   - Replace `install_remote(target).await?` with `install_bare`; delete `install_remote` and its imports; update `confirm_install`.
4. **`tests/machine_commands.rs`** (all three run anywhere, none promotes):
   - `missing_remote` only removes the remote `lf`.
   - `interactive_add_offers_this_build_and_declining_registers_nothing`: PTY output contains `Install lf <BUILD_VERSION>?`; `n` leaves the registry at the local Machine.
   - `broken_existing_lf_and_failed_install_do_not_register_a_machine`: keep the broken-`lf` leg; replace the curl leg with a fake `remote/bin/uname` reporting `SunOS`, answer `y`, assert the error and an unchanged registry. This runs the real `install_bare` from the real CLI.
   - `missing_lf_never_installs_from_status_batch_json_or_nonterminal` stays green.

### Pass 2 — Real OpenSSH bare-host add, docs

1. **`tests/transport/ssh_shells.rs`:** `machine_add_bare_host_over_ssh_installs_the_drivers_build`, same `cfg_attr` as `machine_update_over_ssh_refuses_a_store_ahead_then_matches_the_driver`, destination has no `lf`: drive `lf machine add fixture` on a PTY, answer with Enter, then assert the installed entry reports `BUILD_VERSION`, the recorded `MachineId` is the destination's, and `lf machine ls --check fixture` prints `remote lf <local> / local lf <local>` with no `versions differ`.
2. **Docs (drafted ahead of code):**
   - `docs/ops.md` (*SSH machines, pools, and on-demand rentals* and *Keep remote Machines on the same build*)
   - `docs/lf-reference.md` (`lf machine add` summary)
   Verify examples and wording match final prompts/warnings after Pass 1.
3. Focused Cargo tests and `cargo fmt`.

## Deferred findings

For `ship-review`. None blocks the outcome.

- **The non-interactive hint still installs the latest release.** `lf machine add -b`, `--json`, and `lf machine ls --check` print `ssh <target> 'curl …/latest/download/install.sh | sh'` for `MissingLf` — the skew this Task removes, one path over. Options: (a) leave it, since it is the only fix that works without a terminal and `lf machine update` repairs the skew; (b) hint `lf machine add <target>` "in a terminal" and delete `INSTALL_COMMAND` / `install_command` (one string, one `ssh::dispatch_tests` row); (c) a consent flag such as `lf machine add --install` so batch callers get the same build — new behavior, separate outcome. Recorded assumption is (a).
- **`bootstrap_rental` is `install_bare` with the arch known up front.** Folding them costs one probe round trip per rental and touches the Daytona redaction path. Separate outcome, small.
- **Matching builds decay after the first scheduled update.** The new host follows `stable` by default while the driver may follow `dev`; `lf machine update` remains the repair. Whether an added Machine should follow its driver's build instead of its own stream is a product question, separate outcome.
- **A headless Mac may refuse the server until Login Items approval.** `install_bare` leaves the server lazy, so `lf machine add` succeeds and the first `lf --machine <label> …` reports the approval error. Same as `install.sh` today. Note only.
- **Private-Home SSH hosts** get a CLI-only install decided by the candidate, after an unneeded DMG fetch on macOS. No real case found. Note only.
