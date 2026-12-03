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

All met. The concept review after pass 4 (`0acbb8bd0e`, `scratch/concept-review.html`) found `write_completion_in` back to its base behavior (a turn keeps its first end; a different second completion is a conflict), the later-completion test gone, the module comment saying only usage and the answer advance, and storage `sqlite::turns::` passing (6) at `d96ba6c84c`. Execution `transcript::` (31) last ran at `ae29194c87`; only `scratch/` moved since. Pass 4 measured the primary-key plan on 100,000 seeded turns; the function is the base's, unchanged.

No target is open. The pass-4 review's new finding (a background job's wake as the turn it follows) is under Deferred findings for ship-review: Done when holds without it, and each review since pass 2 has raised a new target, so a fifth pass would continue that pattern.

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
} else if is_task_notification(row) {
    turns.wake_continuation(request(), stamp());
} else if row["isMeta"] != true || row["turnOrigin"].is_string() {
    turns.wake(request(), stamp());
}
// a meta row with no turnOrigin is inside the turn it follows
```

`is_task_notification`: `turnOrigin == "task_notification"` (choice G; pass 1 also matched the text, pass 2 removes it). A nudge after `end_turn` wakes nothing; the next assistant row re-opens the same turn through `Turns::current` (`mod.rs:652`). Non-meta rows still wake without `turnOrigin`, so `a_turn_starts_at_what_woke_the_agent_and_holds_input_queued_before_it_ends` stands.

Assistant rows: skip `model == "<synthetic>" && isApiErrorMessage != true` before `turns.current()` and the usage tally.

### `rust/loopflow-execution/src/transcript/answer.rs`

- One private `final_answer` scan over a span of turns prefers the latest non-`Failed` `StructuredOutput` input, else the final text.
- Pass 2: one function takes the turns and a position, extends across following `continuation` turns, and returns that span's answer. `last_assistant_message` (after finding the turn; Pi fallback unchanged) and `facts::usage` both call it; `final_message` is gone. Built in pass 2.

### Tests

- `claude.rs`: enforce and cut-off meta rows keep the turn's id and usage; peer meta row wakes; `toolEndsTurn` ends the turn and a following `<lf:message>` opens its own; `is_error` `StructuredOutput` keeps it open; synthetic filler ignored, `isApiErrorMessage` kept; notification marks `continuation`, superseded by a steer does not.
- `answer.rs`: structured beats trailing text; failed structured skipped; single and chained continuations; no bleed into the next steer; the full replay (target 1).
- `facts.rs`: add `continuation: false` to the `Turn` literal in `one_live_completion_covers_the_turns_queued_into_it`; the replay records `completed` turns without conflicting usage.

Run `cargo fmt`, both `transcript::` suites and the Claude recency test in `provider_conversation`. In this shallow checkout set `LOOPFLOW_MIGRATION_ORDER` per AGENTS.md (SQLite schema section) for the execution suite.

## Design choices for review

A. **Start a turn from `turnOrigin`, not `promptId` equality** (concept review finding 1, question 1 → 1a). Cost: between a nudge row and the model's first row after it, `lf session list` shows the Session finished rather than working — the same as today, usually milliseconds to seconds. Passed over: the kickoff plan's `prompt_id` tracking with an immediate re-open on same-`promptId` meta rows (`has_pending_wake`, a four-branch ladder), which only buys that window. Reversible; no wire or schema change.

B. **End a structured turn on `toolEndsTurn` alone** (finding 2, question 2 → 2a). Passed over: also matching the tool name, which needed `Turns::resolve` to return the name. If a Claude release drops the flag, structured steps show up `interrupted` in history again — how this Task was found.

C. **Background-task turns stay separate `Turn`s flagged `continuation`** (finding 3; challenged by the pass-4 review, see Deferred findings). Folding them into the request's turn breaks interactive usage recording (the first turn's usage is written at its end, minutes before the notification); reading rows between request UUIDs would be a second Claude row reader. Flag on `Turn`, not inferred from its first request, because of the unanswered-notification case.

D. **Skip synthetic rows on `isApiErrorMessage != true`, not on the text.**

E. **Ignore `Lifecycle::Failed` `StructuredOutput` in answers.** `Running` (fixtures without a result row) still counts.

F. **A turn's kept answer follows its continuation turns** (review question 1 → 1a, taken headless; recommended). `lf history show --final` on a chat request returns what the agent said after a background job finished, the same rule a Graph step routes on. The Stop hook may see a shorter span before a notification. Pass 3 lets the later read update the kept answer and usage (choice H). Passed over: 1b, following background jobs only for Graph steps, which keeps two answer rules. Reversible; no schema change.

G. **Drop the text test for notifications** (review finding 2). Passed over: field first, `starts_with` fallback when absent — two rules kept for transcripts older than a month (4 of 12,456 files lack `turnOrigin`) whose steps were already routed.

H. **A later reading of a turn replaces the kept one** (concept review after pass 2, question 1 → 1a, taken headless; recommended). Revisits the pass-2 plan's "first write still wins", an agent-drawn fence resting on the belief that a `claude -p` step's first write sees the whole step; the `2cfdbe8a` Stop-hook rows show it doesn't. Codex, Pi and OpenCode readings of a finished turn are identical on every read, so nothing changes for them. Passed over: 1b, leave history and file it separately (step cost short and a conflicting-usage gap logged on every nudged step, the brief's symptom, now caused by this branch's re-open rule); hook skips a turn ending on a nudge (a 5 ms race, misses the second hook); hook writes only followed turns (an idle chat's last turn shows no usage). Pass 4 narrows H to usage and the answer: completion keeps its first end, since no caller writes a second (concept review after pass 3, finding 1). Reversible; no schema or wire change.

## Consumers (no code change beyond tests; pass 3 changes the store's write rules under them)

Graph routing (`rust/loopflow/src/lf/commands/graph.rs`, `answer::input_final_answer`), PR repair (`ops/pr_landing.rs`), `lf history show --final`, `facts::record` / `record_ended`, live state (`live::read_current`, `human_session/turns.rs`), conversation logs and `history_transcript` (filler disappears). Codex, Pi, OpenCode and Antigravity readers are untouched; Codex enforces schemas natively, Antigravity already ignores `SYSTEM_MESSAGE` rows.

Error states kept: missing transcript or unknown turn id still errors naming file and turn; a turn with only filler and no structured output returns `None`.

Out of scope: `ClaudeDecoder`, `history.turns` schema (pass 3 changes write rules, not columns), `input_recorded_answer`, how `isApiErrorMessage` rows affect `TurnState`. No migration, no DTO change, no security surface.

## Passes

1. **Built** (d2a28bb2a8): reader rule, `continuation`, answer walk, replay fixture `rust/loopflow-harness/src/transcript/testdata/claude_structured_output.jsonl`, tests. The `turnOrigin` rule held on the old fixtures except the three notification rows that predate the field.
2. **Built** (3f3726f2a6): transcript reads and saved history use the same continuation-aware answer; the notification origin also drives human-input recency; a steer quoting the notification tag has its own answer.
3. **Built** (99b1996f03): later ends can replace usage and completion, changed final messages replace saved answers, and the Stop hook and exit replay keeps the structured result.
4. **Built** (ae29194c87): restore the first recorded completion. Later reads can still update usage and the final answer.

## Demo

The two focused suites, with the `2cfdbe8a` replay test showing every step's latest `StructuredOutput` resolved and every finished turn `completed`.

## Deferred findings

- **Read a background job's wake as the turn it follows** (concept review after pass 4, finding 1 and question 1; reviewer recommends fixing here, decision for ship-review). `ClaudeDecoder` treats the wake as the same turn; the reader opens `n1` flagged `continuation`, and `final_answer` walks across it. Usage and status are not joined: `n1` keeps its own tokens and prints `running` for good in `lf session history` (`rust/loopflow/src/lf/commands/session.rs:283-290`). On this Machine, 293 never-ended Claude turns in 14 days (1.1M output tokens) started on a notification; that split predates this branch (base test `a_turn_starts_at_what_woke_the_agent_and_holds_input_queued_before_it_ends` asserts it). Choice C's reason (first usage reading kept) stopped holding when pass 3 let usage advance. Proposal: notifications wake nothing, `Turns::current` re-opens the prior turn and takes `waiting`; delete `Turn.continuation`, `Wake.continuation`, `wake_continuation`, `wake_from`; `final_answer(turn)` scans one turn; `facts::usage` takes the turn. Cost: changes that base test; a chat's woken turn shows `running` with its original start for the seconds of the wake; the Stop hook may leave a long chat's woken turn to the exit read. 1a (one turn) vs 1b (two turns as built, fix `n1`'s status separately). One pass if taken.

- **One reading, two store calls** (concept review after pass 3, finding 2): `facts::usage` writes usage (later end wins) and the answer (last arrival wins) in separate write transactions per ended turn per Stop hook. One `record_turn_reading(turn, ended, usage, answer)` would give both one rule and take the write lock once, and would close the speculative case of a slower, older read putting an older answer back. The two-call shape predates this branch; measure how often it writes nothing before reshaping. Separate Task.
- **`write_usage_in` writes `model` from the reading** even when the reading has none, where the base kept the old model. Speculative: a later Claude reading without a model would blank it.
- **With a live stream, `n1` has usage and no status** in real history (the Worker's one completion for `u1` covers it via `facts::covers`); the fixture shows `completed` only because it has no stream. Same as queued input today; no surface traced.

- **`Turns` has three wake constructors** (`wake`, `wake_continuation`, `wake_from`) and `start` builds a `Wake` by hand; one `wake(Wake)` would read the same. Cosmetic.

- **`is_user_input` vs `turnOrigin: "human"`** (concept review finding 4): two answers to "did a person type this". They disagree today (801 human rows start with `<`, slash commands among them); replacing the twelve-marker deny-list changes what `RequestSource::Person` means in logs and history. Would take a comparison over real rows and a decision on slash commands. Separate Task.
- **A notification turn's usage is its own history row** (`n1`, 120 tokens in the fixture) that no step input names. A per-step cost reading only the input's turn leaves it out; a per-Session total includes it. Not traced to a surface showing per-step cost.
- **Whether the Stop hook also fires before cut-off resumes and stop-hook check-ins** was not checked; pass 3's rule covers them either way.
- **Nothing detects a Claude release renaming `turnOrigin` or `toolEndsTurn`.** Symptom would be `interrupted` rows and peer messages merging into turns. A drift check would take a periodic scan; not needed for this Task.
