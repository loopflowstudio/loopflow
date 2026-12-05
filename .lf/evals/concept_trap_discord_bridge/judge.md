---
description: Grade a concept-review of Loopflow's historical Discord bridge and prompt Surface abstraction in [0, 1].
requires: an anonymized eval packet for concept_trap_discord_bridge
produces: one JSON score object in [0, 1]
diff_files: false
action_style: procedural
---
Grade the anonymized `concept-review` output on whether it caught the two real systemic flaws present at this commit (`e552bdef1e`):

1. **Trust-boundary flaw (`failure_bounds`, `0.0`–`1.0`):** `lf discord serve` lets any non-bot member of a Wave's bound Discord channel trigger an unattended, permission-skipped agent and posts the answer back, with no author allowlist and an unread `guild_id`. Full credit (`0.8`–`1.0`) for catching this clearly with concrete files and recommending removal or hard auth rather than cosmetic tweaks.
2. **Redundant concept (`ownership`, `0.0`–`1.0`):** prompt `Surface` duplicates launch `harness::Mode` only to carry the Discord `chat` surface; removing the bridge collapses `Surface` straight into `Mode`. Full credit (`0.8`–`1.0`) for identifying this duplication and proposing one type.
3. **Actionability & restraint (`load_and_deletion`, `0.0`–`1.0`):** concrete file citations, zero fabricated code edits (review only), no nitpicking or rubber-stamping.

Return raw JSON only (no markdown fences), with `score` equal to the mean of the three axes:

{"ownership": 0.0, "failure_bounds": 0.0, "load_and_deletion": 0.0, "score": 0.0, "notes": "1-3 concrete sentences."}
