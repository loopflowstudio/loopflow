---
requires: a reported failure or unexpected behavior that needs restoring and fixing
produces: working behavior, the underlying cause fixed, and an incident note in the scratch directory
action_style: procedural
---
Get the broken thing working again, then find and fix the underlying cause.

When people are actively blocked, restore first and fix the root cause in the same pass; otherwise go straight to reproducing and fixing the cause.

1. **Capture what broke:** read logs, stack traces, and state, and save the original failure and any at-risk data before changing anything.
2. **Restore if actively blocked:** apply the smallest safe rollback, config fix, or workaround and verify the reporter's workflow works again.
3. **Reproduce & isolate:** get a failing command or trace (work from the original observation and say so if reproducing risks data/service). Test leading explanations with the smallest check that separates them and drop what results contradict.
4. **Fix the cause & remove any workaround:** make a targeted fix with a regression test that fails without it, then rerun both the failing check and the real workflow end to end.
5. **Write/update `.lf/scratch/incident.md`** (for later `5whys` / `launch-plan`): what failed, who it affected, before/after command outputs, any workaround and whether it's replaced, the root cause, the fix, and remaining risks.

Report what works now, the cause, the change, and the incident note path — or if blocked, the exact failed check, what you ruled out, and what's needed next.
