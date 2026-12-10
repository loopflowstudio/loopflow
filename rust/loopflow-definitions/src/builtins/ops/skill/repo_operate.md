---
description: Clear your obsolete work state, report activity, and keep your started Tasks moving across the repository.
---
Clear your obsolete work state, keep your started Tasks moving, and report repository activity.

A Task is yours when its owner matches `lf config user` or names no person; leave other people's Tasks alone and list unowned backlog. Work existing Tasks only — report gaps without filing new Tasks or changing plans.

## Clear obsolete state

Read `lf work list --json`, `lf session ls --json`, and `lf worktree ls --json`; leave paused Tasks and their branches/checkouts untouched. Check:
- Your open PRs (`gh pr list --author @me --state open --json number,title,headRefName,url,isDraft,mergeStateStatus,updatedAt`)
- Worktrees (`lf worktree prune --dry-run` — inactive is not abandoned; check dirty files, unpushed commits, linked Tasks, and live Sessions)
- Merged branches with post-merge commits, or stale remote-only branches (>60 days, no worktree/PR)

Clean only what is unambiguously yours (when unsure, leave it):
- **Ship:** run delivery in the Task checkout.
- **Abandon:** `lf work abandon <issue>` (or `gh pr close <branch>` + `lf worktree rm <branch>` for taskless branches).
- **Prune:** `lf worktree rm <branch>` or `lf worktree prune` after checking dry-run.

Never discard dirty files, unpushed commits, or live work; never use raw `git branch -D`, manual worktree removal, or SQLite edits. Reread state afterwards and report actual changes.

## Keep work moving & report

Operate named areas with started work. Read their addresses with `lf work list --named --json` and use `lf --work <area> wave-operate '<direction>'`. Operate standalone work with `lf task-operate <issue>`, following the Graph and `auto` rules in `LOOPFLOW.md`. Interrupt misdirected Tasks with `lf work interrupt <issue>`.

Lead with what needs a person's eye, then what's moving, stuck, owned by others, finished, and backlog — linking every Task and PR plainly.

## Machine & Session checks

- **Sessions:** `lf session ls --available --json`; open via `lf resume <session-id> --prepare --json` (`open_argv`).
- **Execution:** verify stuck work with `lf session ls --json` and `lf run ls --json`; inspect strays with `lf machine doctor` (never kill an unaccounted PID).
- **Machines & logins:** choose the default Tasks Machine with `lf --work <area> config set machine.tasks <machine>` or `lf --cwd <repo> config set machine.tasks <machine>` (never committed); operate remote Tasks with `lf --machine <machine-id> <command>`; verify auth via `lf machine auth ls [<machine>] --json` before proposing `lf machine auth login <provider> [<machine>]` (never print credentials).
