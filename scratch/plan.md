# LOO-1221: Keep Claude structured-output turns intact in transcript reading

## User-visible outcome

Claude Code Graph steps that require structured output (`--json-schema` / `StructuredOutput`) complete on their first turn instead of triggering spurious retry steers and failing with `read the final answer of <input> from <claude-jsonl>: it has no turn <turn_uuid>`. Specifically:

- In-turn meta continuations (`[structured-output-enforce]`, `"Your response above was cut off mid-stream"`, `"Stop hook feedback:"`, and similar `isMeta: true` non-origin rows) keep the active turn open under its original UUID instead of splitting the `StructuredOutput` call into a fake turn.
- A non-error `StructuredOutput` tool result (`toolEndsTurn: true`, or any non-error `tool_result` resolving a `StructuredOutput` tool call) ends the turn cleanly (`TurnState::Ended`), so `history.db` records `completed` instead of `interrupted`, follow-up `<lf:message>` steers open a distinct turn under their own UUID, and later reads avoid conflicting-usage recording gaps.
- Non-error `model: "<synthetic>"` resume filler (`"No response requested."`) is ignored instead of re-opening ended turns or masking `StructuredOutput`, while `isApiErrorMessage: true` synthetic rows (rate limits, account-mismatch errors) remain visible.
- Background `<task-notification>` continuations that run inside a single `claude -p` step resolve to the step's latest structured/final answer rather than a stale earlier `StructuredOutput` from before the background task finished.

## Acceptance check

Run the focused transcript test suites across `loopflow-harness` and `loopflow-execution` (in a shallow checkout where `migration-order.txt` trails `origin/main`, generate `LOOPFLOW_MIGRATION_ORDER` by appending newer first-parent slugs from `origin/main` to `rust/loopflow-storage/migration-order.txt`):

```bash
cargo test -p loopflow-harness --lib transcript::
python3 - <<'EOF' > /tmp/lf_migration_order.txt
import subprocess, pathlib
order = pathlib.Path("rust/loopflow-storage/migration-order.txt").read_text().splitlines()
seen = set(order)
out = subprocess.check_output(
    ["git", "log", "--first-parent", "--reverse", "--diff-filter=A", "--format=",
     "--name-only", "origin/main", "--", "rust/loopflow-storage/src/migrations"],
    text=True,
).splitlines()
for line in out:
    if line.startswith("rust/loopflow-storage/src/migrations/") and line.endswith(".sql"):
        slug = line.split("/")[-1][:-4]
        if not slug[0].isdigit() and slug not in seen:
            order.append(slug); seen.add(slug)
print("\n".join(order))
EOF
LOOPFLOW_MIGRATION_ORDER=/tmp/lf_migration_order.txt \
  cargo test -p loopflow-execution --lib transcript::
rm -f /tmp/lf_migration_order.txt
```

Expected result: all existing tests pass alongside new tests exercising all four failure modes individually and together in a single `2cfdbe8a`-shaped multi-turn replay (`prose end_turn` -> `[structured-output-enforce]` -> `StructuredOutput #1` (`toolEndsTurn: true`) -> `<task-notification>` -> `prose end_turn` -> `[structured-output-enforce]` -> `StructuredOutput #2` (`toolEndsTurn: true`) -> `<synthetic>` `"No response requested."` -> unanswered `<task-notification>` -> `<lf:message>` follow-up steer -> `StructuredOutput #3` (`toolEndsTurn: true`)), verifying:

- `claude::read` yields 3 ended turns (`u1`, `n1` marked `continuation: true`, `u2` marked `continuation: false`).
- `answer::last_assistant_message` resolves `u1` to `StructuredOutput #2` and `u2` to `StructuredOutput #3`.
- `facts::record` records `u1` and `u2` as `completed` (not `interrupted`) with separate usage rows and zero conflicting receipts.
- `live::read_current` / `live::last_turns` report `TurnState::Ended` after `toolEndsTurn: true` + `<synthetic>` filler, and `TurnState::Running` during a same-`promptId` meta continuation.

