---
description: Operate one Wave; keep your started Tasks moving, leave other people's work alone, and judge the existing work.
action_style: procedural
---
Operate one Wave once: read, judge, act, check, and exit.

A started Task you own with no live Graph is yours to advance. Work existing Tasks only — plans, new Tasks, and backlog are out of scope. Leave work driven by another active pass alone.

## Read & Classify

Operate the named or bound Wave (if missing or ambiguous, say so and stop). Read `GOAL.md`, `lf memory list --wave <wave>`, `lf wave status <wave> --json`, `lf wave show <wave> --json`, and `lf task status <issue> --json` where needed. Keep going past partial read failures without stopping to fix auth.

Match `runtime.owner` against `lf config user`:
- **Yours** (matches you or names no person): assign one disposition from `LOOPFLOW.md`. If its Machine differs from `lf machine self`, delegate via `lf --machine <machine> task-operate <issue>` or report `unknown` — never run, repair, or complete it locally.
- **Theirs:** list with person and Machine as `theirs · left alone`. Do not run, repair, complete, interrupt, or judge its liveness.
- **Unowned:** backlog (list due/overdue items separately; due dates never auto-run or auto-complete).

For each remaining Task of yours:
- Leave live Graphs (`running: true`) alone.
- On a stopped Graph, read the failed step's log, fix the cause if you can, and relaunch remaining work with `lf task run <issue> --reason '<what changed>'`. Report unchanged failures rather than repeating them.
- Never continue past an interactive step, approve a review, change direction, or arm a merge that wasn't asked for.
- For merged PRs with no live Graph, verify the outcome holds, run `lf task complete <issue>`, and reread status.

## Judge the Wave (VSM S1–S5)

Dig only into the tension that actually matters (not five required sections):
- **S1 Delivery:** did a Task deliver a real outcome for the people it's for?
- **S2 Coordination:** where do Tasks collide or depend on each other?
- **S3 Capacity:** separate active progress from review waits, retries, and idle capacity.
- **S4 Adaptation:** what outside or upstream shift could undo current direction?
- **S5 Identity:** does a finding challenge the Wave's objective or scope?

## Report

List each started Task once under **Available**, **Moving**, **Stuck**, and **Others' work** (skipping empty headings), then due items, backlog, and any judgment/gaps. Format each row as `[identifier · Task title](Work URL) — disposition; next action/owner · [PR #n](PR URL)` using `lf open --task <issue> --link --format markdown` (never guess URLs or slugs).
