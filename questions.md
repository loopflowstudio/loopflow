# Open questions — 285706

Assumptions taken headless; each is reversible before merge.

1. **Only a running agent is shown.** A Stopped or failed row whose process is
   gone shows no agent. Alternative: keep the last harness and model on Stopped
   rows ("which agent failed"). That needs a second, weaker fact (recorded, not
   live) and wording that does not read as running. Assumed: not now.
2. **Model shows as its recorded id** (`claude-fable-5-2`, `gpt-5.2-codex`),
   not the catalog label, because labels need a harness probe per Machine.
   Assumed acceptable; a cached label source would change `WorkAgent.label`
   only.
3. **Harness default with no recorded model shows the harness alone**
   (`Claude`). Unverified: whether every harness records a model id when the
   person never chose one. Implementation should check real rows in
   `agent_sessions` before settling fixture text.
4. **Unverified:** that a live in-process model switch (`SwitchedLive`) rewrites
   `agent_sessions.model`. `record_session_agent` covers restarts and retries;
   if the live path skips it, the row would lag until the next start. Check in
   slice 1 and fix at the write, not in the read.
5. **Unverified:** that headless Run-step Sessions always set
   `run_steps.session_id` before the agent is Live. If there is a gap the pick
   briefly falls to the primary Session or `null`, which is honest but may
   flicker.
6. **Tight rows:** assumed the sentence truncates before the agent fact drops,
   and the Machine name outlives both. Judge from the 400 pt screenshot.
7. **Version skew:** an older peer Machine's reading fails to decode until
   upgraded. Assumed fine under "Machines move together"; no
   `release/unreleased/` note planned since no upgrade step exists beyond
   updating `lf`.
