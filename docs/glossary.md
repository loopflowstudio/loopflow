# Glossary

Every term the docs use, in one plain sentence.

## Loopflow's words

| Term | What it means |
|---|---|
| **Skill** | One step: Markdown instructions for an agent in `.lf/skills/` (or a builtin). |
| **Flow** | A YAML definition of Skills, commands, loops, branches, and checkpoints in `.lf/flows/` (or a builtin, or an ephemeral YAML file passed to `lf run --flow`). Repositories that still keep `.lf/graphs/` read from there until migrated. |
| **Run** | One execution of a Flow on a Workspace, started, inspected, paused, and answered under `lf run`. |
| **Workspace** | A managed Git worktree and branch tracked by Loopflow: managed locally under `lf worktree` (`lf wt`) and delivered under `lf ws` (`commit`, `sync`, `publish`, `submit`, `land`). |
| **Checkpoint** | A `- checkpoint` (or `- checkpoint: <name>`) step in a Flow where a Run waits for `lf run`. The notice goes to you, or to an attended parent Work's live Session on the same Machine. |
| **Breakpoint** | Compatible alias for `- checkpoint` in a Flow. |
| **Loopflow** | A Flow that can go back and try again. Exactly: a Flow with at least one backward edge. |
| **Deciding step** | The final Skill of a `loop:` block, returning `advance`, `iterate`, or `blocked`. |
| **Work** | A node with an immutable ID, title, and direct parent in one recursive tree rooted at `My Work` (your Personal Root), above optional Org Areas, repositories (`repo_…`), areas, and Tasks. |
| **Repository** | A Git codebase with its own branch of the Work tree, listed under **All repositories**. |
| **Task** | A deliverable in the Work tree. Desktop and Mobile call it **Work**, and its ID stays the same when it acquires a Workspace, Flow, or pull request. |
| **Parent** / **child** | A Work relationship set with `--parent`. Settings, memory, and tracker links inherit along it, and spend rolls up through it. |
| **Area** | Work with a flat `short_name` and no tracker issue link, addressable by a name such as `sync` or a path such as `platform/sync` (or an Org Area grouping repositories under `My Work`). CLI commands and Settings config also call repository areas Waves; Work linked as a tracker issue stays a Task even when named. |
| **Plan** | Your Work tree, key-level portable settings, tracker links, comments, memory, and daily usage rollups, synced through your hub across the Personal channel (`My Work` and Org Areas) and each repository's channel. |
| **Project** | A Linear or Asana container attached by a link. Descendants inherit the closest Project linked for that tracker. |
| **Memory** | Notes attached to Work with `lf memory`, inherited by descendants and synced across your Machines. |
| **Agents** | Live **Waiting**, **Working**, or **Stopped** descendants shown in Desktop's drawer or Mobile's embedded tile grid. In Settings, **Agents** are the harness and model choices for Skills. |
| **Review** | The Companion mode for compiled `lf page` output and landed Work across Desktop and Mobile. |
| **Session** (**LfSession**) | A continuable agent conversation (interactive or headless) with identity, steers, and native provider history. |
| **Work session** | A Work conversation in a held terminal that survives window close and `lf install` and wakes on steers. |
| **Worker** | A headless step of a Run whose turns are reported to the server. |
| **Chat** | A direct terminal conversation (`lf`, `lf <skill>`, `lf : <prompt>`) that runs straight in your terminal and ends with it. Outside Git, chats skip the server and SQLite store completely. |
| **Batch** | A direct headless run (`lf -b <skill>`) that prints its answer and exits. |
| **Available** | A conversation ready for your next turn (its last turn ended or it asked for input). |
| **Machine** | One OS user's Loopflow authority and data directory, used as a local or SSH execution destination. |
| **Server** | The local client-access process on a Machine that connects Desktop, starts work sessions in a holder, and records turns. |
| **Holder** | The process beside the server that keeps held work-session terminals and Desktop shells alive across `lf install`. |
| **Data directory** | Local Loopflow state (`~/.lf` by default; `LF_HOME` overrides it). |
| **Steer** | A message sent to running or idle work to redirect it at its next turn or step. |
| **Harness** / **provider** | The coding agent Loopflow drives: Claude Code, Codex, OpenCode, Pi, or Antigravity. |
| **Scratch** | The checkout’s Git-ignored working notes at `.lf/scratch/`, carried across Machines and optionally backed up on `origin`. [Working notes](ops.md#working-notes) |

Work session, worker, chat, and batch are launch kinds; a Session can change
kind between launches (for example, binding a chat to a Task reopens it as a
work session). Contributors looking for internal runtime contracts can check
[cutover status](dev/reference-cutover.md#cutover-status).

## Borrowed from software engineering

| Term | What it means |
|---|---|
| **Worktree** | A separate on-disk checkout of a Git repo on its own branch, so parallel Tasks never overwrite each other. |
| **Sync** | Merging updates from `main` (or a stack parent) into a feature branch while keeping its commit history. |
| **Tracker** | Linear or Asana, where a repository shares linked Work with coworkers. |
| **Hub** | The Machine that orders the plan and, in a Linear or Asana repository, exchanges it with the tracker. Each Machine is its own hub until you name another with `lf machine hub <machine>`. |
| **Pull request** (**PR**) | A proposal to merge a branch into `main` (or a stack parent) on GitHub. |
| **Land** | Merging a PR into its base branch (`lf land` arms auto-merge and repairs CI until it merges). |
| **CI** | Automated tests and lint checks that run on every PR. |
| **Token** | The unit LLMs measure text and cost in (roughly three quarters of a word). |
