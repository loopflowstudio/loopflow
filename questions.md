# Assumptions (headless)

1. **Strip/ignore the poisoned daemon's `LF_AGENT_CALLER`; no warning.** The brief offered "detect and warn via `hook.sh` / `lf __context-block` (or strip/ignore mismatched caller)". Kickoff planned both; concept review dropped the warning before it was built. The only conversations that would see it are `lf`-launched `--server` ones, which the override already repairs in full; its reader is the model, which cannot run `agy server stop` outside its own Session; and that advice stops the shared daemon under every open TUI. Reversible: the hook-side detection can be added later without touching the override.
2. **Record the wake failure; do not restart an inactive daemon during wake.** Not because `agy server stop` is an opt-out (`docs/sessions.md` says it is not), but because nobody has observed whether an open `agy --server` TUI reattaches to a restarted daemon. See plan `## Deferred findings` f1.
3. **Clear the shared launch markers after a live registry match.** A missing launch file otherwise leaves the journal free to attribute the command to the daemon’s `LF_CALLER_SESSION`. Keep `LF_HOME` for Machine selection. Unmatched conversations keep their own environment.

# Open, needs a person at a terminal

- What does an open `agy --server` TUI do when the daemon is stopped and started again — reattach, error, or sit on a dead connection? Decides f1.
