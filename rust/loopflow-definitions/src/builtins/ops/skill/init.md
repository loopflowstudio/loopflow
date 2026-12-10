---
produces: a working Loopflow path and one next command
---
Set up the part of Loopflow that is wanted here, check it works, and hand back one next command.

The launcher, Skills, Graphs, worktrees, and PR tools need no saved Work or tracker. Set up only what the request needs (default: make a plain agent launch work). Ask one question at a time, only when the answer changes setup. Headless, make only repo-scoped reversible edits; report the command for logins, personal config, Machines, or external services.

Never show credential values or read tokens from dotfiles or the environment; `lf machine auth login <provider>` runs each provider's own sign-in.

## 1. Inspect (read-only)

No `.lf/config.yaml` doesn't mean uninitialized; defaults need none. Missing optional tools are facts, not failures.

```bash
git rev-parse --show-toplevel
lf --version
lf machine auth ls --json
lf machine id --json
lf work list --named --json
command -v claude codex opencode pi agy
```

Summarize what's present (repo, Machine, installed agents, connected accounts, Work/planning). For plain launcher, Skills, Graphs, worktrees, or PRs, check the needed accounts, offer one next command (`lf : "fix the failing test"` or `lf pursue`), and stop — don't run a coding job as a test.

## 2. Name and agent

- **Name:** check `lf config user`. If missing and someone is here, ask and save `user.name` in `~/.lf/config.yaml` (never infer from git/accounts, never put in repo config).
- **Agent:** need one of Claude Code, Codex, OpenCode, Pi, or Antigravity (`agy`). With none, stop with install commands (don't run a package manager). Keep a valid existing `agent`; with one installed, use it; with several and no preference, ask, then `lf set --global default_agent <harness>`. Set `agent` in `.lf/config.yaml` only for a chosen team policy, without unneeded exclusions, permission bypasses, or model pins.

## 3. Connect & wire the path

Offer only missing accounts (`lf machine auth login github`, `linear`, `claude`, or `codex`); a connection counts only after its flow completes.

- **Existing area:** read its brief with `lf work show <area> --json` and links with `lf work link ls <area> --json`. Link a tracker Project on request with `lf work link add <area> linear:project <project>`.
- **New area:** establish its outcome and short name. Run `lf work create --name <area> --description -` with its brief on stdin.
- **Existing deliverable:** use `lf work show <id> --json` and `lf run <id>`.
- **Skills & Graphs only:** offer (don't run) `lf debug -c`, `lf design`, `lf skill ls`.
- **Remote Machine (optional, personal, never committed):**
  ```bash
  lf machine add <ssh-target> --label <label>
  lf machine auth ls <machine-label> --json
  lf --work <area> config set machine.tasks <machine-label>
  lf --cwd <repo> config set machine.tasks <machine-label>
  lf work move <issue> --to <machine-label> # one Task
  ```
  Verify the remote has `lf`, the repo, and logins (`lf machine auth login <provider> <machine-label>` in a foreground terminal).

## 4. Check it works

Run the smallest read-only checks (`lf machine auth ls --json`, `lf machine id --json`, plus `lf work show <selector>`). Report what you saw, any remaining gap with the command that fixes it (never hide gaps behind "setup complete"), and one next command.
