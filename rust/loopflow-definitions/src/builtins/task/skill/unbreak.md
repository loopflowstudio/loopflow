---
requires: a reported failure or unexpected behavior that needs restoring and fixing
produces: working behavior, the underlying cause fixed, and an incident note in the scratch directory
action_style: procedural
---
Get the broken thing working again, then find and fix the underlying cause.

When someone is actively blocked, restoring comes first and root-cause fixing
follows immediately in the same pass. When nobody is blocked right now, go
straight to reproducing and fixing the cause.

1. **Establish what failed, for whom, and what working looks like.** Read the
   reported environment, logs, stack traces, and current state. Save the
   original observation and any data at risk before changing anything.
2. **Restore first if people are actively blocked.** Make the smallest safe
   change (workaround, rollback, or config fix) that gets the workflow back up,
   and confirm it works the way the reporter uses it.
3. **Reproduce and isolate the underlying cause.** Get a failing command or
   concrete trace and keep its output; when reproducing would risk data or
   service, work from the original observation and say so. Name the leading
   explanations and what each predicts, run the smallest check that separates
   them, and drop explanations the results contradict.
4. **Fix the cause and replace any workaround.** Keep the fix targeted, add a
   diagnostic or regression test that fails without it, and rerun both the
   failing check and the real workflow to confirm it works end to end. A green
   unit test alone doesn't prove the workflow recovered.

Write or update an incident note in the scratch directory (e.g. `.lf/scratch/incident.md`)
so later steps (`5whys`, `launch-plan`) can continue without rediscovering what
happened:

- What failed, who was affected, and the original observations and command
  outputs (before and after).
- Any temporary workaround applied and whether it has been replaced.
- The root cause, the fix made, and what is still unresolved or risky
  underneath.

Report what works now, the cause, the change, and the path to the scratch note.
If recovery or diagnosis is still blocked, name the exact failed check, what
you ruled out, and what is needed next.