## Source of truth

Claude's native JSONL transcript (`<claude_home>/projects/<project>/<conversation_id>.jsonl`) read once through `loopflow_harness::transcript::claude::read` (`rust/loopflow-harness/src/transcript/claude.rs`). Every consumer — Graph routing (`answer::input_final_answer`), PR repair conclusions (`ops::pr_landing`), live session turn state (`live::read_current`), history usage/completion backfill (`facts::record` / `facts::record_ended`), cross-provider conversation logs (`ops::human_session::conversation_log`), and `lf history show --transcript` (`history_transcript`) — derives its view from `Turn` values produced by `transcript::read` / `transcript::live::last_turns`.

## Probe findings from real Claude transcripts

Scanning 5,790 Claude transcripts written over the last 14 days under `~/.claude/projects/` (1,899 non-compact `turnOrigin: "sdk"` turns in files with `StructuredOutput`) established the exact row shapes:

1. **`isMeta: true` rows** (`claude.rs:33,52`):
   - New-turn meta triggers always carry `turnOrigin` and a new `promptId`: `turnOrigin: "peer"` (`promptSource: "system"`, `<cross-session-message>`, 2,318 rows) and `turnOrigin: "scheduled"` (`promptSource: "system"`, 3 rows).
   - In-turn continuations carry `isMeta: true`, the active turn's `promptId`, and no `turnOrigin`: `[structured-output-enforce]` (142), `"Your response above was cut off mid-stream..."` (32), `"Stop hook feedback: ..."` (49+), plus in-turn attachments (`[Image: ...]`, `Base directory for this skill:`).
   - Non-waking caveats/reminders (`<local-command-caveat>`, `<system-reminder> <tools-used-before-summary>`) carry `isMeta: true`, no `turnOrigin`, and a different/missing `promptId`.
   - Across all 5,790 transcripts: **0** `isMeta: true` rows without `turnOrigin` and with a different `promptId` were followed by an assistant response; **235/235** same-`promptId` post-`end_turn` `isMeta: true` rows were followed by an assistant response (0 orphans).
2. **`StructuredOutput` & `toolEndsTurn`** (`claude.rs:36-53`):
   - `toolEndsTurn: true` appeared 1,857 times, always on a non-error `StructuredOutput` `tool_result` (`toolUseResult: "Structured output provided successfully"`).
   - 1 `StructuredOutput` `tool_result` failed schema validation (`is_error: true`, `toolEndsTurn` absent) and continued the turn so the model could retry.
3. **`model: "<synthetic>"` rows** (`claude.rs:55-82,129`):
   - All 74/74 non-error (`isApiErrorMessage != true`) `<synthetic>` rows were `stop_reason: "stop_sequence"`, `isApiErrorMessage: false`, `text: "No response requested."`.
   - All 432/432 real synthetic error messages (rate limits, account mismatch, 529 overloaded, login expired, low credits, sleep mid-response) set `isApiErrorMessage: true`.
4. **Background `<task-notification>` continuations** (`2cfdbe8a-ee11-44b3-b489-aef58c5f42ac.jsonl` and 44 similar transcripts):
   - `ClaudeDecoder` (`rust/loopflow-harness/src/claude_decode.rs:91-94`) defers `TurnCompleted` while `background_tasks_changed` is non-empty, so `session_events.turn_id` records the initial `sdk` prompt UUID even after 1+ `<task-notification>` turns (`turnOrigin: "task_notification"`, new `promptId`, each ending with its own `StructuredOutput` + `toolEndsTurn: true`).
   - An unanswered `<task-notification>` can precede a subsequent `<lf:message>` steer (`2cfdbe8a` lines 762-769), leaving both `Request` items in the new steer turn's `items` while the steer's UUID overwrote `Turns::woke`. Identifying continuations by inspecting `turn.requests().next()` would misclassify that new steer turn as a continuation.
   - Simulating the design below across all 1,899 real SDK turns in `StructuredOutput` transcripts produced **0** missing SDK turns and **0** non-ended `StructuredOutput` turns.

