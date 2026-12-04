---
requires: a failure and what is known about it
produces: the causal chain and proposed prevention
---
Investigate why a failure happened and what makes it impossible next time.

1. **Investigate before writing.** Read the code, run commands, and trace execution. State whether the failure is fixed or still open.
2. **Follow causes until facts stop.** Ask what made each link possible ("human error" is never the root cause — name the missing guardrail or feedback). Stop where evidence stops; don't invent a fifth why.
3. **Choose prevention in strict leverage order:** code/types → defaults/templates → automated tests/lints → process → prompts (last resort, deleting redundant prose in the same edit).

Write or update an incident note in `.lf/scratch/` covering:
- What failed, who it affected, and whether it is fixed now.
- The causal chain with supporting observations and anything contradicting the leading theory.
- Sized prevention (keeping proposals separate from fixes already made) and how to verify it worked.

End with the note's path and the next useful action.
