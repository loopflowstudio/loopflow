# Harnesses

Traits and capabilities live in `rust/loopflow-harness` and `rust/loopflow-execution/src/harness/`.
Every user-facing harness requirement is tested across `HarnessKind::ALL` in `conformance_tests.rs` and `launch_matrix.rs`.

## Provider constraints (why code looks the way it does)

- **Claude:** transient retries owned by `lf`; native fixtures consume prompt stdin then read `/dev/tty` in held terminals.
  Headless `AskUserQuestion` fails the turn with `unanswered_question` on a tool block, streamed input, or a control request.
  Claude Code 2.1.346 only offers it with `--permission-prompt-tool stdio`, which would also enable plan-mode tools and require control replies.
- **Codex:** TUI talks directly to a private `codex app-server` (no `lf` relay in the byte path); hooks report beside it; `-c` overrides carry `lf` hooks/instructions across `/new` and `/fork`; Codex 0.166.0 rollout naming quirk requires polling/matching.
  Headless `item/tool/requestUserInput`, async `agentMessage.questions`, and `mcpServer/elicitation/request` trigger `turn/interrupt`.
  The turn keeps `unanswered_question` even if Codex reports success or disconnects.
- **Antigravity:** sandbox does not reach `~/.lf` (`yolo: false` prompts on first `lf`); subagents run hooks with empty `lastUserInput`; `--add-dir` under `.lf/prompts/` avoids mutating `~/.gemini`; headless `agy 1.6.6` stream-json emits `step_type: "unknown"` with no tool name or input for `ask_question` (excluded from `unanswered_question` parity).
- **OpenCode:** stateless between requests (plugin re-sends steers); `opencode run --auto` swallows interactive questions (`lf` fails the turn with `unanswered_question`); `session.synthetic` reaches the model as a user message (`StepDisplay::None` on OpenCode 2.0.32); `lf` never starts an OpenCode server; retries handled by OpenCode (`classify_failure` → `None`).
- **Pi:** session files use independent entry IDs (joined by timestamp) and `get_state` reports `sessionFile` before it exists on disk; `set_auto_retry` mutates `~/.pi/agent/settings.json`, so `lf` leaves Pi's internal retries alone and classifies structured RPC/stderr failures (`pi_decode::classify`) for both refusals and transient retries.
