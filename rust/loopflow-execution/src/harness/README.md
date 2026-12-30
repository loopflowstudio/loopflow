# Harnesses

Traits and capabilities live in `rust/loopflow-harness` and `rust/loopflow-execution/src/harness/`.
Every user-facing harness requirement is tested across `HarnessKind::ALL` in `conformance_tests.rs` and `launch_matrix.rs`.

## Provider constraints (why code looks the way it does)

- **Claude:** transient retries owned by `lf`; headless `ClaudeDecoder` fails the turn with `unanswered_question` on `AskUserQuestion` (`tool_use`, streaming input, or `control_request`), though Claude Code 2.1.346 omits `AskUserQuestion` from headless `init.tools` without `--permission-prompt-tool stdio` (left off so headless runs do not expose plan-mode tools or require bidirectional `control_request` replies); native fixtures consume prompt stdin then read `/dev/tty` in held terminals.
- **Codex:** TUI talks directly to a private `codex app-server` (no `lf` relay in the byte path); hooks report beside it; `-c` overrides carry `lf` hooks/instructions across `/new` and `/fork`; Codex 0.166.0 rollout naming quirk requires polling/matching; headless `CodexDecoder` and `codex::Driver` fail the turn with `unanswered_question` and send `turn/interrupt` (never auto-accepting) on blocking `item/tool/requestUserInput`, async `agentMessage.questions`, and `mcpServer/elicitation/request`.
- **Antigravity:** sandbox does not reach `~/.lf` (`yolo: false` prompts on first `lf`); subagents run hooks with empty `lastUserInput`; `--add-dir` under `.lf/prompts/` avoids mutating `~/.gemini`; headless `agy 1.6.6` stream-json emits `step_type: "unknown"` with no tool name or input for `ask_question` (excluded from `unanswered_question` parity).
- **OpenCode:** stateless between requests (plugin re-sends steers); `opencode run --auto` swallows interactive questions (`lf` fails the turn with `unanswered_question`); `session.synthetic` reaches the model as a user message (`StepDisplay::None` on OpenCode 2.0.32); `lf` never starts an OpenCode server; retries handled by OpenCode (`classify_failure` → `None`).
- **Pi:** session files use independent entry IDs (joined by timestamp) and `get_state` reports `sessionFile` before it exists on disk; `set_auto_retry` mutates `~/.pi/agent/settings.json`, so `lf` leaves Pi's internal retries alone and classifies structured RPC/stderr failures (`pi_decode::classify`) for both refusals and transient retries.
