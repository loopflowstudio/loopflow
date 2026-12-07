# Questions for a person (concept review, 2026-12-07)

1. **After a crash or reboot, what brings a held agent back?** The Task brief asks that a validated OSC 7577 hint be persisted on the held Session and used to restore it. The review found that no installed agent CLI reports yet, that the server already restarts a down conversation through its harness with the recorded thread, and that a reported argv launched directly drops Loopflow's hooks, context and steers and lets an agent's tool call pick its own next launch flags.
   - **1a (recommended, taken for now):** the harness launch stays the only path; this Task ships the emit half.
   - **1b:** use a reported command only when Loopflow has no thread for the Session. That conversation runs without hooks until its next launch.
   - **1c:** the plan as first written: a valid report wins over the harness launch. Needs an answer to the launch-flag problem first.
   - Consume work does not start until this is answered. Choosing 1b or 1c adds a migration and persisted pty-derived commands, which are slow to take back.

2. **Should a Desktop or Task shell come back with the program that was running in it?** That is where Loopflow is a terminal in the spec's sense, and it changes the promise in `desktop/shells.rs` ("Its commands will not be replayed").
   - **2a (taken for now):** no; shells set no `OSC7577_TOKEN`.
   - **2b:** yes, as its own Task.

# Reversible assumptions

1. **Emitted resume command:** `["lf", "session", "attach", "<session_id>"]`, no `cwd` key.
   - *Passed over:* `lf resume <id>` (alias of the same command), `--terminal <tid>` (fails after reboot), `cwd` (would block restore when a completed Task's worktree is retired, per spec rev 0.5).
2. **Remote views stay silent.** The explicit Machine spelling goes through the Task/Session move before preparing the view.
3. **Emit and consume are separable.** The shared codec and the emit half ship without any holder, server or schema change.
4. **Malformed pane tokens suppress reporting.** Use the rev 0.6 token format (22–64 ASCII letters, digits, underscores or hyphens). Provider and SSH environment scrubbing applies independently of whether a token is usable for reporting.
5. **Write to the original stdout descriptor.** The viewer and the native launcher redirect stdout to diagnostics while a pane is active. Keep a close-on-exec duplicate of the TTY so the report and clear reach the same pane.

# Superseded by question 1

- Persisting `resume_hint` on `agent_sessions`, and trusting custom CLIs by launched-executable basename, were kickoff assumptions for the consume half. Neither is built until question 1 is answered; the corrected starting points are under "Consumer side" in `plan.md`.
