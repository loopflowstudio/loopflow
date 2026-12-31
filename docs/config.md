# Configuration

Run bare `lf config` to open the interactive Skill→Agent routing and usage
matrix, or use `lf config set` (shortcut `lf set`) to save portable settings on
Work (including `--global` on `My Work`) and sync them across your Machines.
Machine-local settings stay in `~/.lf/config.yaml` or `.lf/config.local.yaml`,
and committed repository defaults live in `.lf/config.yaml` (strictly
read-only to `lf`). Launch settings can target a Skill or Flow step.

## Skill→Agent matrix (`lf config`)

```bash
lf config                     # interactive TTY matrix (table when piped)
lf config --json              # machine-readable routes + rollup usage
lf config --work platform     # start scoped to an area
lf config --global --window 7d # My Work across repositories, last seven UTC days
```

```text
Scope: Repository (loopflow)   Window: 30d
Total: $142.80   Avg/Work: $4.46   Priced Work: 32/34
Skill             Agent          Source        Turns   Tokens    Spend   Share  Fallbacks
commit-message    claude:haiku   Synced Work     190   400000    $0.85    0.6%          0
concept-review    claude:opus    Shared project   61  2700000   $24.90   17.4%          1
design            claude:opus    Synced Work      48  1900000   $28.40   19.9%          0
implement         codex          Shared project  312 14200000   $64.10   44.9%          3
```

Bare `lf config` pairs each Skill's effective agent and winning layer with its
usage from `usage_hourly_rollups` — per-Skill turns, tokens, spend, share, and
fallback counts, plus total spend, average spend per Work, and the ten highest-spend Works
in the selected window (`7d`, `30d`, or `all`).

- **Interactive edits in place:** use the arrow keys to select a Skill, then
  press `Enter` to set its preferred agent (`skill.<name>.default_agent`,
  clearing any same-scope `skill.<name>.agent` pin so edits keep fallback), `p`
  to pin its required agent (`skill.<name>.agent`), `u` to clear both at the
  current scope, or `x` to explain its route. Clearing records a tombstone so
  the Skill inherits from the next layer. Press `t` for the top Work by spend,
  `w` to cycle the window, and `s` to enter a Work selector (`*` for My Work,
  blank for the repository). Press `q` to quit.
