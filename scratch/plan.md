# LOO-1221: Keep Claude structured-output turns intact in transcript reading

## Outcome

Claude Code Graph steps that require structured output (`--json-schema` / `StructuredOutput`) complete on their first turn instead of triggering spurious retry steers and failing with `read the final answer of <input> from <claude-jsonl>: it has no turn <turn_uuid>`; history records those turns `completed`, not `interrupted`.

## Done when (from the brief)

- `claude::read` keeps `isMeta: true` continuations in the active turn while peer cross-session messages can still wake new turns.
- `claude::read` closes a turn on `toolEndsTurn: true` so follow-up steers open their own turn and history records `completed` instead of `interrupted`.
- Non-error `model: "<synthetic>"` `"No response requested."` rows do not become agent messages or re-open turns, and `final_message` prefers `StructuredOutput` over trailing text.
- Background `<task-notification>` continuations inside a single step resolve the step's final structured answer cleanly.
- Focused unit/transcript tests cover all four cases and existing transcript/harness tests pass.

The brief's second bullet also names "non-error `StructuredOutput` tool results"; the concept review showed `toolEndsTurn` is on every one of them (3,323/3,323) and on nothing else, so the flag alone satisfies it (choice B below).

## Review targets

The next `concept-review` passes when, against the built code:

1. A `2cfdbe8a`-shaped replay test exists and passes: `prose end_turn` → `[structured-output-enforce]` (meta, no `turnOrigin`) → `StructuredOutput #1` + `toolEndsTurn` → `<task-notification>` → prose `end_turn` → enforce → `StructuredOutput #2` + `toolEndsTurn` → `<synthetic>` "No response requested." → unanswered `<task-notification>` → `<lf:message>` steer → `StructuredOutput #3` + `toolEndsTurn`. It shows: `claude::read` yields ended turns `u1`, `n1` (`continuation: true`), `u2` (`continuation: false`); `last_assistant_message` gives `u1` → #2 and `u2` → #3; `facts::record` writes `u1` and `u2` as `completed` with separate usage and no conflicting receipt.
2. A `turnOrigin: "peer"` meta row still starts its own turn; a meta row without `turnOrigin` (caveat, reminder, enforce, stop-hook) never does.
3. A schema-rejected `StructuredOutput` (`is_error: true`, no `toolEndsTurn`) leaves the turn open and is not returned as the answer; a later successful one wins.
4. An `isApiErrorMessage: true` synthetic row stays visible as an agent message.
5. The claude.rs user-row rule reads Claude's fields (`turnOrigin`, `toolEndsTurn`) — no `promptId` tracking, no `has_pending_wake`, `Turns::resolve` signature unchanged.
6. `cargo test -p loopflow-harness --lib transcript::` and `cargo test -p loopflow-execution --lib transcript::` pass.

## Row facts (scans of `~/.claude/projects/`, 2026-12-02/03)

From 12,456 transcripts over 30 days (concept review) and 5,790 over 14 days (kickoff probe):

- Turn-starting rows carry `turnOrigin`: `sdk` 5,636 · `peer` 2,254 · `human` 1,792 · `task_notification` 674 · `scheduled` 3 (14 days). Only 4 of 12,456 files have user rows with no `turnOrigin` anywhere.
- Rows without `turnOrigin` that the model answered after an ended turn are all `isMeta: true` nudges (enforce 185, stop-hook/goal check-ins ~135, cut-off 40); 0 non-meta. Median 15 ms from `end_turn` to the enforce row, max 326 ms.
- Caveats/reminders (`<local-command-caveat>`, `<system-reminder>`) are `isMeta: true` without `turnOrigin` and are never answered.
- `toolEndsTurn: true`: on 3,323/3,323 successful `StructuredOutput` results, 0/4 failed ones, 0 other tools.
- Non-error `<synthetic>` rows: 74/74 are `stop_reason: "stop_sequence"`, `"No response requested."`. All 432 synthetic errors set `isApiErrorMessage: true`.
- `ClaudeDecoder` (`rust/loopflow-harness/src/claude_decode.rs:91-94`) holds `TurnCompleted` while background tasks run, so the recorded `turn_id` is the initial `sdk` UUID even after `<task-notification>` turns (`turnOrigin: "task_notification"`, new `promptId`, each with its own `StructuredOutput`). An unanswered notification can precede an `<lf:message>` steer (`2cfdbe8a` lines 762-769).
- One row in 30 days had a real assistant row after a `toolEndsTurn` result; re-opening the same turn under its id is the right reading.

## Design

### `rust/loopflow-harness/src/transcript/mod.rs`

- `Turn` gains `#[serde(skip)] pub continuation: bool` (reader metadata like `receipt`; `lf history show --transcript --json` unchanged).
- `Turns::woke` becomes a private `Wake { id, at, continuation }`. `wake` sets `continuation: false`; new `wake_continuation` sets `true`. `current` pushes with the wake's flag; `start` pushes `false`. A steer arriving after an unanswered notification overwrites the wake, so it is never a continuation.
- `Turns::resolve` unchanged.

### `rust/loopflow-harness/src/transcript/claude.rs`

User rows, after resolving `tool_result` blocks:

```rust
if is_interruption(row) {
    turns.end(TurnState::Interrupted, stamp());
} else if row["toolEndsTurn"] == true {
    turns.end(TurnState::Ended, stamp());
} else if answered {
    turns.current();
} else if is_task_notification(row, &text) {
    turns.wake_continuation(request(), stamp());
} else if row["isMeta"] != true || row["turnOrigin"].is_string() {
    turns.wake(request(), stamp());
}
// a meta row with no turnOrigin is inside the turn it follows
```

`is_task_notification`: `turnOrigin == "task_notification"` or text contains `<task-notification>` (old fixtures lack the field). A nudge after `end_turn` wakes nothing; the next assistant row re-opens the same turn through `Turns::current` (`mod.rs:652`). Non-meta rows still wake without `turnOrigin`, so `a_turn_starts_at_what_woke_the_agent_and_holds_input_queued_before_it_ends` stands.

Assistant rows: skip `model == "<synthetic>" && isApiErrorMessage != true` before `turns.current()` and the usage tally.

### `rust/loopflow-execution/src/transcript/answer.rs`

- `final_message(turn)` stays one reverse scan, preferring a non-`Failed` `StructuredOutput` input over trailing text (two passes over the same items, or scan for the tool first then text).
- `last_assistant_message` finds the target turn (Pi fallback unchanged), extends across following turns with `continuation: true`, and returns the latest structured output in that span, else the latest final text. The structured-then-text helpers stay private to this walk.

### Tests

- `claude.rs`: enforce and cut-off meta rows keep the turn's id and usage; peer meta row wakes; `toolEndsTurn` ends the turn and a following `<lf:message>` opens its own; `is_error` `StructuredOutput` keeps it open; synthetic filler ignored, `isApiErrorMessage` kept; notification marks `continuation`, superseded by a steer does not.
- `answer.rs`: structured beats trailing text; failed structured skipped; single and chained continuations; no bleed into the next steer; the full replay (target 1).
- `facts.rs`: add `continuation: false` to the `Turn` literal in `one_live_completion_covers_the_turns_queued_into_it`; the replay records `completed` turns without conflicting usage.

Run `cargo fmt` and the two suites in target 6. In this shallow checkout set `LOOPFLOW_MIGRATION_ORDER` per AGENTS.md (SQLite schema section) for the execution suite.

## Design choices for review

A. **Start a turn from `turnOrigin`, not `promptId` equality** (concept review finding 1, question 1 → 1a). Cost: between a nudge row and the model's first row after it, `lf session list` shows the Session finished rather than working — the same as today, usually milliseconds to seconds. Passed over: the kickoff plan's `prompt_id` tracking with an immediate re-open on same-`promptId` meta rows (`has_pending_wake`, a four-branch ladder), which only buys that window. Reversible; no wire or schema change.

B. **End a structured turn on `toolEndsTurn` alone** (finding 2, question 2 → 2a). Passed over: also matching the tool name, which needed `Turns::resolve` to return the name. If a Claude release drops the flag, structured steps show up `interrupted` in history again — how this Task was found.

C. **Background-task turns stay separate `Turn`s flagged `continuation`** (finding 3). Folding them into the request's turn breaks interactive usage recording (the first turn's usage is written at its end, minutes before the notification); reading rows between request UUIDs would be a second Claude row reader. Flag on `Turn`, not inferred from its first request, because of the unanswered-notification case.

D. **Skip synthetic rows on `isApiErrorMessage != true`, not on the text.**

E. **Ignore `Lifecycle::Failed` `StructuredOutput` in answers.** `Running` (fixtures without a result row) still counts.

## Consumers (no code change beyond tests)

Graph routing (`rust/loopflow/src/lf/commands/graph.rs`, `answer::input_final_answer`), PR repair (`ops/pr_landing.rs`), `lf history show --final`, `facts::record` / `record_ended`, live state (`live::read_current`, `human_session/turns.rs`), conversation logs and `history_transcript` (filler disappears). Codex, Pi, OpenCode and Antigravity readers are untouched; Codex enforces schemas natively, Antigravity already ignores `SYSTEM_MESSAGE` rows.

Error states kept: missing transcript or unknown turn id still errors naming file and turn; a turn with only filler and no structured output returns `None`.

Out of scope: `ClaudeDecoder`, `history.turns` schema, `input_recorded_answer`, how `isApiErrorMessage` rows affect `TurnState`. No migration, no DTO change, no security surface.

## Pass

One pass builds all of the above and the tests; it teaches whether the `turnOrigin` rule holds on the old fixtures and whether the replay lines up with real `2cfdbe8a` rows.

## Demo

The two focused suites, with the `2cfdbe8a` replay test showing every step's latest `StructuredOutput` resolved and every finished turn `completed`.

## Deferred findings

- **`is_user_input` vs `turnOrigin: "human"`** (concept review finding 4): two answers to "did a person type this". They disagree today (801 human rows start with `<`, slash commands among them); replacing the twelve-marker deny-list changes what `RequestSource::Person` means in logs and history. Would take a comparison over real rows and a decision on slash commands. Separate Task.
- **Nothing detects a Claude release renaming `turnOrigin` or `toolEndsTurn`.** Symptom would be `interrupted` rows and peer messages merging into turns. A drift check would take a periodic scan; not needed for this Task.