## Design

### 1. `rust/loopflow-harness/src/transcript/mod.rs`

- Add `#[serde(skip)] pub continuation: bool` on `Turn` (internal reader metadata like `receipt`; wire JSON for `lf history show --transcript --json` does not change).
- Replace `Turns::woke: Option<(Option<String>, Option<String>)>` with a small private `Wake { id: Option<String>, at: Option<String>, continuation: bool }`. Keep `wake(&mut self, id, at)` (`continuation: false`) and add `wake_continuation(&mut self, id, at)` (`continuation: true`). When `Turns::current` consumes `self.woke`, it pushes the turn with `woke.continuation`; `Turns::start` always pushes with `continuation: false`.
  - Consequence: if an unanswered `<task-notification>` calls `wake_continuation` and a subsequent `<lf:message>` steer arrives before any assistant row (`2cfdbe8a` lines 762-769), `wake` overwrites `self.woke` with `continuation: false`, so the steer turn is never misclassified as a continuation.
- Have `Turns::resolve(&mut self, call: &str, failed: bool, text: String) -> Option<String>` return the matched tool's `name` so callers can detect non-error `StructuredOutput` completion without duplicating tool tracking.

### 2. `rust/loopflow-harness/src/transcript/claude.rs`

- Track `prompt_id: Option<String>` for the active/pending turn in `claude::read`:
  - Updated when `is_user_input(row)` starts a turn, or when a waking user row arrives while `turns.open().is_none()` (including clearing to `None` if the new waking row has no `promptId`).
- On `Some("user")`:
  - `is_user_input(row)`: unchanged (`turns.start`, `turns.request(..., Person)`), plus set `prompt_id`.
  - Resolve `tool_result` blocks; set `ends_turn = row["toolEndsTurn"].as_bool() == Some(true)` or `true` when any non-error `tool_result` resolves `"StructuredOutput"`.
  - Transition order:
    1. `is_interruption(row)` -> `turns.end(TurnState::Interrupted, stamp())`
    2. `ends_turn` -> `turns.end(TurnState::Ended, stamp())`
    3. `answered` -> `turns.current()`
    4. `is_meta`:
       - Compute `same_prompt = row_prompt_id.is_some() && row_prompt_id == prompt_id.as_deref()`.
       - If `row["turnOrigin"].is_string() && !same_prompt` (e.g. `peer`, `scheduled`): update `prompt_id` when `turns.open().is_none()`, and call `turns.wake(request(), stamp())`.
       - Else if `same_prompt && turns.open().is_none() && !turns.has_pending_wake() && !turns.turns.is_empty()`: call `turns.current()` so live readers immediately see the turn as `Running` again during enforcement/stop-hook retries.
       - Otherwise (caveats, reminders, pre-reply skill/image meta rows, or synthetic test rows without `promptId`): do nothing — do not overwrite `turns.woke` and do not start a new turn; if an assistant row follows, `turns.current()` re-opens the last turn.
    5. Non-meta injected row (`<lf:...>`, `<task-notification>`, etc.):
       - Update `prompt_id` when `turns.open().is_none()`.
       - If `is_task_notification(row, &text)` (`row["turnOrigin"] == "task_notification" || text.contains("<task-notification>")`), call `turns.wake_continuation(request(), stamp())`; else `turns.wake(request(), stamp())`.
- On `Some("assistant")`:
  - Skip non-error synthetic filler before `turns.current()` and `tally.count(...)`:
    `row["message"]["model"] == "<synthetic>" && row["isApiErrorMessage"].as_bool() != Some(true)`.
  - Keep `isApiErrorMessage: true` rows as normal assistant messages.

### 3. `rust/loopflow-execution/src/transcript/answer.rs`

