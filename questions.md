# Kickoff Assumptions (`1c4035`)

Reversible choices made in headless kickoff; revisit only if requirements change:

1. **Read-only subscription mechanism (`codex-cli 0.174.0`):** `codex app-server` has no separate read-only `thread/observe` method; live notifications require `thread/resume`. We guard it with `thread/loaded/list` (so we never load an unloaded thread), pass only `{"threadId", "excludeTurns": true}` (zero overrides), and strictly ignore every incoming `ServerRequest`. Empirically verified on `0.174.0` that killing the tap mid-approval or mid-generation leaves the TUI turn undisturbed.
2. **Interactive-only attachment:** Attach the live tap only when `session.interactive == true` and `process::attachment::session_connection` reports a Live AgentProcess. Headless Codex Graph steps (`interactive == false`) continue using canonical rollout flushes + turn facts (`in_flight: null`) rather than opening a second connection beside `Driver`.
3. **Wire placement alongside `9487f4`:** Pass 1 and Pass 2 stay inside `rust/loopflow-execution/src/harness/` and `observe.rs`; Pass 3 syncs onto `origin/main` first so `in_flight` lands on `9487f4`'s nested `conversation` object (or top-level `SessionTranscriptPage` if `9487f4` has not landed yet).
4. **Preview truncation:** Cap `in_flight` at 8 items, 4 KiB per item (head for prose/thought matching canonical `TranscriptText`, tail for streaming command/tool output so live output keeps moving), and 16 KiB total serialized, clamped inside `PAGE_BYTES` (256 KiB).
5. **No `thread/unsubscribe` on tap teardown:** Closing the tap's Unix WebSocket without sending `thread/unsubscribe` keeps the tap strictly read-only after `thread/resume` and was verified in probes to leave the primary client's loaded thread completely intact.

# Open after plan-stage concept review

6. **Silent subscriber in place of a read-only observer (challenged constraint).** The design says to subscribe "only if the installed protocol supports a read-only observer"; 0.174.0 has none, and assumption 1 substitutes a `thread/resume` subscriber that never answers. The schema documents the rejoin but not what an unanswered `ServerRequest` means, and the real-Codex proof is opt-in, so a Codex upgrade that changed approval routing would reach a live TUI before a test noticed. Options: (a) ship as planned; (b) attach only up to the Codex version the kill-tap proof last ran against, one constant to bump; (c) wait for a real observer. Review recommends (b). The plan still follows (a) until someone answers.
7. **Outcome against fence.** The brief asks for Desktop and iPhone Chat to show live movement and forbids edits to `swift/Loopflow/Views/Chat/`. The plan now ends this Task at the wire and CLI, with Chat drawing as a stacked follow-up after `c6ce1b`. Alternative: lift the fence once `c6ce1b` merges and draw it here.

