# Reversible assumptions (headless kickoff)

1. **Emitted resume command:** Emits `["lf", "session", "attach", "<session_id>"]` (and `["lf", "--machine", "<machine_id>", "session", "attach", "<session_id>"]` for remote Sessions) without a `cwd` key.
   - *Passed over:* Emitting `lf resume <id>` (alias of `lf session attach <id>`), emitting `--terminal <tid>` (fails after reboot), or emitting `cwd` (would block restore when a completed Task's worktree is retired, per spec rev 0.5).
2. **Persistence on `agent_sessions`:** Adds an internal `resume_hint` JSON column on `agent_sessions` (tightening `loopflow.db` to `0o600` on write and checking owner/permissions on read), kept out of `lf --json` DTOs and Swift mirrors.
   - *Passed over:* A separate per-session file under `~/.lf/resume/` (splits Session truth across two stores and risks drift on Session close/delete).
3. **Custom CLI trust without a new config key:** Trusts built-in harnesses matching the Session's provider, `lf`, and any non-denied executable matching the held terminal's own launched executable basename.
   - *Passed over:* Adding a new `lf.config.yaml` allowlist key (adds settings catalog/schema surface before real multi-program demand exists; easy to layer on later if needed).
4. **Desktop shells:** All held PTYs (work sessions and Desktop shells) mint per-PTY `OSC7577_TOKEN`, while only held Sessions (`agent_sessions`) persist and auto-restore `resume_hint`.
   - *Passed over:* Auto-replaying arbitrary programs in Desktop shells (conflicts with Desktop shells' explicit non-replay contract in `desktop/shells.rs`).
