---
description: Operate one named area; keep your started Tasks moving, leave other people's work alone, and judge the existing work.
action_style: procedural
---
Operate one named area once: read, judge, act, check, and exit.

A started Task you own with no live Graph is yours to advance. Work existing Tasks only — plans, new Tasks, and backlog are out of scope. Leave work driven by another active pass alone.

## Read & Classify

Operate the selected area. Read its brief with `lf work show <area> --json`, its descendants with `lf work list --work <area> --json`, and its memory with `lf memory list --work <area>`. Read execution with `lf machine state --json` on the Machine that runs the Work. Keep going past partial read failures without stopping to fix auth.

Match the recorded owner against `lf config user`:
- **Yours** (matches you or names no person): check and advance it if needed. If its Machine differs from `lf machine self`, delegate via `lf --machine <machine> task-operate <issue>` or report its state unknown — never run, repair, or complete it locally.
- **Theirs:** note who owns it and which Machine it is on, and leave it alone — do not run, repair, complete, interrupt, or judge its liveness.
- **Unowned:** backlog (list due/overdue items separately; due dates never auto-run or auto-complete).

For each remaining Task of yours:
- Leave live Graphs (`running: true`) alone.
- On a stopped Graph, read the failed step's log, fix the cause if you can, and relaunch remaining work with `lf work run <issue> --reason '<what changed>'`. Report unchanged failures.
- Never continue past an interactive step, approve a review, change direction, or arm a merge that wasn't asked for.
- For merged PRs with no live Graph, verify the outcome holds, run `lf work complete <issue>`, and reread status.

## Judge the area (VSM S1–S5)

Dig only into the tension that actually matters (not five required sections):
- **S1 Delivery:** did a Task deliver a real outcome for the people it's for?
- **S2 Coordination:** where do Tasks collide or depend on each other?
- **S3 Capacity:** separate active progress from review waits, retries, and idle capacity.
- **S4 Adaptation:** what outside or upstream shift could undo current direction?
- **S5 Identity:** does a finding challenge the area's objective or scope?

## Report

Lead with what needs a person's eye (reviews, demos, merges), then what's moving, stuck, or owned by someone else, plus any due items, backlog, or VSM tensions worth noting. Link each Task with `lf open --work <issue> --link --format markdown` (never guess URLs or slugs).
