# Plan: Protect unpushed and uncommitted changes in every linked Workspace before rental give-back (9ecb07 / Q3a)

## Outcome & demo

Before giving back a rented Machine on either path — explicit `lf machine ondemand end <label>` or automatic soft-deadline / drained return (`rental::recovery::reconcile` / `check`) — Loopflow inspects every registered repository, live Workspace, and linked Git worktree on that rental, plus live recorded processes across all harnesses. Unforced deletion is refused whenever any checkout has dirty tracked changes, untracked files, local-only commits (including on a clean linked checkout, detached `HEAD`, or unchecked-out local branch), or an incomplete/unverifiable inventory. Clean checkouts (including checkouts holding gitignored `.lf/scratch/` notes or internal `refs/lf/*` refs) still return normally after exporting Session history and scratch. `lf machine ondemand end <label> --force` retains the explicit discard choice. Provider hard deadlines and billing (`guardian.py`, `sandbox.py`, `Rental::deadline`, `Rental::cost_until`, and `refresh` settling already-gone sandboxes; LOO-1232) are unchanged.

**Headless acceptance check (disposable local fixtures and fake provider only):**

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  CARGO_BUILD_JOBS=2 CARGO_INCREMENTAL=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0 \
  cargo test -p loopflow-storage rental:: && \
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  CARGO_BUILD_JOBS=2 CARGO_INCREMENTAL=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0 \
  cargo test -p loopflow-execution --lib rental::recovery:: && \
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  CARGO_BUILD_JOBS=2 CARGO_INCREMENTAL=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_PROFILE_DEV_DEBUG=0 \
  cargo test -p loopflow --test machine_commands linked_workspace_holdings_protect_rental_give_back < /dev/null
```

The end-to-end fixture test verifies on a disposable rental with a clean main clone and exportable `.lf/scratch/` notes that:
1. Dirty tracked edit, untracked file, clean linked checkout with a local-only commit, and incomplete inventory (broken `.git` / prunable missing worktree) each refuse unforced deletion on **both** `lf machine ondemand end` and soft-deadline `rental::recovery::check`, leaving the rental `Running` and never invoking the fake provider's `delete`.
2. Clean linked checkout with pushed commits and `.lf/scratch/` notes succeeds on both explicit end and soft-deadline return after copying scratch.
3. `lf machine ondemand end <label> --force` deletes the fake sandbox and reports discarded work.

## Source of truth & affected surfaces

- **Canonical probe:** New Rust function `local_holdings(sqlite: &SqliteStore) -> anyhow::Result<RemoteHoldings>` in [recovery.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/9ecb07-protect-unpushed-and/rust/loopflow-execution/src/rental/recovery.rs), exposed on the rental via hidden CLI command `lf machine holdings` ([mod.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/9ecb07-protect-unpushed-and/rust/loopflow/src/lf/mod.rs), [machine.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/9ecb07-protect-unpushed-and/rust/loopflow/src/lf/commands/machine.rs)) and invoked from `remote_holdings(machine)` over bounded SSH (`ssh::request_at` with `LF_EXPECTED_MACHINE_ID`, 30s timeout).
- **Wire payload (`RemoteHoldings`, zero-default JSON):** `{ live_processes: usize, unpushed: Vec<String>, unknown: Vec<String> }`. No `Default` derive or `#[serde(default)]` so truncated/malformed output fails parsing and maps to `unknown`.
- **SQLite inventory inputs** ([workspaces.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/9ecb07-protect-unpushed-and/rust/loopflow-storage/src/sqlite/workspaces.rs), [retention.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/9ecb07-protect-unpushed-and/rust/loopflow-storage/src/sqlite/retention.rs)):
  - `sqlite.repository_paths()` — every bound repository path.
  - `sqlite.live_workspace_paths()` — new public wrapper over `all_live_workspaces_in` (`workspaces WHERE ended_at IS NULL`).
  - `sqlite.running_owners()` — new public wrapper over `retention::running_owners_in` (`run_attempts`, `run_steps`, `primary_runs`, `agent_sessions`), checked with `process_identity_evidence` so live `claude`, `codex`, `opencode`, `pi`, `agy`, and `lf` carriers count without counting `lf server`, the probe itself, or ambient host processes.
