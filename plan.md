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

- **Canonical probe:** New Rust function `local_holdings(sqlite: &SqliteStore) -> anyhow::Result<RemoteHoldings>` in [recovery.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/9ecb07-protect-unpushed-and/rust/loopflow-execution/src/rental/recovery.rs), exposed on the rental via hidden CLI command `lf machine holdings` ([mod.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/9ecb07-protect-unpushed-and/rust/loopflow/src/lf/mod.rs), [machine.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/9ecb07-protect-unpushed-and/rust/loopflow/src/lf/commands/machine.rs); `changes_work() == false`, opens store read-only via `open_read_only_validated`) and invoked from `remote_holdings(machine)` over bounded SSH (`ssh::request_at` with `LF_EXPECTED_MACHINE_ID`, 30s timeout).
- **Single wire & domain type (`RemoteHoldings` in [rental.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/9ecb07-protect-unpushed-and/rust/loopflow-storage/src/rental.rs), zero-default JSON):** `{ live_processes: usize, unpushed: Vec<String>, unknown: Vec<String> }` with `#[serde(deny_unknown_fields)]`, no `Default` derive or `#[serde(default)]`, and a pinned round-trip fixture in `tests/fixtures/dto/remote_holdings.json` so truncated/malformed output fails parsing and maps to `unknown`. Embed `RemoteHoldings` inside `Holdings` (or pass alongside hub lease facts) instead of duplicating its fields across crates.
- **SQLite inventory inputs** ([workspaces.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/9ecb07-protect-unpushed-and/rust/loopflow-storage/src/sqlite/workspaces.rs), [retention.rs](file:///Users/jack/.lf/workspaces/loopflow-storage/src/sqlite/retention.rs)):
  - `sqlite.repository_paths()` — every bound repository path.
  - `sqlite.live_workspaces()` — new public wrapper over `all_live_workspaces_in` (`workspaces WHERE ended_at IS NULL`, including `path`, `repo_id`, and `work_id`).
  - `sqlite.running_owners()` — new public wrapper over `retention::running_owners_in` (`run_attempts`, `run_steps`, `primary_runs`, `agent_sessions`), plus reserved mid-spawn `agent_sessions` (`agent_process_id IS NOT NULL AND agent_pid IS NULL AND agent_ended_at IS NULL`) checked via `session_agent_evidence`. Mirror `store/retention.rs` liveness rules: skip owners recorded before `machine_booted_at()`, treat `Dead` (or `OsProcess::read` -> `Ok(None)` without `os_started_at`) as 0, count `Live` and post-boot reserved (`pid == None`) owners in `live_processes`, and record OS read failures (`ProcessIdentityEvidence::Unknown`) in `unknown` so an unverifiable process check fails closed.
- **Shared checkout inventory (`discover_checkouts` in [recovery.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/9ecb07-protect-unpushed-and/rust/loopflow-execution/src/rental/recovery.rs)):**
  - Single owner shared by **both** `local_holdings` and `checkout_scratch` so scratch export covers the exact same repositories and worktrees that `local_holdings` approves.
  - Reads `global_settings_at(&lf_home)` plus defaults: configured `repo_root` and `~/src`, plus configured `workspaces_dir` (default `<lf_home>/workspaces`) and `~/.lf/workspaces` (if distinct), scanned to depth 2 (`<root>/<repo-slot>/<checkout>`). Plain non-git directories without a `.git` entry that are not registered in SQLite are ignored; any directory with a `.git` entry that fails inspection records `unknown`.
- **Git inspection per discovered repository and checkout:**
  - Enumerate every worktree via raw `git -C <repo> worktree list --porcelain -z` (skipping only Loopflow's detached internal `.ready` warm cache; any `.ready` with a checked-out branch is still inspected). Any worktree marked `prunable` or missing on disk records `unknown`.
  - For each non-bare worktree (and any extra checkout from `workspaces`/scans not already visited):
    - `git -C <path> status --porcelain=v1 -z --untracked-files=normal` — distinguishes dirty tracked changes (`uncommitted changes`) and untracked files (`untracked files`), immune to `status.showUntrackedFiles=no` while respecting `.git/info/exclude` (so `.lf/scratch/` stays clean).
    - `git -C <path> rev-parse --verify -q HEAD` + `git -C <path> rev-list --count HEAD --not --remotes` — catches local-only commits on branches and detached `HEAD`s; unborn `HEAD` (verified via `symbolic-ref` + missing ref) counts as 0 commits, while any other resolution error records `unknown`.
  - Per repository:
    - `git -C <repo> rev-list --count --branches --not --remotes <checked-out-heads...>` — catches local-only commits on unchecked-out `refs/heads/*` branches without false-positiving on internal `refs/lf/scratch/*`, `refs/lf/turns/*`, or `refs/lf/pruned/*` refs.
    - `refs/stash` check (`git -C <repo> rev-list --walk-reflogs --count refs/stash` when `refs/stash` exists) — catches Loopflow's `with_preserved_edits` retained stashes and manual `git stash` entries (`<repo> N stash(es)` in `unpushed`; errors in `unknown`).
- **Decision & callers** ([rental.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/9ecb07-protect-unpushed-and/rust/loopflow-storage/src/rental.rs), [recovery.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/9ecb07-protect-unpushed-and/rust/loopflow-execution/src/rental/recovery.rs)):
  - Change `GiveBack::Refuse` to `GiveBack::Refuse { unpushed: Vec<String>, unknown: Vec<String> }`; `rental::give_back` returns `GiveBack::Refuse` when `!force && (!unpushed.is_empty() || !unknown.is_empty())` across explicit end, soft deadline, and drained return.
  - In `recovery::give_back`, evaluate hub-local lease state (`placed`, `tasks`, `finished_at`, `by_hand`, `soft_deadline`) **before** calling `remote_holdings(machine)`: when `!explicit && now < rental.soft_deadline() && (rental.by_hand || !placed || !tasks.is_empty() || in_grace)`, return `GiveBack::Keep` immediately without opening SSH on 10s `recovery::check` ticks.
  - Render distinct refusal messages for `unpushed` (*"`{label} holds the only copy of: …; push it, or `lf machine ondemand end {label} --force` discards it`"*) vs `unknown` (*"`{label} could not verify clean inventory: …; check it, or `lf machine ondemand end {label} --force` discards it`"*) vs both, and report both discarded `unpushed` and unverified `unknown` entries on `--force`.
  - Consumers: `recovery::end` (`lf machine ondemand end`), `recovery::reconcile` (called by `recovery::check` in server recovery and `recovery::settle` after forwarded runs), and `place_on_rental` rollback in [commands/rental.rs](file:///Users/jack/.lf/workspaces/loopflow-306e2db2/9ecb07-protect-unpushed-and/rust/loopflow/src/lf/commands/rental.rs).
- **Absent / error state semantics:**
  - Absent discovery root (`~/src` or `workspaces_dir` does not exist): clean (no checkouts there).
  - Cleanly pruned departed-Task Workspace (`workspaces WHERE ended_at IS NULL` whose directory does not exist on disk and is NOT listed by `git worktree list`, when its repository IS present and inspected and its owning Task is no longer owned on this rental — because `lf wt prune` only sets `ended_at` on unowned Workspaces): clean (repo-level `--branches --not --remotes` still checks its branch). If its repository is missing, or Git lists it as `prunable`, or its owning Task is still owned on this rental (or unowned), record `unknown`.
  - Any error reading store, global settings, directory entries, `.git` markers, `git worktree list`, `git status`, `git rev-list`, `refs/stash`, PID liveness (`ProcessIdentityEvidence::Unknown`), any missing/prunable worktree or missing registered repo, SSH failure/timeout, wrong `LF_EXPECTED_MACHINE_ID`, older `lf` lacking `machine holdings`, or invalid JSON: recorded in `unknown` -> **refuses unforced deletion** on both end paths; only `--force` discards.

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

## Docs updated

- `docs/ops.md` — documented give-back protection across every registered repository, live Workspace, and linked Git worktree for both explicit `lf machine ondemand end` and automatic return (grace / soft deadline), with concrete refusal examples for unpushed work and unverifiable inventory, `.lf/scratch/` + `refs/lf/*` exclusions, `--force` discard behavior, and provider hard-deadline boundaries.
- `docs/lf-reference.md` — added `[--force]` and return/discard summary to the `lf machine ondemand` command reference line.

## Passes

- **Pass 1 (done, `16799f19f7`):** Implemented zero-default `RemoteHoldings` (`tests/fixtures/dto/remote_holdings.json`), typed `GiveBack::Refuse { unpushed, unknown }`, `keep_locally` SSH short-circuit, SQLite inventory/liveness queries (`live_workspaces`, `running_owners`, `reserved_session_agents`), shared checkout inventory (`discover_checkouts` used by `local_holdings` and `checkout_scratch`), `lf machine holdings` SSH probe, and unit tests in `loopflow-storage` (19/19 passed) and `loopflow-execution` (12/12 passed).
- **Pass 2 (done, `d0321b6883`):** Replaced the `pgrep -u` fake SSH stub in `rust/loopflow/tests/machine_commands.rs` with `lf machine holdings`, added `linked_workspace_holdings_protect_rental_give_back` covering dirty/untracked/local-only-commit/incomplete-inventory refusals, clean return with scratch export on both `lf machine ondemand end` and soft-deadline `recovery::check`, and `--force` discard; verified all 4 rental integration tests under `cargo test -p loopflow --test integration -- machine_commands::...`, `cargo fmt --check`, `scripts/check_repo_rules.py`, and `scripts/check_architecture.py`.
- **Pass 3 (done, `e7326ce314`):** Resolved all 3 concept-review targets in `rust/loopflow-execution/src/rental/recovery.rs` and `docs/ops.md` (cleanly retired completed-Task missing workspaces, depth-1 checkout boundary in `scan_workspace_root`, and `refs/lf/pruned/*` unpushed commit protection with `refs/lf/scratch/*` + `refs/lf/turns/*` kept clean), verified 15/15 `loopflow-execution` `rental::recovery::` unit tests, `cargo fmt`, and `scripts/check_repo_rules.py`.

## Review targets

All 3 pass-1 targets verified met at `e7326ce314` (pass 2 concept-review: `advance`):
1. Cleanly pruned completed Tasks (`recovery.rs:905-920`, `completed_task_with_removed_worktree_returns_clean`).
2. Depth-1 checkout boundary in `scan_workspace_root` (`recovery.rs:1037-1039`, `1087-1155`, `depth_one_checkout_with_git_submodule_under_workspaces_dir_returns_clean`).
3. `refs/lf/pruned/*` unpushed commit protection with `refs/lf/scratch/*` and `refs/lf/turns/*` kept clean (`recovery.rs:1474-1486`, `docs/ops.md:411-428`, `refs_lf_pruned_commits_refuse_give_back_while_scratch_and_turns_stay_clean`).

## Deferred findings

- **Split `holdings.rs` and deduplicate liveness, worktree, and Task-ended helpers (`recovery.rs`):** `recovery.rs` (2,376 lines) duplicates `legacy_ready_path` / porcelain parsing from `git/worktrees.rs` and `RecordedProcess` liveness from `process/os_process.rs` (double-probing reserved session agent holders and counting post-boot `pid = NULL` `run_steps` even when their parent `graph_run` died), and checks `completed_at.is_some()` directly instead of `sqlite.task_state(task)` (`Done | Abandoned`). Safe today (fails conservative; `lf work abandon` sets `workspaces.ended_at` via `retire_missing_checkout`); clean up in `compress` or a follow-up.
- **Explicit `lf machine ondemand end` with `live_processes > 0` on clean checkouts:** Separate product policy choice outside Q3a (documented in `.lf/scratch/questions.md` #5); soft deadline must still proceed before the provider hard deadline, while requiring `--force` on explicit `end` with active processes can be decided separately.
- **TOCTOU between `lf machine holdings` and `lf session export`:** `checkout_scratch_with_home` drops `inventory.unknown`; making it fail unconditionally would regress `--force` Session history salvage when one checkout is broken, so keep best-effort after unforced `local_holdings` gates `unknown`.
- **Legacy `~/src/<repo>.ready` in `scan_repo_root`:** Modern `<workspaces_dir>/<repo-slot>/.ready` warm caches are skipped in both `scan_workspace_root` and `git_worktree_list`, while a legacy sibling `~/src/<repo>.ready` enters `extra_checkouts`. Fresh rentals do not use the legacy layout and a clean cache still passes; deduplicate alongside `git/worktrees.rs` if touched.