- **Deterministic non-TTY and JSON output:** when stdout/stdin is not a TTY,
  or the terminal is smaller than 80×24, `lf config` prints a plain table.
  `lf config --json` returns `routes` keyed by Skill, a `usage` report
  (`skills`, `total_cost_usd`, `top_works`, `average_work_cost_usd`,
  `priced_work_count`, `work_count`), and `ignored_private_file` (`null`, or
  `{ path, reason, message }` when `.lf/config.local.yaml` is
  [ignored as untrusted](#untrusted-local-settings-files)). Each entry in
  `skills` and `top_works`
  carries a shared `usage` object (`{ input_tokens, cached_input_tokens,
  output_tokens, cost_usd }`). A removed Skill can still appear in usage
  without a current route.
- **Rollup-backed and honest about missing data:** `lf config` reads
  `usage_hourly_rollups` alone, so a missing or locked `history.db` cannot stall
  it and spend + fallbacks cover every synced Machine. Unpriced turns report
  `null` cost/share/average (never `$0.00`), and a window where no turn
  recorded its routed agent reports `fallbacks: null` (never `0`).

  In `TokenUsage`, `input_tokens` counts all input tokens (uncached, cache
  reads, and cache writes) and `cached_input_tokens` is the cache-read share,
  so table totals include cached input and output without counting cached input
  twice. A fallback counts when the alternate agent starts a recorded turn. A
  refusal that never starts a turn does not count. Older and imported turns
  without launch evidence still contribute any usage they reported.

The matrix opens at repository scope inside Git and at My Work outside Git.
The default window is 30 UTC days including today.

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

- `agent` (`skill.<name>.agent`, `-a`, `LF_AGENT_OVERRIDE`) is a required pin:
  it wins over `default_agent` across positions and drops `agents`. A named
  model (`agent: claude:fable`) pins that exact model with no fallback; a bare
  provider (`agent: claude`) stays on that provider and walks its lower model
  rungs.
- `default_agent` sets the preferred starting choice: it leads `agents` while
  keeping fallback intact, yields to any applicable `agent` pin, and never pins
  a model just by naming one.
- `agents` is the exact ordered list of providers/models Loopflow falls back
  through: a named model (`claude:opus`) is that one model, and bare `claude`
  walks Claude's model ladder downward.

### Keep going when a provider runs out

Prefer Claude Fable for a Skill while falling back immediately to Opus when
Fable capacity runs out:

```bash
lf set --global skill.kickoff.default_agent claude:fable
lf set --global skill.concept-review.default_agent claude:fable
lf -b kickoff
# claude:fable: model usage limit (provider_model_usage_limit: You've reached your Fable limit. Switch to another model to continue.); continuing on claude:opus

lf session show <session-id>
# agent: claude:opus
# fallback: from claude:fable (provider_model_usage_limit)
```

Or combine a Skill preference with a fallback list in `~/.lf/config.yaml`:

```yaml
# ~/.lf/config.yaml
agents: [claude, codex]                # bare `claude` walks Claude's ladder downward, then Codex
skill:
  concept-review:
    default_agent: claude:fable        # tries Fable, then Opus → Sonnet → Haiku, then Codex
  compress:
    default_agent: codex               # tries Codex first, then Claude's ladder
```

The key (`default_agent` vs. `agent` / `-a`), never the model name, controls
whether Loopflow may fall back:

- **Claude's model ladder** is `fable → opus → sonnet → haiku` (down-only; it
  never climbs to a higher rung or repeats an earlier one).
- **Bare `claude`** resolves to its starting model (`claude.model` if set,
  otherwise Claude's default) followed by the rungs below it, whether bare
  `claude` stands alone, inside `agents`, or under an `agent` pin.
- **No `agents` list in effect:** a `default_agent` preference on Claude's
  ladder implies the rungs below it (`default_agent: claude:fable` →
  `claude:fable`, `claude:opus`, `claude:sonnet`, `claude:haiku`). Custom model
  IDs outside the ladder imply nothing.
- **An explicit `agents` list is exact:** each `claude:<model>` entry tries
  only that model. With `default_agent: claude:fable` and
  `agents: [claude:fable, claude:opus, codex]`, Loopflow tries Fable, Opus,
  then Codex. With `agents: [claude:fable, codex]` (Opus omitted), it moves
  straight from Fable to Codex and never launches Opus. A bare `claude`
  following a named Claude model starts below that earlier model
  (`default_agent: claude:fable` + `agents: [codex, claude]` →
  `claude:fable`, `codex`, `claude:opus`, `claude:sonnet`, `claude:haiku`).
- **Required pins stay strict:** `skill.kickoff.agent: claude:fable` or
  `-a claude:fable` dispatches only Fable and stops with
  `Pinned to \`claude:fable\` with no fallback` instead of moving to Opus.

Headless work follows the resolved order. Run `lf config show --skill kickoff`
to see the exact order a launch will walk and whether it is pinned or
preferred. Each move prints the provider's error and the next agent, and
`lf session show <id>`, `lf work show <ID>`, `session.show` (`actual_agent`,
`routed_agent`, `fallback_reason`), and `lf config` (Fallbacks column) report
the model actually used. See
[Rate limits and usage refusals](troubleshooting.md#rate-limits-and-usage-refusals).

- A new Session or worker walks the Skill’s model order on its execution Machine.
  It checks the launcher and, for Claude and Codex, the native login. The first
  usable entry keeps its configured model. If the whole list is unavailable,
  Loopflow checks the other installed harnesses.
- **Model-scoped usage limits (`provider_model_usage_limit`)** — such as
  Claude's Fable limit (`seven_day_fable`) or Antigravity's per-model quota —
  skip the 1- and 5-minute login-refresh wait and move immediately to the next
  entry (reusing the Claude thread if it already started). If pinned or the
  whole order runs out, Flow steps wait 5, 15, 30, then 60 minutes (retrying
  from the first entry after each wait) before stopping; other headless
  commands stop immediately.
- **Unavailable or credit-gated models (`provider_model_unavailable`)** —
  including `"requires usage credits"` refusals — move immediately when another
  entry exists, and stop immediately with no wait when pinned or exhausted.
- **Account-wide usage limits (`provider_usage_limit`) and revoked logins** in
  **Flow steps** wait 1 minute, then 5 minutes, retrying the same agent in a
  fresh process with the Machine's current login (resuming the thread if
  started), once per provider per step, before moving to the next entry. If the
  whole order is exhausted on a usage limit, the step then waits 5, 15, 30,
  then 60 minutes, retrying from the first entry after each wait before
  stopping. A revoked or missing login skips remaining entries on that provider
  (or upstream provider for `pi:provider/model` and `opencode:provider/model`).
- **Transient failures** handled by Loopflow (rate limits, overload, temporary
  capacity, 5xx, disconnects) retry the same agent after 2, 5, 15, and 30
  seconds before moving on; if the last agent exhausts its retries, the step
  stops.
- **Other headless commands** (`lf -b <skill>`, commit/PR copy) move
  immediately on usage limits and revoked logins and stop once the list is
  exhausted (commit message generation falls back to a default title).
- **Interactive Sessions** keep refusals visible and wait for you to retry or
  switch with `lf restart <session> -a codex` (or `lf -b restart <session> -a codex`).

Scope `agents` per repository, Work, or Skill. A narrower `agents` replaces the
wider one as a unit:

```bash
lf set agents codex,claude                   # this repo: Codex first, then Claude's ladder
lf config set --work frontend agents claude  # this Work: Claude's ladder only
lf set --global skill.review.agents codex    # review: Codex only, everywhere
```

### Save settings on Work or in a file

```bash
lf config set --global skill.implement.agent codex
# My Work: skills.implement.agent saved

lf config set skill.design.agent claude
# loopflow: skills.design.agent saved

lf config set --work frontend skill.implement.agent claude
# frontend: skills.implement.agent saved

lf config unset --work frontend skill.implement.agent
# frontend: skills.implement.agent unset

lf config set --local chrome false
# /path/to/loopflow/.lf/config.local.yaml: chrome saved
```

Portable settings saved on `My Work` (`--global`), the current repository, or
any `--work` target print the Work's label (`My Work`, the repository name, or
the Work's path or identifier) and stored key (`skills.implement.agent`,
`graph`, `repo.tracker.linear.team`). File-backed edits (`--local`, or
`--global` for Machine-local keys) print the file path. `lf config get` prints
the declared YAML value, or `<label>: no <key>` when unset.

Each leaf key (`agent`, `context.diff`, `skills.implement.agent`) is stored and
synced on its own. Editing `skill.implement.agent` on one offline Machine and
`skill.review.agent` on another keeps both values after sync. Running
`lf config unset` records a clearing tombstone for that key on the Work so the
removal reaches offline Machines and falls through to the next lower layer.

Machine-local keys (`hub`, `repo_root`, `repositories`, `chrome`, `context.paste`,
`scratch.backup`, `machine.jobs`, `machine.public`, `logs.*`, `stream`,
`session.*`, `history.*`, `approvers`, `ondemands`, `pools`) never sync through the hub. Setting one on a
Work is refused and points you to `--global` (`~/.lf/config.yaml`) or `--local`
(`.lf/config.local.yaml`).

```text
$ lf config set --work frontend chrome true
Error: `chrome` is Machine-local and cannot be saved on Work; use `--global` (or `--local` for this checkout).
```

Repository defaults in `.lf/config.yaml` are parsed strictly. Syntax errors and
duplicate keys fail rather than falling back silently. `.lf/config.yaml` is
strictly read-only to `lf` across the CLI, local server, Desktop Settings, and
tracker commands. Configuration writes targeting the shared file fail with
`.lf/config.yaml is read-only to lf; edit the file in Git`. Commit repository
defaults and [tracker settings](work.md#linear-or-asana-two-way-sync) in Git.

### Target one step inside a Flow

Give a Flow step an `id:` to configure that occurrence independently:

```yaml
# .lf/flows/release.yaml
- step: {name: implement, id: write-code}
- qa
- step: {name: implement, id: fix-review}
```

```bash
lf config set graphs.release.steps.fix-review.agent claude
```

### Override a single command

```bash
lf -a claude design                                  # one conversation
lf -a codex run LOO-12 release                       # every step in this Run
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
lf config explain --work platform/sync agent        # trace one key through the positional chain
lf config explain --work studio agent               # inspect an Org Area from any directory
lf config explain --work LOO-14 skills.implement.agent
lf config explain --work platform/sync agent --json # same layers with stable Work and repo IDs
lf config show --skill implement                    # effective values and where they came from (`settings` is an alias)
lf config show --skill implement --explain          # every candidate, file, and why it won
lf config show --skill implement --all              # include built-in defaults
lf config show --graph release --step write-code --json
lf config catalog --json                            # every supported key, type, and scope
lf memory budget --json                             # active memory and scratch against authoring budgets
```

`lf config explain` uses the exact same positional resolver as launches, showing
every layer from highest to lowest (`set`, `cleared`, or `inherited`) with
readable Work labels:

```text
$ lf config explain --work platform/sync agent
agent = claude
  Invocation  inherited
  platform/sync  cleared · inherits below
  platform  inherited
  loopflow  inherited
  .lf/config.yaml  claude
  studio  pi
  My Work  codex
  Built-in  inherited
```

Here, clearing `agent` on `platform/sync` leaves a `cleared` tombstone that
falls through to `.lf/config.yaml`'s `"claude"` instead of setting the value to
`null`. For Machine-local keys, text output names `~/.lf/config.yaml` beside the
global layer. Pass `--json` for the structured record:

```json
{
  "key": "agent",
  "value": "claude",
  "layers": [
    { "source": { "kind": "invocation" }, "value": { "kind": "inherited" } },
    { "source": { "kind": "work_setting", "work_id": "a1b2c3..." }, "value": { "kind": "cleared" } },
    { "source": { "kind": "repo_file", "work_id": "repo_00000000000000000000000000000002" }, "value": { "kind": "set", "value": "claude" } },
    { "source": { "kind": "personal_root" }, "value": { "kind": "set", "value": "codex" } },
    { "source": { "kind": "builtin" }, "value": { "kind": "inherited" } }
  ]
}
```

Host-local Work settings appear in `layers` with
`{ "kind": "local_work_setting", "work_id": "<work-id>" }`.

From inside a repository, `--work sync` selects a top-level `sync` or a unique
nested match, and `--work platform/sync` selects the nested Work explicitly
(both ignore ASCII case). From any directory — including outside a checkout —
`--work` on `lf config explain`, `set`, `unset`, and `get` also resolves
`My Work`, Org Areas (`studio`, `studio/platform`), tracker identifiers or
unique prefixes (`LOO-14`), and exact Work IDs across registered repositories
(an Area in another repository is addressed from outside by its Work ID).
For `set`, `unset`, and `get` with `--local`, the selected Work must belong to
a repository with a checkout on this Machine. The file is that repository's
`.lf/config.local.yaml`.

When `lf config explain` targets Work in another registered repository, it reads
`.lf/config.yaml` from that repository's registered checkout on this Machine. If
the repository has no checkout here, the `.lf/config.yaml` layer is omitted and
stderr prints `repository <name> has no checkout on this Machine`.

For `machine.tasks` and `machine.session`, the effective value is the Machine
ID. The explanation layers still show the declared alias.

`lf config get` reads the declaration at the selected Work. With `--global`,
use `--json` to see which [global source](#which-value-wins) supplied a key.
For a map that combines both sources, `path` points to the `work_settings`
entry for `My Work`. Ask for a single field such as `context.docs` to see
its own source. `lf config show` includes inherited values.

`lf set` validates keys and types strictly. File edits preserve YAML comments.
Desktop's [Settings](surfaces.md#settings) window (`⌘,`) edits personal file
declarations (`.lf/config.local.yaml` and `~/.lf/config.yaml`) and shows
`.lf/config.yaml` defaults read-only as inherited provenance. **Project & Wave
Config** has the **Applies to** selector, a precedence ladder, and Undo. Simple
controls reset immediately. YAML resets and personal Wave-to-repository moves
show a preview.

An unset control shows the value in effect and its source, such as
**On (Default)** or **Squash (from Shared repository settings)**. Lists can name
several contributing files. Use **Reset** below a picker to remove its saved
choice and see the inherited value. A picker shows **Explicit null** when its
file declares a nullable key such as `chrome` as `null`. Lower declarations
supply its value. **Reset** removes the key.

## Where settings live

| Destination | Applies to | Delivery |
|---|---|---|
| `My Work` & Org Area settings (`work_settings`, `lf set --global` for portable keys) | Personal global defaults and optional org areas above repositories | Syncs across your Machines (Personal channel) |
| Work settings (`work_settings`, `lf set` / `--work`) | The repository root or selected Work and its descendants | Syncs across your Machines (Repository channel) |
| `~/.lf/config.yaml` (`LF_HOME` overrides `~/.lf`) | Machine-local settings and fallback values for portable global keys | Machine file (never synced) |
| `.lf/config.local.yaml` (`--local`) | Machine-local repo and Work overrides across linked checkouts | Machine file, excluded from Git |
| `.lf/config.yaml` | Repository defaults (strict YAML, edited in Git) | Git |
| `.lf/wave/<path>/config.yaml` | Legacy Wave defaults before import | Read from the checkout |

### Untrusted local settings files

Loopflow ignores the whole `.lf/config.local.yaml` file, including `machine`,
`scratch.backup` and nested `waves:` overrides, if a branch could supply it.
`lf config` and `lf config show` explain why. `lf config explain` prints the
same notice on stderr.

In `lf config --json` and each selection in `lf config show --json`,
`ignored_private_file` is `null` for a missing or trusted file. Otherwise it
contains `path`, `message` and one of these `reason` values.

| Reason | What Loopflow found |
|---|---|
| `tracked` | Git tracks the path, including staged additions and ASCII case variants on macOS and Windows. |
| `symlink` | The file is a symlink, even if its target is missing. |
| `symlinked_parent` | The checkout's `.lf` directory is a symlink. |
| `unverified` | Git could not determine whether it tracks the path. |

`lf config set --local` also refuses to create a file under a symlinked
`.lf` or replace a deleted file still in Git's index. Review the contents
before replacing a symlink or running `git rm --cached .lf/config.local.yaml`.
If the repository tracks this file intentionally, keep personal overrides in
`~/.lf/config.yaml` or synced Work settings.

### YAML syntax errors

When reading personal, local or legacy Wave settings, Loopflow skips malformed
entries and warns on stderr with the file and line number. It leaves the file
untouched and omits setting values from the warning.

In this example, `<tab>` stands for a literal tab in `~/.lf/config.yaml`.

```text
skills:
  design:
<tab>agents: [claude:opus, codex]
  implement:
    agents: [codex, claude]
```

`lf config show --skill implement` reports `config.yaml:3: skipping malformed
YAML entry with invalid tab indentation`. The `implement` Skill keeps Codex
first and Claude as its fallback. Other valid settings under `design` would
survive too. Here `design` has no settings left, so it inherits its route.

Use spaces for indentation. A tab on a block header can make the next lines
look like its children. Loopflow skips them with the header to avoid assigning
settings to the wrong Skill. If the header comes first, this can skip the
whole block. Valid tabs in quoted strings, flow collections and block scalar
bodies keep their YAML meaning.

Repository defaults in `.lf/config.yaml` and edits to YAML files require valid
YAML. Fix syntax errors before using `lf config set` or `lf config unset` on
a file-backed setting.

## Which value wins

Each setting resolves strictly by position in the Work tree, from highest to
lowest:

1. Command-line flags (`-a`, `--yolo`, `--docs`, `-c`)
2. Environment (`LF_SETTINGS`, `LF_AGENT_OVERRIDE`, `LF_YOLO_OVERRIDE`, `LF_CHROME_OVERRIDE`, `LF_USER_NAME`)
3. Work settings from the selected Work up through its parents to the repository root (plus `.lf/config.local.yaml` at the same depth)
4. Repository config (`.lf/config.yaml`, Skill frontmatter, Flow step, and legacy Wave declarations before import)
5. Ancestor Org Areas above the repository (nearest Org Area up toward `My Work`)
6. Personal global defaults on `My Work` and in `~/.lf/config.yaml`
7. Built-in defaults

For each portable global key, `~/.lf/config.yaml` supplies the value until you
set or clear that key on `My Work`. Both edits leave the file intact. For
example, `lf config unset --global context.docs` suppresses the file's docs
list but keeps its `context.diff` setting. Machine-local global keys always
come from the file.

Position comes first, then target: within one position, a Flow step wins over a
Skill, which wins over the general setting. Clearing a key with `lf config unset`
marks that layer `cleared` and falls through to the next lower layer. The same
order applies across related keys (for example, a child's `machine.tasks` wins
over its parent's `machine.capacity`).

For agent selection, every applicable `agent` (pinned choice) still beats every
`default_agent` (preferred starting agent) across positions. Within each class,
the positional order above applies. `default_agent` jumps to the front of
`agents`, keeping the rest of `agents` behind it as fallbacks, whenever its
declaration ranks at least as high as `agents`.

Because `.lf/config.yaml` sits above `My Work` and below repository Work
settings, a repository's committed `agent` outranks a global `skill.<name>.agent`
on `My Work`. Override it for that repository with `lf set skill.<name>.agent …`
on the repository or a Work inside it.

| Declarations | Effective order |
|---|---|
| `My Work` `default_agent: codex`; `.lf/config.yaml` implement `agent: claude` | Claude |
| Repo Work implement `agent: codex`; `.lf/config.yaml` step `agent: claude` | Codex |
| `My Work` implement `agent: codex`; `.lf/config.yaml` `agent: claude` | Claude (`.lf/config.yaml` sits above `My Work`) |
| `My Work` `agents: [claude, codex]`; `My Work` implement `default_agent: codex` | Codex, then Claude |
| Repo Work `agents: [claude, codex]`; `.lf/config.yaml` implement `default_agent: codex` | Claude, then Codex |
| `My Work` `default_agent: claude`; `My Work` review `agents: [codex]` | Codex |

## Quick reference

| Setting | CLI flag | Config key |
|---|---|---|
| Harness / model | `-a claude:opus` | `agent: claude:opus` · `default_agent` · `agents` |
| Tracker | — | `repo.tracker.<provider>.team` (`linear` or `asana`, via [`lf repo tracker connect`](work.md#linear-or-asana-two-way-sync)); the [hub](work.md#share-the-plan-with-your-team) exchanges the plan with it; without one, the plan travels only between your Machines |
| Run mode | `-i` (interactive) / `-b` (headless) | Interactive on direct TTY; headless in Flows |
| Include docs | `--docs README.md,docs/` | `context: {docs: [README.md, docs/]}` |
| Changed file paths | — | `context: {diff_files: true}` |
| Changed paths, line counts and patch when it fits | — | `context: {diff: true}` |
| Exclude from LF context | — | `context: {exclude: ["*.test.ts", dist]}` |
| Hide from a Task's Diff in Desktop | — | `diff_hidden: [vendor/]` (path substrings; adds across layers, `[]` clears) |
| Headings of a Task's Diff in Desktop | — | `diff_groups` (replaces as a unit) |
| Clipboard | `-c, --clipboard` | `context: {paste: true}` |
| Claude Chrome tool | — | `chrome: false` (on by default) |
| Permission prompts | `--yolo` (skip) | `yolo: false` (ask when attended; default skips) |
| Flow build job cap | — | `machine.jobs: 4` (overrides automatic core sharing across Flow steps) |
| Machine public name | — | `machine.public: laptop` (Machine-local in `~/.lf/config.yaml`; unset keeps this Machine private) |
| Repository selection | — | Set [`repositories` and `repo_root`](#repositories) in this Machine's `~/.lf/config.yaml`. `folder` discovers Waves under `repo_root` (default `~/src`) without excluding other checkouts. `manual` selects only listed checkouts. Desktop's **All repositories → Repositories** view includes repositories with activity or a current checkout on any Machine. |
| Workspaces directory | — | `workspaces_dir: /path/to/workspaces` (Machine-local in `~/.lf/config.yaml`; defaults to `~/.lf/workspaces`) |
| Idle Session shutdown | — | `session.idle_shutdown_seconds: 1800` (`0` disables; Machine-local in `~/.lf/config.yaml`) |
| Resident Session cap | — | `session.max_resident: 12` (`null` uncapped; Machine-local in `~/.lf/config.yaml`) |
| Loopflow history retention | — | `history.retention_days: 90` (`0` keeps forever; Machine-local in `~/.lf/config.yaml`) |
| Roll over long Sessions | `lf resume --explain` | `rollover_tokens: 150000` (`0` disables) · `rollover_idle_seconds: 1800`; see [Sessions](sessions.md#long-conversations-start-a-fresh-thread-when-the-cache-is-cold) |
| Merge method | — | `merge_method: squash` (`merge`, `squash`, `rebase`) |
| Display name | — | `user.name` (defaults to Git `user.name`) |

## Harness-specific settings

### Claude model

```bash
lf set --global claude.model opus
```

Sets the starting model used whenever bare `claude` is selected (overridden by
an explicit `claude:fable` or `claude:opus`). When bare `claude` falls back, it
steps down the ladder (`fable → opus → sonnet → haiku`) from this model without
climbing up (for example, `claude.model: sonnet` steps to `claude:haiku`).
Existing Sessions keep their recorded model until resumed with `-a claude`.

### Codex service tier

```bash
lf set --global codex.service_tier default     # default (standard) or priority (fast)
LF_SETTINGS='{codex: {service_tier: priority}}' lf -a codex implement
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

Pi 1.3.0 is the baseline. Pi owns its own credentials and session files. API keys
in your environment or injected by Doppler work for chats and headless runs
started from that shell. Work sessions use the Machine server's startup
environment, including exports in the Machine's login shell startup files.
Run `lf server restart` to pick up changes to those files. Keys exported
only in the terminal running `lf resume` do not reach the work session.

Headless runs use Pi RPC and interactive runs keep Pi's native terminal UI. Pi
does not sandbox tools.

Headless Pi steps classify usage limits, revoked or missing credentials,
unavailable models, and transient errors (rate limits, overload, 5xx,
disconnects) from Pi's structured RPC error events and startup stderr, never
from assistant text. A revoked or missing credential on one upstream provider
skips remaining entries on that upstream provider while still trying other
upstream providers or harnesses in `agents`:

```bash
lf set --global agents pi:anthropic/claude-sonnet-4-6,pi:openai/gpt-5,claude
lf run LOO-12
lf work show LOO-12
#   implement went on under pi:openai/gpt-5 after: pi_signed_out: No API key found for anthropic.
```

### Antigravity

```bash
brew install --cask antigravity-cli     # installs the `agy` command
agy                                     # sign in
lf -a agy implement
lf -b -a agy:gemini-3.8-flash-high implement
lf run LOO-12 -a agy                    # every step of the Task
```

Loopflow's skills and Flows appear in `agy`'s `/skills` after `lf install`
([Skill and Flow discovery](#skill-and-flow-discovery)).

Bare `agy` uses the model `agy` is set to; `agy:<model>` takes a name from
`agy models`. Antigravity owns its
sign-in and conversations under `~/.gemini/antigravity-cli`; Loopflow gives
each launch its instructions and hooks in a folder under the checkout's
`.lf/prompts/`; a launch writes nothing to `~/.gemini`. A step gets the Task's
context and hears `lf steer` after its next tool. A spent quota, a signed-out
`agy` or an unserved model moves a Flow step to the next `agents` entry:

```bash
lf work show LOO-12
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

Reopen an Antigravity Task conversation with `lf resume --work LOO-12`.
If steers or Task updates are waiting, the first turn reads them before you
type. An already open, idle conversation wakes once its prompt is empty,
leaving drafts, menus, and dialogs untouched.

Usage counts the conversation lf started, not its subagents. A plain `agy`
conversation is not listed in `lf session ls`. Headless question detection,
native response schemas, turn limits and `--effort` are unavailable.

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
LF_SETTINGS='{yolo: false}' lf implement  # this conversation asks, as the vendor configures
lf set yolo false                         # every conversation you attend in this repository asks
lf --yolo implement                       # no prompts for one launch, over a configured `yolo: false`
```

`yolo: false` brings back each vendor's own config and prompts in a
conversation you attend: `lf`, `lf <skill>`, `lf attend`, `lf resume`.
Unattended runs (`lf -b`, Task steps, `auto`, commit and PR text)
never ask, whatever `yolo` says, because nobody is there to answer. A
`yolo: false` on a skill or Flow step applies when someone opens that step.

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
lf memory budget                   # budgets, sources, and current usage
lf memory budget --work billing    # measure one area's memory
lf memory budget --work LOO-14     # measure inherited memory (reads LOO-14's live worktree)
```

```yaml
# .lf/config.yaml
context:
  budgets:
    memory_tokens: 10000           # default: 16,000 tokens / 128 KiB (memory_bytes)
```

`lf memory budget` compares all active memory to the authoring targets for
tokens and bytes. Run from another checkout, `lf memory budget --work LOO-14` reads
`.lf/config.yaml`, `MEMORY.md`, and `.lf/scratch/` from LOO-14's live worktree
(falling back to the current checkout when the Work has no live worktree).
Launches proceed at any size.

What enters a launch:
- Providers load `AGENTS.md` natively.
- Loopflow adds `LOOPFLOW.md` (the operating contract) and resolves launch
  settings from `My Work` down ([Which value wins](#which-value-wins)).
- A refreshed context block that survives compaction is gathered root to leaf:
  area briefs and active [work memory](work.md#memory) from
  `repository → Areas → Work` (plus the repository's `MEMORY.md`), together
  with Markdown from the launch checkout's `.lf/scratch/`.
- At Session start, Loopflow includes active Work memory inline if it fits
  in the 10,000-byte hook. The context manifest always lists the complete
  entries with their IDs, owners and original sources. If the entries only
  fit in the manifest, the capture records their byte and token counts as
  excluded from the first request.
- `--docs` / `context.docs` enter as complete UTF-8 bodies. `-c` appends the clipboard.
  Documents selected with `lf -b --docs PATH steer SESSION TEXT` enter that turn.
- `context.diff_files: true` lists changed paths in a reference file. `context.diff: true`
  puts every changed path, its line counts (or a binary marker), and a Git
  command to read its patch in the first turn. For a rename, the command
  takes both paths. The whole patch follows when it fits under 15,000 tokens.
  For larger changes (and by default), agents read diffs and files on demand.
- On a branch with no commits beyond its base, `context.diff: true` shows
  uncommitted changes and lists untracked files for the agent to read directly.
- Each checkout keeps working notes in `.lf/scratch/`. Loopflow adds
  `/.lf/scratch/` to the clone's `info/exclude`, which covers every linked
  worktree. Git continues tracking files already in its index. Notes stay visible to agents, `lf page show`, and Desktop. Name `.lf/scratch/` in skill
  instructions. Untracked notes travel with the checkout through
  `lf work move`, `lf session send` and `lf session receive`, and rented runs.
  `lf worktree prune` saves notes locally without any configuration.
  Remote backup is off by default. Use `lf set --local scratch.backup true` to opt in
  for this clone and its linked worktrees, `lf set --global scratch.backup true`
  for all clones on this Machine, or `LF_SETTINGS='{scratch: {backup: true}}'`
  for a single command. The saved preference belongs in a trusted
  `.lf/config.local.yaml` or `~/.lf/config.yaml` (never `.lf/config.yaml` or
  forwarded launch profiles).
  [Working notes](ops.md#working-notes)

## Skill and Flow discovery

```bash
lf skill ls                   # resolved source for every runnable skill
lf flow ls                    # repository and builtin Flows
lf help qa                    # resolved source and instructions for qa
lf help --docs                # list embedded documentation guides
lf self sync-skills --yes     # export Loopflow skills and Flows to harness menus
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

`lf install` and `lf self sync-skills` export only Loopflow's skills and Flows
to harness menus. Run `lf self sync-skills --yes` after adding a personal
skill. Add `--repo` to export this repository's definitions.

| Harness | Personal (`~/.lf/skills`), builtins, and builtin Flows | `--repo`: repository `.lf/skills` and `.lf/flows` |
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
as skipped for that directory. When a Loopflow skill and Flow share a menu
name, the skill wins. Flow exports carry `disable-model-invocation: true`, so
Claude Code and Pi run a Flow only when you name it.

## Concurrent build jobs

```bash
lf set --global machine.jobs 4        # cap build jobs per Flow step on this Machine
lf unset --global machine.jobs        # return to automatic core sharing
```

```yaml
# ~/.lf/config.yaml
machine:
  jobs: 4
```

When a Task Flow starts an agent step, Loopflow divides this Machine's CPU
cores across the Flow steps currently running here (`max(2, cores ÷ running
steps)`) and runs the step at lower scheduling priority (`nice 5`). On a 16-core
Machine with 8 Flow steps running at once, each step gets `2` jobs instead of
competing for all 16 cores.

Each step receives `CARGO_BUILD_JOBS`, `NEXTEST_TEST_THREADS`, `MAKEFLAGS=-jN`,
and `LF_JOBS` set to that budget; any variable already set in the environment is
left untouched. Set `machine.jobs` in `~/.lf/config.yaml` to override the
automatic count with a fixed positive integer on this Machine. `machine.jobs` is
host-local (it never forwards to remote Machines or rentals) and sits beside
`machine` placement settings (`lf set --global machine.jobs 4` preserves an
existing `machine: mini` shorthand by expanding it to `tasks` and `session`).
Interactive conversations opened in a terminal or Desktop are not throttled.

## Idle Session shutdown and resident cap

```bash
lf set --global session.idle_shutdown_seconds 1800   # shut down unviewed idle Sessions after 30m (0 disables)
lf set --global session.max_resident 12              # cap resident managed Sessions on this Machine
lf unset --global session.max_resident               # return to uncapped
```

Both settings live in `~/.lf/config.yaml` and take effect on the next sweep.
The timer defaults to 1800 seconds. Set it to `0` to use the cap alone.
The cap defaults to `null` (uncapped). For eviction order and wake conditions,
see [Idle shutdown and resident cap](sessions.md#idle-shutdown-and-resident-cap).

## Workspaces directory

```bash
lf set --global workspaces_dir /Volumes/fast/lf-workspaces
lf unset --global workspaces_dir
```

New worktrees default to `$LF_HOME/workspaces/<repo>/<slot>`, normally under
`~/.lf/workspaces/`. The override applies to new worktrees on this Machine.
Existing checkouts keep their paths, and remote Machines use their own settings.

## Repositories

```bash
lf config set --global repo_root ~/code
lf config set --global repositories '{mode: manual, paths: [~/src/loopflow, /Volumes/work/payments]}'
lf config get --global repositories
# mode: manual
# paths:
#   - ~/src/loopflow
#   - /Volumes/work/payments
```

Desktop calls the `repositories` setting **Repository selection**. Together with
`repo_root` in `~/.lf/config.yaml`, it controls which main checkouts this
Machine discovers or selects. Manage them in Desktop's
[Go → Repositories](surfaces.md#repositories) window or through
[`repositories.get` and `repositories.set`](server.md#repositories-and-usage).

An existing `portfolio:` key in `~/.lf/config.yaml` continues to work across
this release. Reading either `repositories` or `portfolio` returns the same
value. If both keys appear in the file, `repositories` wins. The next change
to repository selection through `lf config set` or `repositories.set` saves
under `repositories:` and removes `portfolio:`. Running
`lf config unset --global repositories` removes both keys.

- **Folder mode** (the default) lists immediate main checkouts under `repo_root`
  (default `~/src`) plus any paths explicitly added to `repositories.paths`.
  If the folder is unavailable, explicitly added paths remain visible alongside
  the folder error. Setting `repositories` or `repo_root` registers
  discovered checkouts with authored Waves under `.lf/wave/` and imports
  those Waves. Discovery leaves other checkouts untouched.
- **Manual mode** includes only the checkouts in `repositories.paths`. In
  Desktop, **Use a manual list** saves the displayed local checkouts before
  switching. The Machine still reports missing checkouts outside the list
  as `checkout_missing` or, for temporary paths, `temporary`.
- **Explicit membership** works in either mode. Adding a path through
  `lf config set --global repositories` or `repositories.set` resolves linked
  worktrees to the main checkout and registers its plan and authored Waves.
  Even an empty checkout appears in `lf work ls --all` and `repositories.get`
  without starting a Session or Run.
- **Moving a checkout** keeps its Work history. In either mode, Desktop and
  Mobile offer **Reconnect** when the Machine finds the checkout's Git locator
  directly under `repo_root`. **Reconnect** and **Locate…** update an existing
  entry in `repositories.paths` and add one only in manual mode. **Add repo**
  always saves the new path explicitly.
- **Removal** drops the explicit entry. Folder discovery can still list a
  live checkout. Removing a missing checkout also records that choice in
  the Machine's local store so the missing notice clears. Neither locating
  nor removing a missing checkout creates a `repositories:` section if absent.
  Files, Workspaces and Work history stay intact.

## Loopflow history retention

```bash
lf config set --global history.retention_days 30   # keep Loopflow history and captures for 30 days
# /Users/you/.lf/config.yaml: history.retention_days saved

lf config set --global history.retention_days 0    # keep Loopflow history and captures forever
lf config unset --global history.retention_days    # return to the 90-day default
```

```yaml
# ~/.lf/config.yaml
history:
  retention_days: 30
```

Set `history.retention_days` in `~/.lf/config.yaml` on each Machine. Changes
take effect on the next read. The default is 90 days. Zero disables expiry.

The server applies this window hourly to Session history in `history.db`,
legacy observations in `loopflow.db`, captures in `$LF_HOME/runs/` and
`$LF_HOME/machines/*/runs/`, and retained review pages in `$LF_HOME/review/`.
It keeps turns and hourly spend rollups permanently and protects captures
referenced by live or dormant Sessions. If the policy is unreadable, expiry
pauses and `lf doctor` warns on the `history` check.

[Preview cleanup](troubleshooting.md#disk-filling-up-stale-worktrees-and-branches)
with `lf doctor --disk`. Use `lf doctor --retention` to inspect providers' own
transcript policies.

## Remote work

```bash
lf set machine.tasks '<machine-id>'   # default Machine for new Tasks
lf config set --global machine.public laptop   # optional display name in teammate ownership entries
lf config unset --global machine.public        # make this Machine private again
```

Work launched from your laptop onto a remote Machine carries your laptop's
personal preferences; work started directly on the remote uses the remote's
saved preferences. Credentials never forward automatically; opt in per
variable or home file with `forward.env` and `forward.files`; `forward.agent` lists the Machines `lf --machine` reaches with this Machine's SSH agent forwarded
([Per-run secrets](subscriptions.md#per-run-secrets)). Sign a Machine in with
`lf machine auth login <provider> <machine>`.

`machine.public` is declared only in `~/.lf/config.yaml`. When set, ownership
entries include that display name for teammates; when unset, this Machine stays
private and ownership entries carry only its ID.

### Sign-in approvers

```yaml
# personal global configuration
approvers:
  codex: {chrome: Work}
  github: {command: "my-approver"}
```

`approvers.<provider>` says where `lf machine auth login` sends a provider's
approval page: unset opens the default browser, `chrome` a Chrome profile,
`command` a program that approves on its own. It applies to Codex, GitHub,
Linear, Asana and OpenCode, and is personal to this Machine.
See [Choose who approves](subscriptions.md#choose-who-approves) for the
command's environment.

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

**What happens when Work is renamed?**
Saved settings follow the immutable Work ID through a rename or move. Reusing
a retired name starts a new Work with its own settings.

**What stays in files vs. the database?**
Portable settings declared with `lf set` / `lf config set` (including `--global`
defaults on `My Work` and Work settings) live in SQLite (`work_settings` in
`~/.lf/loopflow.db`) and sync through your hub. YAML files hold committed
repository defaults (`.lf/config.yaml`) and Machine-local settings
(`~/.lf/config.yaml`, `.lf/config.local.yaml` — hub, paths, `repositories`,
Chrome, `machine.jobs`, `machine.public`, `session.*`, `history.*`, pools, rentals,
approvers). The personal file also supplies [global defaults](#which-value-wins).
SQLite (`~/.lf/loopflow.db`, `~/.lf/history.db`) also holds live state, Tasks,
work memory, Sessions, turns, and usage rollups. Desktop pane layouts live
locally on each Mac.

Next: [Native authentication](subscriptions.md) · [Security](security.md).