- **Filesystem discovery roots (read from `global_settings_at(&lf_home)` plus defaults):**
  - Repository roots: configured `repo_root` (if set) and `~/src`.
  - Managed Workspace roots: configured `workspaces_dir` (default `<lf_home>/workspaces`) and `~/.lf/workspaces` (if distinct), scanned to depth 2 (`<root>/<repo-slot>/<checkout>`).
- **Git inspection per discovered repository and checkout:**
  - Enumerate every worktree via raw `git -C <repo> worktree list --porcelain -z` (skipping only Loopflow's detached internal `.ready` warm cache; any `.ready` with a checked-out branch is still inspected).
  - For each non-bare worktree (and any extra checkout from `workspaces`/scans not already visited):
    - `git -C <path> status --porcelain=v1 -z --untracked-files=normal` — distinguishes dirty tracked changes (`uncommitted changes`) and untracked files (`untracked files`), immune to `status.showUntrackedFiles=no` while respecting `.git/info/exclude` (so `.lf/scratch/` stays clean).
    - `git -C <path> rev-parse --verify -q HEAD` + `git -C <path> rev-list --count HEAD --not --remotes` — catches local-only commits on branches and detached `HEAD`s; unborn `HEAD` (verified via `symbolic-ref` + missing ref) counts as 0 commits, while any other resolution error records `unknown`.
  - Per repository: one `git -C <repo> rev-list --count --branches --not --remotes <checked-out-heads...>` — catches local-only commits on unchecked-out `refs/heads/*` branches without false-positiving on internal `refs/lf/scratch/*`, `refs/lf/turns/*`, or `refs/lf/pruned/*` refs.
- **Decision & callers** ([rental.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/9ecb07-protect-unpushed-and/rust/loopflow-storage/src/rental.rs), [recovery.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/9ecb07-protect-unpushed-and/rust/loopflow-execution/src/rental/recovery.rs)):
  - Add `pub unknown: Vec<String>` to `Holdings`; `rental::give_back` returns `GiveBack::Refuse` when `!force && (!holdings.unpushed.is_empty() || !holdings.unknown.is_empty())` across explicit end, soft deadline, and drained return.
  - Consumers: `recovery::end` (`lf machine ondemand end`), `recovery::reconcile` (called by `recovery::check` in server recovery and `recovery::settle` after forwarded runs), and `place_on_rental` rollback in [commands/rental.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/9ecb07-protect-unpushed-and/rust/loopflow/src/lf/commands/rental.rs).
- **Absent / error state semantics:**
  - Absent discovery root (`~/src` or `workspaces_dir` does not exist): clean (no checkouts there).
  - Any error reading store, global settings, directory entries, `.git` markers, `git worktree list`, `git status`, `git rev-list`, any missing/prunable worktree or missing registered repo/live Workspace, SSH failure/timeout, wrong `LF_EXPECTED_MACHINE_ID`, older `lf` lacking `machine holdings`, or invalid JSON: recorded in `unknown` -> **refuses unforced deletion** on both end paths; only `--force` discards.

## Boundaries & security

- **Latency & scale:** Single SSH round-trip bounded at 30s (`ssh::request_at` + `bounded_ssh_args` + `kill_on_drop`). All git checks are local disk reads (no `git fetch` or remote network calls). No shell interpolation of paths (argv-only `Command::new("git")`).
- **Identity fencing:** `remote_holdings` sends `LF_EXPECTED_MACHINE_ID=<machine.id>` (enforced at startup by `validate_expected_machine_process`), preventing a reused SSH tunnel/endpoint from answering with another Machine's clean holdings.
- **Recovery & hard deadlines:** Refusing soft-deadline give-back leaves the rental `Running` without calling `delete_sandbox`; provider-side hard deadlines (`guardian.py`, Modal/Daytona lifetime, RunPod/AWS termination) and billing (`Rental::cost_until`) are untouched (LOO-1232).
- **Security review:** Not needed. No changes to auth, secrets, Modal/Daytona credential forwarding, telemetry/outbound data, mobile/Tailscale server auth, or install/release publishing.
- **Passed-over alternatives (headless decision):**
  - *Expanding the bash `HOLDINGS` script:* Rejected because bash cannot read the rental's SQLite `repositories`/`workspaces`/`agent_sessions` or `LF_HOME` wrapper config (e.g., `~/.lf-dev` or test fixtures), mishandles paths/errors, and caused `pgrep -u` false matches against `lf server` and host developer processes.
  - *`git rev-list --all --not --remotes`:* Rejected after probing: Loopflow writes internal local refs under `refs/lf/scratch/*`, `refs/lf/turns/*`, and `refs/lf/pruned/*`, which `--all` counts as unpushed commits and would break clean give-back. Per-worktree `HEAD` plus repo-level `--branches --not --remotes <checked-out-heads...>` protects every branch and detached `HEAD` without false positives.

## What goes

- Delete `const HOLDINGS: &str` (`pgrep` + `$HOME/src/*/` shell loop) in [recovery.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/9ecb07-protect-unpushed-and/rust/loopflow-execution/src/rental/recovery.rs#L493-L501).
- Delete `fn read_holdings(text: &str) -> Holdings` in [recovery.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/9ecb07-protect-unpushed-and/rust/loopflow-execution/src/rental/recovery.rs#L519-L540) and its obsolete unit test `holdings_count_agents_and_name_unpushed_work` ([recovery.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/9ecb07-protect-unpushed-and/rust/loopflow-execution/src/rental/recovery.rs#L776-L784)).
- Delete the `*'pgrep -u'*) printf '0\n0\n' ;;` stub in [machine_commands.rs](file:///Users/jack/.lf/workspaces/loopflow/tests/machine_commands.rs#L2071), replacing it with `*"'machine' 'holdings'"*) exec /bin/sh -c "$2" ;;` so the existing hub-rental fixture exercises the real holdings probe.
- **Exclusions:** No changes to `guardian.py`, `sandbox.py`, `sandbox.rs`, billing/deadline policy (LOO-1232), `checkout_scratch` payload format, installers, schedules, or live provider operations.

## Passes

### Pass 1: Local holdings inspection, `Holdings.unknown` refusal, and `lf machine holdings` SSH probe
- Add `live_workspace_paths()` and `running_owners()` methods on `SqliteStore` in `loopflow-storage`, and add `unknown: Vec<String>` to `Holdings` in `loopflow-storage/src/rental.rs` with unit tests in `rental_tests.rs`.
- Implement `RemoteHoldings`, `local_holdings`, and `remote_holdings` (via `ssh::request_at` calling `lf machine holdings`) in `rust/loopflow-execution/src/rental/recovery.rs`, deleting `HOLDINGS` and `read_holdings`.
- Wire hidden `MachineCommand::Holdings {}` in `rust/loopflow/src/lf/mod.rs` and `rust/loopflow/src/lf/commands/machine.rs`.
- Update `give_back` refusal and force-discard output in `recovery.rs` to report unpushed work and incomplete inventory clearly while preserving `--force`.
- Add unit tests in `recovery.rs` covering clean linked checkout (with `.lf/scratch` and `refs/lf/scratch`), dirty linked checkout, untracked file in linked checkout, local-only commit on clean linked checkout (branch and detached `HEAD`), unchecked-out local branch commit, incomplete inventory (broken `.git`, prunable missing worktree, unreadable directory, unreachable SSH / bad JSON), and live non-Claude (`codex`) agent process counting.

### Pass 2: End-to-end fixture verification across explicit end, soft deadline, and `--force`
- Update the fake SSH matcher in `rust/loopflow/tests/machine_commands.rs:2071`.
- Add `linked_workspace_holdings_protect_rental_give_back` in `rust/loopflow/tests/machine_commands.rs` using `preview_machines()`, `SharedPlan::cloned`, and a fake `uv` provider (zero real provider calls) to prove on both `lf machine ondemand end` and soft-deadline `recovery::check` — with `.lf/scratch/` notes present and exportable — that:
  - dirty file, untracked file, clean linked checkout with local-only commit, and incomplete inventory each refuse unforced deletion and never invoke provider `delete`;
  - clean linked checkout succeeds on both paths and exports scratch before deletion;
  - `lf machine ondemand end <label> --force` discards and deletes the fake sandbox.
- Run the focused Rust test suites, existing rental tests in `machine_commands.rs` (`scratch_notes_seed_a_rental_and_are_copied_before_give_back`, hub rental test, lost rental transcript test), `scripts/check_repo_rules.py`, and `cargo fmt --check`.
