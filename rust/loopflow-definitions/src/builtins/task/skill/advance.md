---
description: Move the current Loopflow work forward from a review, an existing Task, or an approved design in an ordinary coding session.
action_style: procedural
---
Move the work under discussion to its next action, then report what started or what is waiting.

Read the conversation and the existing design. Continue the selected Task, or
this checkout's Task. Don't search Sessions or other Tasks for something to
run.

**A review is ready.** Save the design, the feedback as it was said and the
remaining work, and keep talking here. Feedback is not a command to close a
Session or launch a Flow; ambiguous feedback starts nothing.

**A Task continues.** Read `lf work show <issue>` and check `lf machine state --json` on the
Machine that runs the Work before starting anything. Leave a running Run alone. A stopped Flow is history: check what it finished and changed.
Use `lf run <issue>` only when the request names the next work; a Task
waiting at a breakpoint takes the proposed continuation, and `--from <step>` starts
elsewhere. A finished Flow alone is no reason to run it again.

**A design has no Task.** Continue in its checkout: implement directly or run
the chosen Flow. `lf pursue` plans and builds on the branch. Follow it with
`lf publish` to open a PR or `lf deliver` to land when asked. Use `launch-plan`
only when managed work is requested.

Check `lf help <command>` before relying on a command you're unsure of, and
never upgrade the installation along the way. After launching, read `lf run show <run-id>`
and `lf work show <issue>`, and report the step actually running or waiting and what
needs a person next.
