---
requires: none
produces: a sourced answer, or a research note in the scratch directory, for the question asked
---
Map the territory. Understand what exists before deciding what to change.

Answer at the depth asked — a narrow question gets a direct sourced answer, not an architecture survey. Read `.lf/scratch/` first so you don't re-derive it; don't implement or volunteer unasked critique.

Follow only the paths the question needs (entry points, core data structures, data flow, dependencies, conventions/exceptions, test coverage):
- Separate what you observed (code path, trace, experiment) from what you infer; resemblance isn't proof.
- When doubt would change the answer, keep two explanations alive and run the smallest safe check that separates them.
- Test your model against sources that contradict it — a contradiction means the model is wrong, not that one claim needs a patch.
- For parallel research, give each subagent a distinct angle and ask for findings and exact gaps without sharing your favored answer first.

Answer directly in conversation when that's enough. For longer work, write or update a self-contained note in `.lf/scratch/` (sources attached to claims, tensions, gaps, open questions — don't force a recommendation). When someone is reviewing a longer answer, present it as a single light/dark HTML page in `.lf/scratch/` (answer first, diagram, sourced claims, what breaks the model, open questions) and report its path. Headless, give the findings, artifact links, proposed next action and numbered questions in the final answer and any loop verdict summary.
