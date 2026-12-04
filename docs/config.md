# Configuration

Configure Loopflow with `lf set` or by editing YAML files directly. Settings
can have personal global, private repo or Wave, and committed repo or Wave
values. Launch settings can target a single Skill or a step inside a Graph.

## Common recipes

### Mix harnesses by Skill (e.g. Claude for design, Codex for implementation)

```bash
lf set --global default_agent codex
lf set --global skill.design.agent claude
lf set --global skill.implement.agent codex
```

Or in `~/.lf/config.yaml`:

```yaml
default_agent: codex
skill:
  design:
    agent: claude
  implement:
    agent: codex
```

- `agent` pins a choice (wins over any `default_agent`, and stays on that
  harness instead of falling back through `agents`).
- `default_agent` sets the preferred starting agent: it jumps to the front of
  `agents` while keeping the rest of `agents` behind it as fallbacks, and yields
  to any applicable `agent` pin.
- `agents` is the ordered list of providers/models Loopflow falls back through.

### Keep going when a provider runs out

```bash
lf set --global agents claude,codex
lf set --global skill.compress.default_agent codex
```

```yaml
# ~/.lf/config.yaml
agents: [claude, codex]                # or order specific models: [claude:opus, codex, claude:fable]
skill:
  compress:
    default_agent: codex               # tries Codex first, falls back to Claude
```

When headless work (Graph steps, `lf -b <skill>`, commit messages, PR titles,
or sync conflict resolution) hits a usage limit or unavailable model, Loopflow
moves to the next entry in `agents` and logs why:

```text
codex: provider usage limit; continuing on claude:fable
```

- A new Session or worker walks the Skill’s model order on its execution Machine.
  It checks the launcher and, for Claude and Codex, the native login. The first
  usable entry keeps its configured model. If the whole list is unavailable,
  Loopflow checks the other installed harnesses.
- **Graph steps** that exhaust the order on a usage limit wait 5, 15, 30, then 60
  minutes, retrying from the first entry after each wait before stopping.
- **Other headless commands** stop once the list is exhausted (commit message
  generation falls back to a default title).
- **Interactive Sessions** keep refusals visible and wait for you to retry or
  switch with `lf -a codex resume <session>`.
- **Single-entry bare `claude`** (`agents: [claude]` or `default_agent: claude`)
  tries Claude's other models (Opus → Sonnet → Haiku). Pinning a model
  (`claude:opus`) stays on that model.
- **Every harness** moves on the same three refusals: usage spent, a login
  revoked, a model it can't serve. OpenCode out of credits moves on with
  `opencode_error: Insufficient balance…`.

Scope `agents` per repo, Wave, or Skill; a narrower `agents` replaces the
wider one as a unit:

```bash
lf set agents codex,claude                   # this repo: Codex first
lf --wave frontend set agents claude         # this Wave: Claude only
lf set --global skill.review.agents codex    # review: Codex only, everywhere
```

### Private vs. shared repo and Wave settings

```bash
lf set skill.design.agent claude                     # private repo preference (.lf/config.local.yaml)
lf --wave frontend set skill.implement.agent claude  # private Wave preference
lf --wave frontend set --shared default_agent claude # committed to .lf/wave/frontend/config.yaml
lf unset skill.design.agent                          # remove override and reveal the next value
```

### Target one step inside a Graph

Give a Graph step an `id:` to configure that occurrence independently:

```yaml
# .lf/graphs/release.yaml
- step: {name: implement, id: write-code}
- qa
- step: {name: implement, id: fix-review}
```

```bash
lf set graphs.release.steps.fix-review.agent claude
```

### Override a single command

```bash
lf -a claude design                                  # one conversation
lf -a codex graph release                            # every step in this Graph run
lf --setting 'skill.implement.yolo=false' implement  # any typed setting
LF_SETTINGS='{skill: {design: {agent: claude}}}' lf design
```

### Give different work different context

