Add a new wire DTO `SessionDiagnostic` in `rust/loopflow-model/src/chat/types.rs` and re-export it from `rust/loopflow-model/src/lib.rs` for `lf session inspect --json`.

Fields:
- `session_id: LfSessionId`
- `status: ConversationStatus`
- `turn_count: u64`
- `provider: Option<String>`
- `last_error: Option<String>`
- `usage: Option<TurnUsage>`

Also add a canonical JSON fixture at `tests/fixtures/dto/session_diagnostic.json` and focused unit tests in `rust/loopflow-model`. Run focused checks and do not commit.
