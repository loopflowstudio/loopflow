# Assumptions (headless kickoff)

1. **What a headless turn (`lf -b steer`) into a never-started or unsaved conversation carries:**
   - **Chosen:** Original `session.request` (when `Some` and non-empty, never `PRIMARY_MESSAGE`) followed by the steer message (`format!("{request}\n\n{message}")`), and `message` alone when `session.request` is `None` (prepared primaries). Matches interactive `lf resume` and `lf session restart` (`create_thread`) and preserves context when a forked/restarted or inline-request conversation failed before saving.
   - **Passed over:** Always sending `message` alone and dropping `session.request` (would lose the original request or fork continuation log on a follow-up like `"try again"`).

2. **CLI surface:**
   - The brief named `lf -b session resume <id> --message <text>`, which was replaced since LOO-984 by `lf -b steer <id> <text>` (`rust/loopflow/src/lf/commands/session.rs:334` -> `run::resume`). The plan targets `lf -b steer` (same underlying `resolve_session_config` / `run_agent` / `conversation_log` path) without reviving the retired `session resume --message` flag.