```yaml
# .lf/config.yaml
context:
  docs: [README.md]
  exclude: [docs/generated/**]
  diff: true
skill:
  design:
    context:
      docs: [docs/product.md]
  implement:
    context:
      docs: [scripts/testing.md]
graphs:
  release:
    steps:
      fix-review:
        chrome: false
```

`context.docs` and `context.exclude` are additive across scopes; `[]` clears
earlier contributions.

## Inspect effective settings

```bash
lf config settings --skill implement           # effective values and where they came from
lf config settings --skill implement --explain # every candidate, file, and why it won
lf config settings --skill implement --all     # include built-in defaults
lf config settings --graph release --step write-code --json
lf --wave platform/sync config explain agent --json # trace one key up nested Waves
lf config catalog --json                       # every supported key, type, and scope
lf config scope --json                         # checkout settings and editable declarations
lf --wave frontend config scope --skill design --json
lf context --json                              # context budgets and current usage
```

`config explain` accepts `--wave sync` when the registered name is unique in the
repository. If several Waves share the name, use `--wave platform/sync`. Both
forms ignore ASCII case.

`lf set` validates keys and types strictly and preserves comments in YAML
files. Desktop's [Settings](surfaces.md#settings) window (`⌘,`) reads and
writes the same files. **Project & Wave Config** has the **Applies to** and
**Save in** selectors, a precedence ladder, and Undo. Simple controls reset
immediately. YAML resets and moves show a preview.

An unset control shows the value in effect and its source, such as
**On (Default)**. Lists can name several contributing files. Use **Reset** below a
picker to remove its saved choice and see the inherited value. A picker shows
**Explicit null** when its file declares a nullable key such as `chrome` as
`null`. Lower declarations supply its value. **Reset** removes the key.

## Where settings live

| File | Applies to | Committed? |
|---|---|---|
| `~/.lf/config.yaml` (`LF_HOME` overrides `~/.lf`) | Your global preferences | No |
| `.lf/config.local.yaml` | Your private repo and Wave preferences (shared across Task worktrees, auto-excluded from Git) | No |
| `.lf/config.yaml` | Team repo defaults | Yes |
| `.lf/wave/<path>/config.yaml` | Team Wave defaults (inherited by nested Waves and Tasks) | Yes |

## Which value wins

Each setting resolves independently:

1. Command-line flags (`-a`, `--setting`)
2. Environment (`LF_SETTINGS`, `LF_AGENT_OVERRIDE`, `LF_YOLO_OVERRIDE`, `LF_CHROME_OVERRIDE`, `LF_USER_NAME`)
3. Personal config (`.lf/config.local.yaml`, `~/.lf/config.yaml`)
4. Repository config (`.lf/wave/<path>/config.yaml`, `.lf/config.yaml`, Skill frontmatter, Graph step)
5. Built-in defaults

Within one source: **child Wave > parent Wave > repository > global**, and
**Graph step > Skill > general**. Both committed (`.lf/wave/<path>/config.yaml`)
and personal (`.lf/config.local.yaml`) Wave settings inherit down nested Waves;
a child Wave's declaration outranks its parent's across related keys too (for
example, a child's `machine.tasks` beats a parent's `machine.capacity`, and a
child's `default_agent` beats a parent's `agents`).

For agent selection, every applicable `agent` (pinned choice) beats every
`default_agent` (preferred starting agent). Within each class, the order above
applies. `default_agent` jumps to the front of `agents`, keeping the rest of
`agents` behind it as fallbacks, whenever its declaration ranks at least as
high as `agents`.

| Declarations | Effective order |
|---|---|
| Personal `default_agent: codex`; repo implement `agent: claude` | Claude |
| Personal implement `agent: codex`; repo step `agent: claude` | Codex |
| Personal `agents: [claude, codex]`; personal implement `default_agent: codex` | Codex, then Claude |
| Personal `agents: [claude, codex]`; repo implement `default_agent: codex` | Claude, then Codex |
| Personal global `default_agent: claude`; personal review `agents: [codex]` | Codex |

## Quick reference

