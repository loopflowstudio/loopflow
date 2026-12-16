# Plan: A held Machine — verify a migrated store before effects start (`a7874d`)

## Outcome & Demo

**Outcome:** A Machine home can be **held**. While `<LF_HOME>/verification-hold` exists, every server start — launchd/systemd, `lf install server`, Desktop, an agent launch, another Machine's `lf server connect` — comes up as a held server: local reads on the candidate protocol, and zero recovery, retention, tracker sends, Hub exchange, `history.db` upgrade, `machines.public_name` overwrite, terminal adoption, loopback/Tailscale bind, or peer SSH. `lf install --hold` places the hold before the store advances; `lf server resume` removes it and replaces the held server with a normal one. The runbook, day-of count queries, and what the first normal boot does live in [docs/dev/cutover-verification.md](docs/dev/cutover-verification.md).

**Why a hold and not two flags (concept review, 2026-12-14):** the earlier plan had `lf install --no-start` plus `lf server run --offline`. Neither keeps a Machine stopped. `swift/LaunchAgents/com.loopflow.server.plist` is `RunAtLoad` + `KeepAlive`, and `installation::server::ensure()` is reached from `lf install server` (Desktop `ServerClient.swift:188`, every agent launch `harness/agent_process.rs:164`, `transport/connection.rs:344`), `lf server connect` (a peer's SSH dial, `server/connect.rs:17`), `connect_or_start` (`lf ready --subscribe`, `lf page`, transcripts) and mobile enable. Any of them, in the gap before the offline server binds or after it stops, starts a normal server on the unverified store. Mode therefore belongs to the Machine home, read where both `ensure()` and `service::run` already ask permission (`authorize_server_start`), not to one process's argv.

**Headless acceptance demo:**
1. On a temp `LF_HOME` holding a migrated `loopflow.db` (seeded with open `agent_sessions`, `held_terminals`, dead-carrier `runs`, pending `tracker_actions`, `machines.public_name`, and a registered remote peer) plus a `history.db` at `PRAGMA user_version = 6`:
   - `lf server hold`, then start the server the ordinary way (`lf install server`, i.e. `ensure()`; no special argv).
   - Every read the runbook lists (`Status`, `Read::WorkList`, `Read::MachinesState`, `Read::MachineStateGet`, `Read::MachineDoctor`, the `lf ready`, `lf session ls`, `lf worktree ls`, `lf config show` reads) succeeds over the local socket, with the registered peer reported `Unreachable { reason: "held for store verification" }` and zero SSH attempts. `lf machine doctor` shows a row saying the Machine is held and since when.
   - A write (`Operation::Write`), a peer connection (`ClientMessage::PeerRead`), a `Subscribe`, a `ServerOperation::PlanSync`, and a `Read::HarnessCatalog` are refused with `ErrorCode::Unavailable` and a message naming `lf server resume`.
   - Wait past startup tick intervals, stop with `SIGTERM`, start again, stop again: `loopflow.db` table contents (including `agent_sessions`, `held_terminals`, `runs`, `tracker_actions`, `usage_daily_rollups`, `plan_changes`, `planning_scope_checks`, `machines.public_name`) and `history.db` (`user_version = 6`, file hash) are unchanged, and `server.sock` is unlinked.
   - `lf server resume`: the hold file is gone, a new `instance` answers `Status`, and a write is admitted.
2. `install promote --hold` on a temp home: the hold exists before the store advances and survives a failed promotion; whichever starter runs next gets a held server.
3. Focused Rust tests pass under the disk-budgeted env:
   ```bash
   env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
     CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 \
     cargo test -p loopflow --test served_reads held_server \
     -- --nocapture < /dev/null
   env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
     CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 \
     cargo test -p loopflow --lib lf::commands::install:: < /dev/null
   ```

## Revised direction (steer 235cd750, 2026-12-14)

The earlier Q4 conclusion was incomplete. `git show a9c2ac935:rust/loopflow/src/lf/commands/install/published.rs` embeds its **own** release/install.sh. Stable/preview pick a stream tag, and Dev selects a main build directly. Neither pins an exact reviewed candidate. The old shell's promote_candidate invokes "$src" install promote with inherited environment, no --hold. Dev's isolate_candidate_command removes LF_HOME, LF_BIN and two unrelated keys. The new candidate's **promote** path must honor LF_INSTALL_HOLD=1 itself, not just install.sh. Verify with a fixture from a9c2ac935 to the exact candidate, including old selection and inherited env. No real install/promotion. The supported cutover is direct staged exact-candidate promotion, with matching app helper on macOS. Confirm the handoff against the runbook and fixture in pass 2. Keep Desktop quit. The promoted-server probe uses Read::ConfigCatalog.

Use candidate REVISION/MIN_REVISION and server describe x-revision wherever this plan mentions a protocol number. The runbook uses a harmless subscription as refusal proof, never a write. Reference docs/dev/cutover-writers.md from ed2bc9 (absent on this branch). No obsolete process inventory command. Remove stale references as part of pass 3.

## Directions & Coordination Boundaries

Recorded from Task `a7874d` and review direction:
- **Zero external or recovery effects during offline verification:** no recovery, retention, tracker sends, Hub sync, terminal adoption, `machines.public_name` write, `history.db` upgrade, loopback bind, Tailscale remote bind, or peer SSH dialing.
- **Explicit supported offline verification path + tests** (preferred over relying on unguarded CLI fallbacks or external sandboxes). The recorded spelling was `lf server run --offline`; this plan keeps the supported path and its tests but moves the mode from that flag to the hold. Challenged constraint, see `.lf/scratch/questions.md` Q1.
- **Task `a7874d` "Done when" 2** reads "`lf install` either stops before server start for this upgrade or the runbook replaces it with explicit steps; a test pins which." The runbook uses explicit staged candidate promotion and then starts the held server. Tests cover the selected digest on both platforms and a failing same-epoch migration.
- **Runbook location:** `docs/dev/cutover-verification.md` documenting the exact install/runbook sequence and day-of counts.
- **Sibling Task boundaries (do not cross):**
  - Keep store compatibility / fail-closed older-build gate & old-writer exclusion checklist in **Task `ed2bc9`**.
  - Keep durable pre-migration rollback snapshots (`loopflow.db` + `history.db` paired backup, sidecar cleanup, restore rehearsal) in **Task `7dddca`**.
- **Safety & workspace rules:**
  - Step 5E evidence is read-only at `/Users/jack/.lf/workspaces/loopflow-306e2db2/591524-step-5e-deep/.lf/scratch/5e/` (never modify shared scratch).
  - Never run a real install, promotion, deployment, live migration, or cutover, and never copy private logs into docs or repo files.
  - Do not run other Tasks or merge; publish for review with auto off.
  - Shared disk constraints: always pass `CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2` on local builds/focused tests, unset `LF_*` on `cargo test` with `< /dev/null`, and run focused tests only (no full suites).

## Source of Truth & Affected Surfaces

### 4. Cutover Verification Runbook (`docs/dev/cutover-verification.md`)
- New doc `docs/dev/cutover-verification.md` (linked from `docs/dev/reference-cutover.md` without touching `docs/dev/index.md` / `index.html`):
  1. Scope & cross-references (`ed2bc9` for old-writer exclusion & compatibility gate; `7dddca` for paired `loopflow.db` + `history.db` rollback snapshot and restore).
  2. Pre-cutover checks: `machines.public_name` vs `~/.lf/config.yaml` (`machine.public`), plus exact read-only SQLite queries for day-of counts (live primary Runs, Runs naming a carrier PID, waiting checkpoints, open recorded Sessions, held terminals, pending `tracker_actions`, `plan_unsent`, `history.db` `user_version`), accompanied by the 2026-12-14 Step 5E rehearsal counts for laptop and mini-heart.
  3. Exact staged candidate `install promote --hold` sequence, then `lf machine doctor` showing the Machine held. Desktop stays quit until resume.
  4. Held verification pass (C.2.2): the held server (started by `lf install server` or the supervisor), running `PRAGMA integrity_check`, `PRAGMA foreign_key_check`, ledger frontier check, current-table anti-join & edge queries (`task_creation_intents`, `task_changes`, `project_changes`, `task_state_deliveries`, `task_comment_deliveries`), candidate-protocol read checks (`lf server status`, `lf machine doctor --json`, `lf work ls --json`, `lf machine state --json`, `lf ready --json`, `lf session ls --json`, `lf worktree ls --json`, `lf config show --json`), and a stop/start/stop of the held server with zero mutation.
  5. Exact code-grounded description of what the first normal boot after `lf server resume` will do to live/stopped Runs, waiting checkpoints, Sessions, held terminals, `tracker_actions`, `usage_daily_rollups`, `history.db`, and `machines.public_name`, marking the point where DB-file rollback ends.
  6. Go-live steps (`lf server resume`, Desktop launch, live smoke checks). Both Machines are held before either is resumed; a held Machine refuses the other's dial with the hold message.

## Boundaries & Security

- **Zero wire DTO changes:** `Status`, `Welcome`, `ServerDiagnostics`, and all `Read`/`Write` payloads stay identical on the candidate protocol (no Swift mirror or `tests/fixtures/dto/` churn). Whether `Status` should say `held` is Q2.
- **Local socket permissions unchanged:** a held server binds the same `0o600` per-`LF_HOME` Unix socket; no TCP/loopback/Tailscale ports open.
- **No `lf security-review` required:** no changes to auth, secrets, Modal/Daytona forwarding, Tailscale mobile auth, telemetry, or release publishing credentials; a hold only reduces what the server does.
- **Read-only store guarantee:** a held server opens `loopflow.db` only through read-only opens (`open_read_only_validated` / `read_existing_registry`), never `open_sqlite` / `open_existing_store` / `open_for_promotion`, and attaches `history.db` `mode=ro`. This is a claim about every read the runbook runs, so the zero-mutation test sends exactly that list (demo step 1), not a sample of it.

## What Goes (Deletions & Exclusions)

- **Deleted from the earlier plan before any code:** `ServerMode` as a `run` argument, `lf server run --offline`, the offline-only `SIGINT` handler, `--no-start` and its plumbing through four entrypoints, `machines::read_local_only`.
- **Explicit exclusions:**
  - No changes to store forward-compatibility / `pending_migrations` / `validate_applied_schema` (owned by `ed2bc9`). The explicit hold drains the existing server. General old-writer exclusion remains with ed2bc9.
  - No changes to pre-migration backup retention or `history.db` automatic snapshots (owned by `7dddca`).
  - No live install, promotion, migration, or server start on this Machine or `mini-heart`.
  - No edits to `docs/dev/index.md` / `docs/dev/index.html` or `/Users/jack/.lf/workspaces/loopflow-306e2db2/591524-step-5e-deep/.lf/scratch/`.

## Passes

Pass 1 complete in 5147141e5f and 6128f06cfc. Both held_server tests in rust/loopflow/tests/served_reads.rs and the isolated runbook subscription probe passed. CLI set_hold takes EpochFence and can restart a listening server, so extract its marker write for the installer before advancing the selected store, never nest the registration lock or restart an old build. The existing promoted-server ConfigCatalog probe is admitted.

Pass 2 complete in 9be7d9079d. 59 install tests passed (two fixture entry points ignored), four stubbed shell/runbook checks passed, and .lf/scratch/released-handoff.py verified a9c2ac935 passes LF_INSTALL_HOLD without selecting the new installer or pinning the reviewed build. Explicit held promotions require a settled install, drain the server under both locks before advancement, leave Desktop closed and preserve the marker through failure. Start the candidate with lf install server for verification.

Pass 3 complete in 9b7183598a. Runbook SQL and comparison passed on a synthetic 158 → 165 replay, including changed action, receipt and cycle detection. Two isolated held starts kept matching hashes. Darwin/Linux staged candidate fixtures, formatting, repo rules and architecture passed. The Step 5E rehearsal predates the 166th migration.

Ship review follow-up 2026-12-15 (Q1a Q2a Q3b) in 727c216f5e, 27dc21750b, 238ace6827 and 717c290525. Bundled SQLite 3.53.2 inherits read-only mode on :memory: attachments. Verified the Work create failure before and after the fix. Synced main 5c070389a0 via lf sync, keeping the held peer check and owner revisions. Synthetic 158 → 166 replay passed. Seeded held reads are distinct from the outstanding real-size migrated CLI rehearsal. No live operations, no Swift changes for #2194, auto stays off for review.

## Deferred findings

Concept review at `ff31d976f7` against `3c1def20e6` advances. No open review targets. The held private Doctor discrepancy is resolved. Only test fixtures changed after `c9f9ace4dd`. The publication and blocked-identity runs passed. Leave the two revised scrollback tests below to Simulator CI and the real-size rehearsal to the coordinated cutover. Keep auto off.

- Ship review · small wording clarification. `docs/dev/cutover-writers.md` §5 stops on an automatic restart immediately after the switch. In `docs/dev/cutover-verification.md` §3 the operator later starts the approved candidate and deliberately tests replacement. Make that timing explicit. Stop on unexpected launches. Accept a requested restart only after matching a new instance to the staged digest and protocol, repeating Doctor, refusal and read checks, and comparing hashes. Keep both checklists required on both Machines before approval.
- Ordinary same-epoch upgrades can still leave an old writer running. The supported cutover drains writers using `docs/dev/cutover-writers.md` and explicitly promotes under a hold. A general change needs separate switch recovery and supervisor tests.
- Keep CLI admission and wire admission distinct. Local commands can act before dispatch and the wire admits only unfinished Session inventory. A single catalog flag would lose that distinction. When adding a verification read, exercise it in both forms in `served_reads.rs` and check the runbook.
- Note for any broader use on a working Machine. Live agent hooks and Desktop retries were not exercised. An isolated hook and reconnect rehearsal would be needed. C.2.2 drains agents and keeps Desktop closed.

## Ship review follow-up, 2026-12-15

CI follow-up for #2192 complete in 5ee9a0d10e. The focused integration test passed. Isolated help resolved hol to server hold and rejected holde. Only the discovery assertion failed at 493ba9a199, with three macOS checks pending. Keep auto off and stop for review.

## Integration review after 2b4d0a1ca1

3cbaecc280 fixed job 152916011328. Reproduced 37 statements and verified 1 on idle checkout and after ordinary writes. Twelve focused storage tests and three isolated served_reads tests passed, including history initialization in place, replacement, removal, reader floors and held startup. No live operations. Keep auto off for review.

Sync note for #2197 at 34bbb0851c, still outside main 943e4a5edc. A merge preview with main is clean. With #2197 keep FileId and file_id in history.rs and use them in its independent reader, dropping the old with_spend_reader. In sqlite.rs use validate_read_connection before fresh attach and enable query_only after private schema creation. In sqlite/usage_rollups.rs keep the uninitialized check inside usage_snapshot before querying turns. Check both_history_readers_stay_query_only_on_reuse_and_reopen, readers_follow_history, pool::tests:: and held_server after sync. Held mode must keep skipping plan sync and rollup refresh. Leave publication to review-and-publish.

## Reader QA on 078cd077d1

Resolved the deferred private Doctor discrepancy after reproducing it through the runbook. Held Doctor rejected a disposable ledger at 165 with the missing migration named, and accepted it at 166. The normal private home still advanced to 166 on the first Session read. The compiled QA page covers the synthetic replay, history file lifecycle, peer refusal and limits. No live rehearsal, installation or promotion. Leave publication and review to the Flow with auto off.

At QA exit, main 3c1def20e6 includes #2197 and #2195. The merge preview conflicts in the three storage files above and rust/loopflow/src/bin/lf.rs. In lf.rs preserve the held command guard before dispatch, task_run_open_args and the offline RepoCommand::Reconcile branch. In sqlite.rs keep the fallible fresh attachment outside unwrap_or_else. The review-and-publish step owns lf sync and publication. Rerun the storage checks above, held_server and the disposable CLI walks in .lf/scratch/qa-reader.py, qa-normal.py and qa-replay.py after rebuilding. The last script targets ledger 166.

## Review and publication on c9f9ace4dd

Synced 3c1def20e6, preserved the independent readers and offline reconcile dispatch, and linked the held and resumed writer checks. Passed 13 focused storage tests (idle checkout 1 statement, reader floor, both query-only readers, history lifecycle), three served_reads, discovery, offline reconcile, four stubbed installer tests, cargo fmt --check, repository rules and architecture checks. Disposable CLI walks covered 84 concurrent reads, version 6 history, normal private advancement, incompatible stores, synthetic 158 → 166 with two unchanged held starts and peer refusal, and the documented Doctor and subscription probes. Snapshot comparisons detected altered actions, receipts and cycles. No live install, promotion, migration, service changes or real-size store rehearsal. Use the staged candidate for C.2.2 and explicitly start its held server with lf install server if down. Keep auto off for review.

## CI at c9f9ace4dd

bbef91c850 and ff31d976f7 repair the two fixtures only. Both Hub publication tests and the blocked-identity greeting test passed. The disposable Simulator trace in .lf/scratch/scroll-before.log showed 12 visible rows even after 400 lines on a 38-row grid. Both original tests passed locally despite that race. The device was deleted by UDID. The revised SessionTerminalTests compiled with xcodebuild build-for-testing. Defer running testAClearedScreenDropsItsHistory and testEarlierLinesStayPutWhileOutputArrives to CI on #2192, coordinating any further local Simulator use after b998f9. Keep auto off and leave publication to review-and-publish.