- Factor `final_message(turn: &Turn) -> Option<String>` into two helpers:
  - `structured_output(turn: &Turn) -> Option<String>`: reverse scan `turn.agent()` for `ConversationItem::Tool { name, status, input: Some(input), .. }` where `name == "StructuredOutput" && *status != Lifecycle::Failed`.
  - `final_text(turn: &Turn) -> Option<String>`: reverse scan `turn.agent()` for `ConversationItem::Message { text, phase, .. }` where `phase.as_deref().is_none_or(|p| p == "final_answer") && !text.trim().is_empty()`.
  - `final_message(turn)` returns `structured_output(turn).or_else(|| final_text(turn))`.
- In `last_assistant_message(harness, source, turn)`:
  - Locate the target turn's index (reverse search by `candidate.id == Some(turn)`, falling back to `turns.len() - 1` for `HarnessKind::Pi`).
  - Extend forward across contiguous `turns[index + 1..]` where `candidate.continuation` is `true` to form `span = &turns[index..=index + continuations]`.
  - Return `span.iter().rev().find_map(structured_output).or_else(|| span.iter().rev().find_map(final_text))`.

## Design choices made for review

1. **Keep `<task-notification>` as its own `Turn` flagged `continuation: true` rather than folding it into the parent turn in `claude::read`.**
   - *Why:* Preserves the existing contract in `claude::tests::a_turn_starts_at_what_woke_the_agent_and_holds_input_queued_before_it_ends`, avoids conflicting per-turn usage writes in `history.turns` (`facts.rs` writes `u1`'s usage at `Moment::TurnEnd` before a background task finishes minutes later), and keeps live turn elapsed time accurate in `lf session list`.
   - *Passed over:* Folding `<task-notification>` into the parent turn in `claude::read`; inspecting `turn.requests()` in `answer.rs` without a `continuation` flag (misclassifies a follow-up `<lf:message>` steer preceded by an unanswered `<task-notification>`).
2. **Re-open an ended turn immediately on same-`promptId` non-origin `isMeta: true` rows.**
   - *Why:* Live status (`read_current`) shows `TurnState::Running` immediately while Claude generates the enforcement/stop-hook retry instead of reporting `Ended`; 235/235 such rows in real transcripts were followed by an assistant reply.
   - *Passed over:* Waiting until the next `assistant` row arrives.
3. **Skip all non-error `model: "<synthetic>"` assistant rows (`isApiErrorMessage != true`).**
   - *Why:* 74/74 non-error `<synthetic>` rows across 5,790 transcripts were `"No response requested."` and 432/432 errors set `isApiErrorMessage: true`; avoids brittle string matching.
   - *Passed over:* Exact text match on `"No response requested."`.
4. **Ignore `Lifecycle::Failed` `StructuredOutput` calls in `final_message`.**
   - *Why:* A schema-rejected `StructuredOutput` (`is_error: true`) is followed by a retry or error and must not be returned as the turn's valid structured output; `Lifecycle::Running` (fixtures without a `tool_result` row) still matches.
   - *Passed over:* Matching `StructuredOutput` regardless of `status`.

## Affected surfaces and consumers

- **Graph routing (`rust/loopflow/src/lf/commands/graph.rs:1195`)**: calls `answer::input_final_answer`; receives the true `StructuredOutput` JSON on the first pass (and the latest one after background `<task-notification>` continuations), eliminating spurious retry steers and `it has no turn` failures.
- **PR repair conclusion (`rust/loopflow-execution/src/ops/pr_landing.rs:488`)**: calls `answer::input_final_answer`; benefits automatically if a `ci-fix` Claude step uses background tasks or hits synthetic resume filler.
- **`lf history show --final` (`rust/loopflow/src/lf/commands/session_history.rs:100`)**: calls `answer::input_final_answer_for_people`; returns the same corrected answer while transcripts exist.
- **`history.turns` backfill (`rust/loopflow-execution/src/transcript/facts.rs`)**: `StructuredOutput` turns now carry `TurnState::Ended`, so `facts::record` writes `"completed"` instead of `"interrupted"`, `record_ended` captures their usage promptly, and follow-up steers write their own turn row without conflicting-usage gaps. Update the `Turn` struct literal in `facts::tests::one_live_completion_covers_the_turns_queued_into_it` for the new `#[serde(skip)] continuation: false` field.
- **Live session turn status (`rust/loopflow-harness/src/transcript/live.rs`, `rust/loopflow-execution/src/ops/human_session/turns.rs`)**: `read_current` / `last_turns` report `TurnState::Ended` after `toolEndsTurn: true` (and stay `Ended` across `<synthetic>` filler), and expand the tail window past a mid-turn `isMeta` row because it no longer fabricates a `started_at`.
- **Cross-provider logs & `lf history show --transcript` (`conversation_log.rs`, `history_transcript.rs`)**: synthetic `"No response requested."` messages no longer pollute logs or transcript views; `SessionTranscript` JSON wire schema is unchanged (`continuation` is `#[serde(skip)]`).
- **Sibling harnesses (verified, no change needed)**:
  - **Codex** (`transcript/codex.rs`, `answer.rs:81-91`): reads `task_complete.last_agent_message` by `turn_id`; enforces `--output-schema` natively with no `StructuredOutput` tool or `<task-notification>` turns.
  - **Pi** (`transcript/pi.rs`, `answer.rs:98`): ends turns on any `stopReason != "toolUse"` and resolves `turns.last()`.
  - **OpenCode** (`transcript/opencode.rs`): ends turns on `finish != "tool-calls"` or `idle`.
  - **Antigravity** (`transcript/antigravity.rs`): already ignores `SYSTEM_MESSAGE` rows so background subagent continuations stay in the active turn (`an_antigravity_turn_goes_on_when_the_model_answers_a_system_message`).

## Absent and error states

- Missing transcript file, removed account home, or unknown `turn_id`: `input_final_answer` still returns an explicit error naming the file/conversation/turn (no silent fallback to empty answer or `history.turns` for routing).
- `StructuredOutput` with `is_error: true` (schema mismatch): turn remains `Running`, `StructuredOutput` is marked `Lifecycle::Failed` and skipped by `structured_output()`; if a later retry succeeds, the retry's `StructuredOutput` wins; if none succeeds, falls back to final text or `None`.
- Turn with no `StructuredOutput` and only `<synthetic>` `"No response requested."`: returns `None` (not `"No response requested."`), triggering normal missing-answer handling.
- Turn ending with `isApiErrorMessage: true` (`model: "<synthetic>"`, e.g. rate limit or account mismatch): preserved as an assistant `ConversationItem::Message` so error text stays visible in logs and answers.
- Missing `promptId` in older transcripts or minimal fixtures: `isMeta: true` without `turnOrigin` still does not wake a new turn, so subsequent assistant rows stay in the prior turn.

## Operational boundary

- Pure single-pass O(rows) scan in `claude::read`, zero additional file I/O, zero SQLite schema/migration changes, and no wire DTO changes.
- Tail-window reading (`live::last_turns`, 128 KiB -> 8 MiB) improves: a tail cut before a mid-turn `isMeta` row no longer fabricates a `started_at`, so the window grows back to the true turn start.

## Security and privacy

No auth, credential forwarding, outbound network/telemetry, server exposure, or deployment paths are touched; `lf security-review` is not required.

## Exclusions

- Changes to `ClaudeDecoder` live stream-json decoding (`rust/loopflow-harness/src/claude_decode.rs`), which already defers `TurnCompleted` across background tasks and preserves the initial request UUID.
- Changes to `history.turns` schema or `input_recorded_answer` SQL fallback (only read for people after the 30-day native transcript expires).
- Changing how `isApiErrorMessage: true` (`stop_reason: "stop_sequence"`) affects `TurnState` (out of scope; kept as-is).

## What goes

No files, public APIs, tests, or fixtures are removed. All existing transcript tests across Claude, Codex, Pi, OpenCode, and Antigravity — including `a_turn_starts_at_what_woke_the_agent_and_holds_input_queued_before_it_ends`, `claude_log_keeps_conversation_and_failures_only`, and `a_claude_transcript_writes_each_finished_turn_once` — survive intact.

## Pass

Single end-to-end pass (all three files are small, tightly coupled, and verified by one focused test run):

1. Update `Turn` (`#[serde(skip)] pub continuation: bool`), `Turns::wake_continuation`, and `Turns::resolve` return value in `rust/loopflow-harness/src/transcript/mod.rs`.
2. Update `rust/loopflow-harness/src/transcript/claude.rs` for:
   - `isMeta: true` in-turn continuations vs. `turnOrigin` (`peer` / `scheduled`) new-turn wakes
   - `toolEndsTurn: true` and non-error `StructuredOutput` turn closure (while keeping `is_error: true` open)
   - skipping non-error `model: "<synthetic>"` rows while preserving `isApiErrorMessage: true`
   - marking `<task-notification>` wakes via `wake_continuation`
3. Update `rust/loopflow-execution/src/transcript/answer.rs` so `final_message` prefers non-failed `StructuredOutput` over trailing text and `last_assistant_message` walks contiguous `continuation` turns for the step's latest answer.
4. Update the `Turn` literal in `rust/loopflow-execution/src/transcript/facts.rs` tests and add focused unit/transcript tests in:
   - `rust/loopflow-harness/src/transcript/claude.rs`: `[structured-output-enforce]` & cut-off `isMeta` continuations keep turn UUID and usage; `turnOrigin: "peer"` `isMeta` still wakes a new turn; `toolEndsTurn: true` and non-error `StructuredOutput` close the turn so a follow-up `<lf:message>` opens its own turn; `is_error: true` `StructuredOutput` leaves the turn open; non-error `<synthetic>` `"No response requested."` is ignored without re-opening the turn while `isApiErrorMessage: true` is kept; `<task-notification>` marks `continuation: true`, and an unanswered `<task-notification>` superseded by `<lf:message>` yields `continuation: false`.
   - `rust/loopflow-execution/src/transcript/answer.rs`: `final_message` prefers `StructuredOutput` over trailing text and skips `Lifecycle::Failed` `StructuredOutput`; `last_assistant_message` resolves across single and chained `<task-notification>` continuations without bleeding into a subsequent `<lf:message>` turn, including the full `2cfdbe8a`-shaped end-to-end sequence.
   - `rust/loopflow-execution/src/transcript/facts.rs`: a `StructuredOutput` (`toolEndsTurn: true`) turn records `status = "completed"` (not `"interrupted"`) and a follow-up `<lf:message>` steer records as its own separate turn without conflicting usage.
5. Run `cargo fmt`, `cargo test -p loopflow-harness --lib transcript::`, and `cargo test -p loopflow-execution --lib transcript::` (with `LOOPFLOW_MIGRATION_ORDER` from the acceptance check in this shallow checkout).

## Demo

After implementing, run the two acceptance-check test commands above (`loopflow-harness` and `loopflow-execution` `transcript::` suites).

The end-to-end `2cfdbe8a` replay test in `answer::tests` and `facts::tests` shows a Claude transcript with `[structured-output-enforce]`, `toolEndsTurn: true`, `<task-notification>` continuation, `<synthetic>` `"No response requested."`, and a follow-up `<lf:message>` steer resolving every step's latest `StructuredOutput` cleanly and recording every finished turn as `completed`.

## Done when

- `claude::read` keeps `isMeta: true` continuations (matching `promptId` / non-origin) in the active turn while `turnOrigin: "peer"` / `"scheduled"` messages still wake new turns.
- `claude::read` closes a turn on `toolEndsTurn: true` and non-error `StructuredOutput` tool results so follow-up steers open their own turn and history records `completed` instead of `interrupted`.
- Non-error `model: "<synthetic>"` `"No response requested."` rows do not become agent messages or re-open turns (while `isApiErrorMessage: true` rows remain), and `final_message` prefers non-failed `StructuredOutput` over trailing text.
- Background `<task-notification>` continuations inside a single step resolve the step's final structured answer cleanly without bleeding into subsequent steers.
- Focused unit/transcript tests cover all four cases and existing transcript/harness tests pass.
