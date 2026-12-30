# Assumptions (headless kickoff)

1. **What a headless turn (`lf -b steer`) into a never-started or unsaved conversation carries:**
   - **Chosen:** Original `session.request` (when `Some` and non-empty, never `PRIMARY_MESSAGE`) followed by the steer message (`format!("{request}\n\n{message}")`), and `message` alone when `session.request` is `None` (prepared primaries). Matches interactive `lf resume` and `lf session restart` (`create_thread`) and preserves context when a forked/restarted or inline-request conversation failed before saving.
   - **Passed over:** Always sending `message` alone and dropping `session.request` (would lose the original request or fork continuation log on a follow-up like `"try again"`).

2. **CLI surface:**
   - The brief named `lf -b session resume <id> --message <text>`, which was replaced since LOO-984 by `lf -b steer <id> <text>` (`rust/loopflow/src/lf/commands/session.rs:334` -> `run::resume`). The plan targets `lf -b steer` (same underlying `resolve_session_config` / `run_agent` / `conversation_log` path) without reviving the retired `session resume --message` flag.

3. **Where a stale selected thread is cleared (concept review):**
   - **Chosen:** At admission. The transaction that admits a launch writes `agent_sessions.provider_thread` to the saved thread it resumes or `NULL`, and a headless turn's new input row carries that thread forward. Exit only records a transcript that exists.
   - **Passed over:** Reconciling `agent_sessions.provider_thread` at exit (skipped when `lf` is killed; a managed Pi relaunch would then be refused by `Activate`), and a resolver that falls back from `session_inputs` to `agent_sessions` (keeps two columns answering one question).
   - Reversible: no schema or wire change either way.

4. Pass 1 treats a Codex input with a lost rollout as a fresh input. Only a bootstrap that never recorded a thread can reuse its captured prompt. Admission selects the current input's thread by primary key. The CLI manifest test compares the physical path because macOS resolves /var to /private/var.
5. Pass 3 uses session_launch_contract.rs for all CLI proofs because its Fixture already isolates all four providers and the Machine server.

- CI repair treats a Claude transcript at the assigned launch ID as saved even when a hook never selected it. Startup Git counts stop at the provider readiness marker.
