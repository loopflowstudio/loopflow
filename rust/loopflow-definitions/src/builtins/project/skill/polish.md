---
requires: none
produces: .lf/scratch/polish-priorities.md and unstarted Tasks for the top priorities
---
Survey the rough edges of the area you are given. What would make it feel more finished?

Read `.lf/scratch/` first. Your area is whatever the request names (or the Wave's owned area, or the whole repo). If asked about recent work, widen from its PRs to the cohesive whole and open by naming the area you took.

## Survey

1. Read the README and user-facing docs for stale claims or missing explanations.
2. Run the real commands and flows to catch confusing help text, unhelpful errors, and awkward paths.
3. Scan for naming drift (one concept wearing different names) and structural inconsistencies.
4. Write `.lf/scratch/polish-priorities.md` ordered by impact: area chosen, each priority with exact quotes/commands, what someone runs into, effort, and why it should go next, plus brief lower-priority notes. Concrete examples make it actionable ("`cmd foo` with no args prints `Error: None`", not "error messages are bad").
5. File top priorities as unstarted Tasks via `lf help capture-tasks`, grouping rough edges that share a cause into one noticeable outcome (never a Task per typo). Lower-priority notes stay in the file.
