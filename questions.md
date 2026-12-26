# Assumptions & Passed-Over Options (LOO-1010)

Headless kickoff — choices made without blocking, noted for review:

Concept review (plan pass) replaced choices 1-3 below. Each is reversible; the passed-over option is named so it can be picked back up.

1. **What the cursor records**: `ExecutionCursor.checkpoint_taken_at: Option<i64>`, compared with `task_auto.at`.
   - Passed over `BreakpointTaker { Person, StandIn }`: its only reader treated `None` and `StandIn` alike, and it named a second "who" beside `CheckpointParty` on the answer row, which the two could disagree about.
   - Passed over deriving from `run_steps`: a stand-in writes no row, and `run_steps` does not travel in `MovedTask`.

2. **Off said after you took the checkpoint yourself still holds the merge.**
   - The brief's sketch ("waits only when auto is off and the last interactive step was stood in for") would let that Run land. Kept the hold: `--auto off --reason "hold PR"` is the documented use, and off disarms the GitHub merge the Run would otherwise re-arm at `land`.
   - To take the sketch literally instead: drop the `at < off.at` comparison and document `lf run pause` as the way to hold a PR after your own review.

3. **Who counts as taking a checkpoint**: a person (no caller Session), or the Session the checkpoint is addressed to. Another agent Session's plain `lf run` is a stand-in, like `-b`.
   - Passed over "any non-`-b` continue counts": a headless operator's `lf run <ID>` on a Task parked at its last checkpoint would merge under off, where today it waits at `land`.
   - Cost of the choice: someone steering through the Task's own conversation ("continue it") sees the Run wait at `land` under off and continues from Desktop, Mobile, or a terminal.

3b. **Config `auto: on` reconciliation is out of this change.** The planned version left `lf work show` and the board disagreeing about one Task and added a config read at every breakpoint. Needs one decision first: default at take-up, or live binding. Listed in `plan.md` under `## Deferred findings`.

4. **`TaskExecutionSnapshot.outlook` removal**:
   - Chose removing `outlook` from `TaskExecutionSnapshot` rather than wiring a new surface to read it, because Swift already dropped `TaskExecutionSnapshot` completely in PR #2177 and `TaskExecutionSnapshot.reason` already carries the exact rendered outlook sentence for CLI output. `SessionRecord.outlook` stays untouched.

5. **0.16.0 withdrawal backfill in `task_auto.sql`**:
   - Left untouched: `task_auto.sql` is an immutable committed migration on `origin/main`, `task_ship_events` is marked `-- leaving → LOO-971` (new reads forbidden by `check_migrations.py`), and a migrated `off` now costs one taken checkpoint rather than an `--auto on`.

6. Pass 1 stores the off mark the checkpoint satisfied (`reviewed_off_at`), not a second wall-clock reading. `now_unix()` truncates to seconds, so comparing the two could silently land when off was said after review in that same second. Keep successive auto marks strictly increasing on write, including an on/off round trip. In a burst, the displayed set time can run ahead by a second per change. Moves copy the mark unchanged.
7. The CLI wait sentence includes both commands because `work update` alone does not resume a parked Run. Use “to review and continue” after the literal checkpoint name.
8. An exact-generation reply uses `run.answer`, which carries a party but no batch mode. Reject `-b` there rather than silently recording a personal review. `lf -b run <WORK>` retains its batch behavior.
9. Live and ended Runs both skip launch. Return whether to start from on_before_run and drop Settled entirely. The caller still distinguishes missing Work, and pending completion settles before returning.

10. Compression keeps the off mark and checkpoint rules unchanged. The short getting-started guide links to orchestration for landing exits, so the exact commands live in one walkthrough.
