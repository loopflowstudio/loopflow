# Assumptions (headless)

1. **Strip/ignore the poisoned daemon's `LF_AGENT_CALLER`; no warning.** The brief offered "detect and warn via `hook.sh` / `lf __context-block` (or strip/ignore mismatched caller)". Kickoff planned both; concept review dropped the warning before it was built. The only conversations that would see it are `lf`-launched `--server` ones, which the override already repairs in full; its reader is the model, which cannot run `agy server stop` outside its own Session; and that advice stops the shared daemon under every open TUI. Reversible: the hook-side detection can be added later without touching the override.
2. **Record the wake failure; do not restart an inactive daemon during wake.** Not because `agy server stop` is an opt-out (`docs/sessions.md` says it is not), but because nobody has observed whether an open `agy --server` TUI reattaches to a restarted daemon. See plan `## Deferred findings` f1.
3. **Clear the shared launch markers after a live registry match.** A missing launch file otherwise leaves the journal free to attribute the command to the daemon’s `LF_CALLER_SESSION`. Keep `LF_HOME` for Machine selection. Unmatched conversations keep their own environment.

# Open, needs a person at a terminal

- What does an open `agy --server` TUI do when the daemon is stopped and started again — reattach, error, or sit on a dead connection? Decides f1.

# QA run (headless)

Acceptance commands from the plan: 4 `harness::antigravity::tests::` (fixture `Recording` → "capture does not belong to a recorded Session"), `wake::tests::antigravity_server_wakes_a_yielded_turn…` (same error) and `antigravity_server_keeps_the_chat_open_after_a_typed_initial_prompt` (`--add-dir` vs `--server` under parallel load; passes alone) fail. All three reproduce identically with `rust/` and `docs/` checked out from `main`, so they predate this branch. The branch's own new tests (`server_hooks_and_tools_recover_only_the_live_launch`, `antigravity_server_wakes_a_direct_work_session_after_opening_steers`, `antigravity_chat_wake` server variant) pass. Not driven against a real `agy` daemon (needs a person at a terminal; see Open above).