| Setting | CLI flag | Config key |
|---|---|---|
| Harness / model | `-a claude:opus` | `agent: claude:opus` · `default_agent` · `agents` |
| Tracker | — | `tracker: {linear: {team: "<id>"}}` or `{asana: {team: "<gid>"}}`; the [hub](work.md#share-the-plan-with-your-team) exchanges the plan with it; without one, the plan travels only between your Machines |
| Run mode | `-i` (interactive) / `-b` (headless) | Interactive on direct TTY; headless in Graphs |
| Include docs | `--docs README.md,docs/` | `context: {docs: [README.md, docs/]}` |
| Changed file paths | `--diff files` | `context: {diff_files: true}` |
| Changed paths, line counts and patch when it fits | `--diff patch` | `context: {diff: true}` |
| Exclude from LF context | — | `context: {exclude: ["*.test.ts", dist]}` |
| Hide from a Task's Diff in Desktop | — | `diff_hidden: [vendor/]` (path substrings; adds across layers, `[]` clears) |
| Headings of a Task's Diff in Desktop | — | `diff_groups` (replaces as a unit) |
| Clipboard | `-c, --clipboard` | `context: {paste: true}` |
| Claude Chrome tool | `--chrome on` / `--chrome off` | `chrome: true` / `false` |
| Permission prompts | `--yolo` (skip) · `--setting yolo=false` (ask) | `yolo: false` (ask when attended; default skips) |
| Graph build job cap | — | `machine.jobs: 4` (overrides automatic core sharing across Graph steps) |
| Merge method | — | `merge_method: squash` (`merge`, `squash`, `rebase`) |
| Display name | — | `user.name` (defaults to Git `user.name`) |

## Harness-specific settings

### Claude model

```bash
lf set --global claude.model opus
```

Sets the model used whenever bare `claude` is selected (overridden by an
explicit `claude:fable` or `claude:opus`). Existing Sessions keep their
recorded model until resumed with `-a claude`.

### Codex service tier

```bash
lf set --global codex.service_tier default     # default (standard) or priority (fast)
lf --setting codex.service_tier=priority -a codex implement
```

Leaves `~/.codex/config.toml` untouched. With no preference set, Codex's own
config decides.

### OpenCode

OpenCode model names use `provider/model` form:

```yaml
agent: opencode                          # OpenCode's default model
agent: opencode:opencode/glm-5.2
agent: opencode:moonshotai/kimi-k2
```

### Pi

```bash
npm install -g --ignore-scripts @earendil-works/pi-coding-agent@1.3.0
pi                                       # configure model and /login
lf -a pi implement
lf -b -a pi:anthropic/claude-sonnet-4-6 implement
```

Pi 1.3.0 is the baseline. Pi owns its own credentials and session files
(API keys in your environment or Doppler work automatically). Headless runs use
Pi RPC; interactive runs keep Pi's native terminal UI. Pi does not sandbox
tools and does not support cross-harness history transfer.

### Antigravity

```bash
brew install --cask antigravity-cli     # installs the `agy` command
agy                                     # sign in
lf -a agy implement
lf -b -a agy:gemini-3.8-flash-high implement
lf task run LOO-12 -a agy               # every step of the Task
```

Loopflow's skills and Graphs appear in `agy`'s `/skills` after `lf install`
([Skill and Graph discovery](#skill-and-graph-discovery)).

Bare `agy` uses the model `agy` is set to; `agy:<model>` takes a name from
`agy models`. Antigravity owns its
sign-in and conversations under `~/.gemini/antigravity-cli`; Loopflow gives
each launch its instructions and hooks in a folder under the checkout's
`.lf/prompts/`; a launch writes nothing to `~/.gemini`. A step gets the Task's
context and hears `lf steer` after its next tool. A spent quota, a signed-out
`agy` or an unserved model moves a Graph step to the next `agents` entry:

```bash
lf task status LOO-12
#   implement went on under claude after: agy_error: invalid model selection (--model "gemini-9" --effort ""): model gemini-9 is not recognized as a known model or custom model in settings
```

Under `yolo: false`, `agy` runs terminal commands in its own sandbox, which
does not reach `~/.lf`. The first `lf` command a conversation runs fails
there, and `agy` asks "Run this command?" to run it outside: answer `2` to
allow `lf` for the rest of the conversation. With `yolo` on, the default, and
on every headless step, nothing is sandboxed and nothing asks.

`/new`, `/fork` and `/resume` in the terminal keep the conversation on lf: the
one you switch to gets the context block and your steers from its first
prompt, and `lf resume` reopens the one you quit in.

Reopen an Antigravity Task conversation with `lf resume --task LOO-12`.
If steers or Task updates are waiting, the first turn reads them before you
type. An already open, idle conversation wakes once its prompt is empty,
leaving drafts, menus, and dialogs untouched.

Usage counts the conversation lf started, not its subagents. A plain `agy`
conversation is not listed in `lf session list`. Native response schemas, turn
limits and `--effort` are unavailable.

### Supported harnesses

Limit which harnesses appear in pickers (additive across global and repo
config):

```yaml
supported_harnesses: [claude, codex, opencode, pi, agy]
```

## Permissions (`yolo`) and worktree access

Agents act without asking permission. With no `yolo` setting, Claude, Codex,
OpenCode and Antigravity run every edit and shell command straight through; Pi
keeps its own tool policy.

```bash
lf implement                              # no prompts
lf --setting yolo=false implement         # this conversation asks, as the vendor configures
lf set yolo false                         # every conversation you attend in this repository asks
lf --yolo implement                       # no prompts for one launch, over a configured `yolo: false`
```

`yolo: false` brings back each vendor's own config and prompts in a
conversation you attend: `lf`, `lf <skill>`, `lf task open`, `lf resume`.
Unattended runs (`lf -b`, Task steps, `lf task auto on`, commit and PR text)
never ask, whatever `yolo` says, because nobody is there to answer. A
`yolo: false` on a skill or Graph step applies when someone opens that step.

| | you attend | unattended |
|---|---|---|
| `yolo` unset or `true` | no prompts | no prompts |
| `yolo: false` | the vendor's own prompts | no prompts |

"No prompts" is Claude's `--dangerously-skip-permissions`, Codex's
`danger-full-access` sandbox with `approval_policy = "never"`, OpenCode's
allow-all permissions, and Antigravity's `--dangerously-skip-permissions`. lf
has no sandbox of its own: an agent can do anything the OS user running `lf`
can. To contain untrusted work, run it on a dedicated Machine, VM or container
([Security](security.md#choose-the-execution-boundary-first)).

**Worktree access:** Claude, Codex and Antigravity conversations you attend
from a Git worktree get write access to the main repo's `.git` metadata, so
Git commands work under `yolo: false` too.

## Context budgets and assembly

```bash
lf context                         # budgets, sources, and current usage
lf context --wave billing          # measure one Wave's memory
lf context --task LOO-14           # measure inherited Task + Wave + repo memory
```

```yaml
# .lf/config.yaml or .lf/wave/<path>/config.yaml
context:
  budgets:
    memory_tokens: 10000           # default: 16,000 tokens / 128 KiB (memory_bytes)
```

`lf context` compares all active memory to the authoring targets for tokens
and bytes. Launches proceed at any size.

What enters a launch:
- Providers load `AGENTS.md` natively.
- Loopflow adds `LOOPFLOW.md` (the operating contract), Markdown from the scratch directory,
  the active Wave's `GOAL.md` (plus ancestor Waves), and active
  [work memory](work.md#memory) walked up `Task → parent Tasks → Wave → parent
  Waves → repository` in a refreshed block that survives compaction.
- When active memory fits in the 10,000-byte hook, Loopflow includes it inline.
  The context manifest lists the complete entries with their IDs, owners and
  original sources. Hook memory accounting in `lf session usage --context` is
  pending.
- `--docs` / `context.docs` enter as complete UTF-8 bodies. `-c` appends the clipboard.
  Documents selected with `lf -b --docs PATH steer SESSION TEXT` enter that turn.
- `--diff files` lists changed paths in a reference file. `--diff patch`
  puts every changed path, its line counts (or a binary marker), and a Git
  command to read its patch in the first turn. For a rename, the command
  takes both paths. The whole patch follows when it fits under 15,000 tokens.
  For larger changes, the agent chooses which files to read. `--diff both`
  includes the reference file and the first-turn block.
- On a branch with no commits beyond its base, `--diff patch` shows
  uncommitted changes and lists untracked files for the agent to read directly.
- Each checkout keeps working notes in `.lf/scratch/`. Loopflow adds
  `/.lf/scratch/` to the clone's `info/exclude`, which covers every linked
  worktree. Git continues tracking files already in its index. Notes stay visible to agents, `lf task files`, `lf task find`,
  `lf task grep`, `lf page open`, and Desktop. Name `.lf/scratch/` in skill
  instructions. Untracked notes travel with the checkout through
  `lf task move`, `lf session send` and `lf session receive`, and rented runs.
  Remote backup is off by default. Use `lf set scratch.backup true` to opt in
  for this clone and its linked worktrees, or `lf set --global scratch.backup true`
  for all clones on this Machine. The preference belongs in
  `.lf/config.local.yaml` or `~/.lf/config.yaml`.
  [Working notes](ops.md#working-notes)

## Skill and Graph discovery

```bash
lf list skill                 # resolved source for every runnable skill
lf help qa                    # resolved source and instructions for qa
lf self sync-skills --yes     # export Loopflow skills and Graphs to harness menus
# synced skills (3 written, 0 pruned, 0 skipped)
agy -p "/skills" | cut -f1    # implement, kickoff, code, … beside Antigravity's own
```

Loopflow looks for a skill in **repository `.lf/skills`, personal
`~/.lf/skills`, then builtins**. Native skills in `.claude/skills`,
`.claude/commands`, `.agents/skills`, `.codex/skills`, and `.codex/prompts`
add names you can run with `lf <name>`. Loopflow checks those directories in
order within the repository, then within the home directory. Each directory
supports `<name>/SKILL.md` bundles. `.lf/skills`, `.claude/commands`, and
`.codex/prompts` also accept `<name>.md` files.
To extend or replace a builtin, run `lf skill customize <name>` or put a file
in `.lf/skills`. Discovery skips hidden files and directories such as
`.codex/skills/.system`. It also skips Claude Desktop's `.claude/skills/synced/`
cache when that directory has no `SKILL.md` of its own.

`lf install` and `lf self sync-skills` export only Loopflow's skills and Graphs
to harness menus. Run `lf self sync-skills --yes` after adding a personal
skill. Add `--repo` to export this repository's definitions.

| Harness | Personal (`~/.lf/skills`), builtins, and builtin Graphs | `--repo`: repository `.lf/skills` and `.lf/graphs` |
|---|---|---|
| Claude Code | `~/.claude/skills` | `.claude/skills` |
| Codex, OpenCode, Pi, Antigravity | `~/.agents/skills` | `.agents/skills` |

Global sync writes both directories and adds `~/.agents/skills` to
`~/.gemini/config/skills.json`, keeping existing entries. Antigravity then
lists the skills installed there by any tool. In an open session, run
`/skills reload` in Antigravity or `/reload` in Pi. Pi loads repository
skills in trusted projects. Answer its prompt or run `/trust`. For `pi -p`,
use `--approve`.

Sync updates files marked `loopflow: true` and prunes stale ones, including
copies of provider-managed and third-party skills. Use `--no-prune` to keep
those copies. An original file at an export's destination stays in place and counts
as skipped for that directory. When a Loopflow skill and Graph share a menu
name, the skill wins. Graph exports carry `disable-model-invocation: true`, so
Claude Code and Pi run a Graph only when you name it.

## Concurrent build jobs

```bash
lf set --global machine.jobs 4        # cap build jobs per Graph step on this Machine
lf unset --global machine.jobs        # return to automatic core sharing
```

```yaml
# ~/.lf/config.yaml
machine:
  jobs: 4
```

When a Task Graph starts an agent step, Loopflow divides this Machine's CPU
cores across the Graph steps currently running here (`max(2, cores ÷ running
steps)`) and runs the step at lower scheduling priority (`nice 5`). On a 16-core
Machine with 8 Graph steps running at once, each step gets `2` jobs instead of
competing for all 16 cores.

Each step receives `CARGO_BUILD_JOBS`, `NEXTEST_TEST_THREADS`, `MAKEFLAGS=-jN`,
and `LF_JOBS` set to that budget; any variable already set in the environment is
left untouched. Set `machine.jobs` in `~/.lf/config.yaml` to override the
automatic count with a fixed positive integer on this Machine. `machine.jobs` is
host-local (it never forwards to remote Machines or rentals) and sits beside
`machine` placement settings (`lf set --global machine.jobs 4` preserves an
existing `machine: mini` shorthand by expanding it to `tasks` and `session`).
Interactive conversations opened in a terminal or Desktop are not throttled.

## Remote work

```bash
lf set machine.tasks '<machine-id>'   # default Machine for new Tasks
```

Work launched from your laptop onto a remote Machine carries your laptop's
personal preferences; work started directly on the remote uses the remote's
saved preferences. Credentials never forward automatically; opt in per
variable or home file with `forward.env` and `forward.files`
([Per-run secrets](subscriptions.md#per-run-secrets)). Sign a Machine in with
`lf machine login <provider> <machine>`.

### Sign-in approvers

```yaml
# personal global configuration
approvers:
  codex: {chrome: Work}
  github: {command: "my-approver"}
```

`approvers.<provider>` says where `lf machine login` sends a provider's
approval page: unset opens the default browser, `chrome` a Chrome profile,
`command` a program that approves on its own. It applies to Codex, GitHub,
Linear, Asana and OpenCode, and is personal to this Machine.
See [Choose who approves](subscriptions.md#choose-who-approves) for the
command's environment.

## Releases

Declare per-target release hooks in `.lf/config.yaml`:

```yaml
release:
  targets:
    cli:
      area: [packages/cli/]
      tag_prefix: cli/
      manifests: [packages/cli/package.json]   # omit to auto-detect
      verify: [scripts/check-release cli]
      prepare: [scripts/prepare-release cli {version}]
      workflow: .github/workflows/release-cli.yml
      completion: github-release               # tag | workflow | github-release
```

`verify` and `prepare` accept `{target}`, `{version}`, and `{previous_tag}`.
The first release of a target takes an explicit `X.Y.Z`; later releases take
`patch`, `minor`, or `major`.

## Merge policy

```yaml
# .lf/config.yaml (optional; otherwise picks squash → merge → rebase from GitHub's allowed methods)
merge_method: squash
```

If your repo uses a GitHub merge queue, the queue owns the merge method and
Loopflow sends no method override.

## FAQ

**How do worktrees and separate clones share preferences?**
Task worktrees share their main checkout's `.lf/config.local.yaml`. Separate
clones of the same repo keep independent private preferences. A
`lf.config.local.yaml` left in the checkout root by an earlier release moves
there the first time LF looks for it.

**What happens when a Wave is renamed?**
Private Wave preferences are keyed by the Wave's UUID, so renaming or moving a
Wave keeps its preferences intact, and reusing a retired Wave name starts clean.

**What stays in files vs. the database?**
YAML files hold declared preferences (agents, context, machines, pools,
rentals). SQLite (`~/.lf/loopflow.db`, `~/.lf/history.db`) holds live state,
Tasks, work memory, Sessions, turns, and usage. Desktop pane layouts live
locally on each Mac.

**Migrating older preferences?**
Run `lf config migrate` to inspect or apply legacy preference migrations, or
`lf config retained` to reconcile remote-retained profiles.

Next: [Native authentication](subscriptions.md) · [Security](security.md).
