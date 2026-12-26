# LOO-1087 open questions

1. **Is deletion the outcome wanted, or is the Task simply already delivered?**
   The `"Done"` label became `"Finished"` in #2025 and no screen prints either on a Task
   row. Assumed: finish the job by deleting the unreachable program vocabulary, since
   `"Finished"` collides with the Run sentence `Finished; complete the Task`. The
   alternative is to complete LOO-1087 with no diff.

2. **"Waiting in terminal" banner sentence.** Today: `Blocked · Question · <msg>`.
   Assumed: drop the leading `Blocked ·` (the title already says it), which lets
   `ProgramStatusState.label` go entirely. Keeping it costs one literal `"Blocked"` in
   `ProgramStatusReport.ask`.

3. **`WorkTone.running` / `.done`.** Assumed deletable once `workTone` goes (no other
   production reader found). If a planned surface wants them (Graph nodes, plan chips
   named in the type's doc comment), keep the cases and delete only the program mapping.

4. **`SelectionState::{Available, Busy}` in Rust** — left alone here. Worth its own Task
   under LOO-1149 if nothing selects by the Session axis any more.
