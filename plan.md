# Server errors say which words are ours

Task f2adba. Follow-up to d16c01 (PR #2423) and fb58a7 (PR #2455).

## Observed

- The wire `error` carries one `message: String`. `Error::new(code, "Session x not found")`, `Error::new(code, error.to_string())` and `outcome_unknown`'s `"{error:#}; inspect the affected work before retrying"` all land in it.
- Swift cannot tell them apart, so `ServerError.failure` renders every server message as `.machine` (selectable mono). The one exception is `outcome_unknown`, where Swift adds its own sentence (`ServerError.uncertainOutcome`) that duplicates the tail Rust already appended.
- Result on Desktop and iPhone: an upgrade instruction, "Session not found" and a SQLite error all look like raw output.
- Non-test construction sites of `engine::Error`: about 96 authored (literal or `format!` of ids), 13 that pass a raw error through `Error::new`, 20 that pass a variable. The fallbacks in `Error::refused`, `Error::written` and `launch_refusal` are always raw.
- Three sites rewrite `message` after the fact, wrapping a raw line in guidance: `launch_refusal`, `incompatible_on`, `unavailable_on` (`machine/client.rs`).
- About 13 authored lines contain Markdown backticks. PR #2455 removed those from Swift-authored strings and set the precedent: a command stays out of the sentence and travels as machine detail.
- `"cursor_expired"` is a token sent as `message`; Swift matches the string in two places.
- `command_answers.error` stores serialized `Error` JSON for a day and reads it with `deny_unknown_fields`.
- `REVISION == MIN_REVISION == 63`: there is no compatibility window to serve.

## What to build

An **indivisible change**, one PR: the Rust error type, the wire variant, the schema, fixtures and the Swift decoder change shape together under one revision bump.

Every server failure says which of its words were written for a person and which are bytes from SQLite, git, the OS or a peer. Swift shows what it is told: the sentence in Atkinson, the diagnostic beneath it in selectable mono. No client decides by code or by inspecting text.

### Data structure

One concept, same vocabulary as Swift's `FailureText`, in `loopflow-execution/src/engine/mod.rs`:

```rust
pub struct Error {
    pub code: ErrorCode,
    /// Written by Loopflow for a person. Plain text: no Markdown.
    pub sentence: Option<String>,
    /// Bytes Loopflow did not write, or a command to copy. Shown verbatim.
    pub machine: Option<String>,
    pub data: Option<serde_json::Value>,
}
```

At least one of `sentence` and `machine` is present; deserializing both null fails. `Display` joins them the way Swift's `FailureText.line` does (`sentence: machine`, or a space after terminal punctuation), so CLI stderr stays one line.

Wire `error` (revision 64), both keys required-nullable, `message` gone:

```json
{"type":"error","id":"run-1","code":"not_found",
 "sentence":"Checkout missing at /Users/you/src/payments. Choose Locate… in Repositories, or run this from the checkout.",
 "machine":"lf repo --relocate repo_30115cfb3a8ecb51494082029703a1fa",
 "data":{"reason":"checkout_missing","repository_id":"repo_…","machine_id":null},"revisions":null}
```

### Key functions

- `Error::new(code, sentence)` keeps its signature and now means authored. Most sites do not change.
- `Error::machine(code, diagnostic)` for raw bytes: the 13 raw sites, and the fallbacks in `refused`, `written` and `launch_refusal`.
- `Error::because(self, diagnostic) -> Self` attaches a diagnostic to a sentence. Mixed sites split: `"Cannot confirm creation on its origin Machine {id}: {error:#}"` becomes the sentence plus `because(format!("{error:#}"))`.
- `Error::outcome_unknown(error)`: sentence `"The request may have gone through. Inspect the affected work before retrying."`, machine `{error:#}`.
- The three rewriting sites stop editing strings. Each sets `sentence` to its guidance and leaves the earlier line in `machine` (if the earlier error had a sentence, its `Display` line becomes the machine text). `incompatible_on` puts repair commands in `machine`.
- The 20 variable sites are read one by one; authored explanations (`receipt.explanation`, refusal text) stay `new`.
- `ServerMessage::written_error` and the four places that rebuild `Error` from a wire message (`client.rs` ×2, `peers.rs`, `service.rs`) move both fields. A relayed peer error keeps the peer's split.
- `session_transcript.rs`: `cursor_expired` becomes `data: {"reason":"cursor_expired"}` with a real sentence.
- Sentences touched here lose their backticks; a command either reads bare inside the sentence or moves to `machine` when nothing rawer needs the slot.

Swift:

```swift
case error(id: String?, code: String, failure: FailureText, data: JSONValue, revisions: Revisions?)

public struct ServerError: StructuredError {
    public let code: ServerErrorCode?
    public let failure: FailureText   // stored, from the wire
    public let data: JSONValue
    public let revisions: Revisions?
}
```

- `ServerMessage(line:)` requires both keys, accepts null for either, and throws the existing "Update the client." refusal when both are null.
- `ServerProtocol.incompatible` is `.sentence(…)`.
- One-string readers of `.message` use `failure.line`: `CheckpointReply`, `LaunchRefusals`, `PendingChanges`, `MobileSubmissions` (the persisted refusal string), `MobileWorkCreation`, `TerminalLink`, `chatSteerRejection`.
- `CheckoutRefusal.message` becomes `failure`; `MissingCheckoutCallout` passes sentence and machine to `InlineCallout` separately.
- `cursorExpired` joins the other `data["reason"]` predicates and replaces both string comparisons.

### Storage

One migration (`uv run python scripts/new_migration.py drop_cached_error_answers`): `DELETE FROM command_answers WHERE error IS NOT NULL`. A cached refusal means nothing ran, so replaying the request is safe; `outcome_unknown` was never cached.

## Delete — do not maintain

- Swift `ServerError.message`, `ServerError.uncertainOutcome`, and the `mayHaveHappened` branch inside `failure`. `mayHaveHappened` itself survives; callers branch on it.
- Rust `Error.message` and every `refusal.message = format!(…)` rewrite.
- The `"; inspect the affected work before retrying"` suffix.
- String matching on `"cursor_expired"` in Swift and its test doubles.
- `FailureTextTests.uncertainWriteKeepsItsDiagnosticVerbatim`'s Swift-authored guidance assertion; the fixture test below replaces it.
- No dual-shape decoding and no `message` kept beside the new keys.

## Constraints

- Zero defaults on both sides: absent `sentence` or `machine` fails parsing; null is explicit.
- Raise `REVISION` and `MIN_REVISION` to 64 in `machine/wire.rs` and `ServerProtocol.swift` (or one above the base if main moved), then regenerate `tests/fixtures/dto/server_schema.json`.
- Rewrite the five fixtures in `rust/loopflow-execution/tests/fixtures/dto/server/` (`error`, `error_written`, `error_agent_selection`, `error_checkout_missing`, `not_found`) and `docs/server.md`'s prose about the refusal. Add one fixture with both fields set (`error_outcome_unknown.json`).
- `rust/loopflow/src/server/README.md` describes the two fields; add `release/unreleased/` only if a mixed fleet needs a step (see questions).
- Out of scope: other string-typed failure fields (`launch_error`, readiness `error`, `MachineStatus.error`). Same disease, separate Tasks.

## Demo

Desktop against a live server:

1. Run a Task whose repository checkout was moved. The callout reads the sentence in Atkinson with `lf repo --relocate …` beneath it in selectable mono.
2. Point Desktop at a server one revision apart. The upgrade instruction is prose, not mono.
3. Make the store unwritable and rename a Task. "The request may have gone through. Inspect the affected work before retrying." in prose; the SQLite text in mono.
4. `lf` CLI stderr for the same three still prints one line.

## How to verify

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib engine:: < /dev/null
env … cargo test -p loopflow-execution --lib machine::wire:: < /dev/null
env … cargo test -p loopflow --lib server::schema:: < /dev/null
env … cargo test -p loopflow --test integration dto_fixtures:: < /dev/null
swift test --disable-sandbox --package-path swift --filter 'ServerProtocolTests|FailureTextTests|DTOFixtureTests'
uv run python scripts/check_repo_rules.py && uv run python scripts/check_migrations.py
```

Expected, and what each breaks on:

- Rust: `Error::refused(&anyhow!("disk I/O error"), Unavailable)` has no sentence; `Error::new` has no machine; `outcome_unknown` has both; a JSON error with both null, or with either key absent, fails to deserialize.
- Rust wire test: each error fixture round-trips byte-for-byte.
- Swift: each error fixture decodes to the expected `FailureText` (`.sentence`, `.machine`, `.sentence(_, machine:)`); removing either key throws; both null throws.
- Schema fixture matches `lf server describe --json` and reports revision 64.

## Slices (riskiest first)

1. Rust `Error` shape, constructors, `Display`, serde invariant, unit tests. Compile errors enumerate every site that read or wrote `message`.
2. Classify the raw, mixed, variable and rewriting sites; update Rust assertions that read `.message` (about 40, mostly `contains` checks that move to `to_string()`).
3. Wire variant, revision 64, fixtures, schema, migration, README.
4. Swift decoder, `ServerError`, readers, test constructors (about 90 mechanical edits), fixture tests.
5. Screenshots, then the live demo.

Rough size: 500–700 changed lines, over half of them test call sites.

## Visual Intent

- **Chrome budget.** No chrome added or removed. Failures keep their existing `StateView` and `InlineCallout` slots.
- **Hierarchy.** In a failed pane the title leads, the sentence follows in `Typography.meta`, the diagnostic recedes beneath in `Typography.mono`. Server refusals that were all-mono now lead with prose; a failure with no sentence stays mono only.
- **Surfaces and themes.** Reuses `StateView`, `InlineCallout` and `FailureText.inlineText` unchanged. No new colour, tone or control.
- **Visual verification.** `uv run python scripts/loopflow-dev.py screenshots --catalog` and `screenshots`; inspect the failure callouts (missing checkout, routing unavailable, session transcript refusal) in Loopflow Dark, Loopflow Light and Terracotta. Add a catalog case for sentence-plus-machine from a server error if none exists. Simulator capture of the iPhone connection failure.

## Placement

Child of LOO-1270 in the flow Wave, as filed. No follow-up is filed by this design.
