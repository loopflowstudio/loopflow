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

### Pass 1: Local holdings inspection, typed `GiveBack::Refuse`, shared checkout inventory, and `lf machine holdings` SSH probe
- Add `live_workspaces()` and `running_owners()` (plus reserved mid-spawn session agents) on `SqliteStore` in `loopflow-storage`; define zero-default `RemoteHoldings` (`#[serde(deny_unknown_fields)]`, pinned in `tests/fixtures/dto/remote_holdings.json`), embed it in `Holdings`, and type `GiveBack::Refuse { unpushed, unknown }` in `loopflow-storage/src/rental.rs` with unit tests in `rental_tests.rs`.
- Extract shared checkout-inventory discovery in `rust/loopflow-execution/src/rental/recovery.rs` used by both `local_holdings` and `checkout_scratch`; implement `local_holdings` (including `refs/stash`, departed pruned Workspace vs prunable/active-Task vanished worktree distinction, and `store/retention.rs`-aligned fail-closed liveness) and `remote_holdings` (via `ssh::request_at` calling `lf machine holdings`), deleting `HOLDINGS` and `read_holdings`.
- Short-circuit `recovery::give_back` on local `Keep` state before opening SSH, and update refusal and `--force` discard output to distinguish `unpushed` work from `unknown` inventory.
- Wire hidden `MachineCommand::Holdings {}` (`changes_work() == false`, `supports_json() == true`, `open_read_only_validated`) in `rust/loopflow/src/lf/mod.rs` and `rust/loopflow/src/lf/commands/machine.rs`.
- Add unit tests in `recovery.rs` covering clean linked checkout (with `.lf/scratch` and `refs/lf/scratch`), dirty linked checkout, untracked file in linked checkout, local-only commit on clean linked checkout (branch and detached `HEAD`), unchecked-out local branch commit, `refs/stash` retained edits, cleanly pruned departed-Task Workspace vs prunable/vanished active-Task worktree, incomplete inventory (broken `.git`, unreadable directory, unreachable SSH / bad JSON), and live non-Claude (`codex`) + mid-spawn agent process counting.

### Pass 2: End-to-end fixture verification across explicit end, soft deadline, and `--force`
- Update the fake SSH matcher in `rust/loopflow/tests/machine_commands.rs:2071`.
- Add `linked_workspace_holdings_protect_rental_give_back` in `rust/loopflow/tests/machine_commands.rs` using `preview_machines()`, `SharedPlan::cloned`, and a fake `uv` provider (zero real provider calls) to prove on both `lf machine ondemand end` and soft-deadline `recovery::check` — with `.lf/scratch/` notes present and exportable — that:
  - dirty file, untracked file, clean linked checkout with local-only commit, and incomplete inventory each refuse unforced deletion and never invoke provider `delete`;
  - clean linked checkout succeeds on both paths and exports scratch before deletion;
  - `lf machine ondemand end <label> --force` discards and deletes the fake sandbox.
- Run the focused Rust test suites, existing rental tests in `machine_commands.rs` (`scratch_notes_seed_a_rental_and_are_copied_before_give_back`, hub rental test, lost rental transcript test), `scripts/check_repo_rules.py`, and `cargo fmt --check`.
