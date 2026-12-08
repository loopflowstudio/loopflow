# Orchestration

You've launched a Skill and a Flow. This page makes them yours: which agent
runs each step, which machine runs the Flow, how a Task moves from idea to
landed PR, and how an agent can draft an ephemeral Flow for a single Run.

Loopflow ships reasonable Flows for software engineering, and they are
templates. Copy one with `lf flow customize feature`, change it, or write down
the way you work in `.lf/flows/` and share it.

`lf flow` inspects and customizes Flow definitions (`list`, `show`,
`customize`). `lf flow <name>` is shorthand for `lf flow show <name>` and
never starts a Run. `lf run` owns every execution verb (`lf run`, `ls`,
`status`, `pause`, `resume`, `answer`).

## Skills

A Skill is one job in Markdown: `design` plans, `implement` builds, `compress`
simplifies, `qa` verifies. Chain Skills in a Flow rather than cramming
everything into one prompt; steps pass work through Git commits and notes in
the scratch directory.

### Extend or replace a Skill

```bash
lf skill customize pr-message    # creates .lf/skills/pr-message.md extending lf:pr-message
lf skill customize qa --full     # copies the full builtin text to replace it
lf list skill                    # shows which Skills extend or replace others
```

Extending a builtin lets you add repo-specific instructions while still
receiving upstream improvements to the builtin:

```markdown
<!-- .lf/skills/qa.md -->
---
extends: lf:qa
---
## In this repository

Run `make e2e` against the local preview server before finishing.
```

You can also extend another Skill by name to build specialized variants on top
of your repository's version (or the builtin when no repository file overrides
it):

```markdown
<!-- .lf/skills/card-implement.md -->
---
extends: implement
agent: claude:opus
---
## Card rules

Verify every state transition against the spec before committing.
```

Frontmatter merges parent under child (child keys win), and the child's body
appends after the parent's. Use `extends: lf:<name>` to inherit Loopflow's raw
builtin directly and skip any repository overlay; using `extends: <name>` in a
file of the same name also falls through to the builtin. A Skill without
`extends:` replaces the builtin of the same name for everyone on your team.

### Automatic commits per step

When a Skill step edits files in a Flow, Loopflow commits them automatically
(and pushes on non-default branches):

```text
lf implement: Count retries per Task

The board read attempts from the wrong row.
```

The `commit-message` Skill writes commit messages (and `pr-message` writes PR
copy). Route them to a fast, cheap model:

```bash
lf config set --global skill.commit-message.default_agent claude:haiku
```

Using `default_agent` keeps your `agents` failover list behind it if Haiku is
unavailable. A Run’s `-a` selects its workers. Its automatic commit uses
the `commit-message` route on that Machine. Run the same helper manually
with `lf commit --step implement`.

Both writers get every changed path, its line counts (or a binary marker),
and a command to read one file’s patch. Patches under 15,000 tokens appear
in full. For larger changes, the writer chooses which files to inspect. It
can read a ten-line retry even when a 200 KB generated file comes first.

## Pick the agent per Skill or Flow step

Specify `agent:` (pinned) or `default_agent:` (with failover) in Skill
frontmatter, Flow steps, or config:

```markdown
<!-- .lf/skills/audit.md -->
---
agent: codex
context:
  docs: [scripts/testing.md]
---
Audit auth changes on this branch. Fix missing validation and untested paths.
```

```yaml
# .lf/flows/ship-api.yaml
- step: {name: implement, agent: claude:opus}
- audit                         # runs on Codex per its frontmatter
- cmd: land
```

- `agent:` pins the harness (and model, if named).
- `default_agent:` sets the preferred starting point while letting headless
  steps fail over through your [`agents`](config.md#keep-going-when-a-provider-runs-out)
  list on usage limits or unavailable models.
- Passing `-a <harness>` to `lf run` overrides every step in that Run
  (including nested Flows and routers) without affecting unrelated child Tasks.
- `context.docs` in Skill frontmatter attaches extra files whenever that Skill
  runs.

See [Configuration](config.md) for the full precedence rules across personal,
repository, Work, Skill, and step settings, or run bare `lf config` to inspect
per-Skill spend and edit routing in one matrix.

## Compose Flows, loops, and branches

Start a Run from your terminal or on another Machine.

```bash
lf run LOO-12 ship-api                   # run a named Flow on a Task
lf -b run LOO-12 ship-api                # follow recommendations through checkpoints
lf --machine mini -b run LOO-12 ship-api # run on a remote Machine
lf run standalone ship-api --context --json            # preview first step's context without launching
```

**One Flow directory per repository.** New repositories store Flows in
`.lf/flows/`. While an unmigrated repository still has `.lf/graphs/`, Loopflow
reads exclusively from `.lf/graphs/` and ignores `.lf/flows/` (never merging
both). Once `.lf/graphs/` is moved (`git mv .lf/graphs .lf/flows`), `.lf/flows/`
becomes the Flow directory. `lf flow list` prints which directory it read, and
`lf flow customize` refuses in an unmigrated repository with the `git mv`
command.

Mix Skills and mechanical `cmd:` steps:

```yaml
# deliver (builtin)
- reflect                     # folds your feedback from this Task into skill edits
- cmd: land                   # syncs, arms auto-merge, and repairs CI until merged
```

### Loops (`loop:`)

A `loop:` block repeats when its deciding Skill returns `iterate`. A trailing
checkpoint lets you review that decision before the next pass. The built-in
`build` Flow puts implementation in an inner loop so the outer loop reviews
the whole change.

```yaml
# build (builtin)
- loop:
    - loop:
        - cmd: sync
        - implement        # decides: another planned pass (iterate) or ready for review (advance)
    - concept-review       # reviews built area, updates plan targets, decides advance|iterate|blocked
- compress                 # simplify what the branch touched
- qa                       # exercise the real change end to end
- review-and-publish
```

Any Skill can be the deciding step of a loop: it returns `advance`, `iterate`
(with direction), or `blocked` (with a reason).

During a Run, each `iterate` launches the loop’s Skills again in fresh conversations.
For work that needs several passes, `kickoff` groups it into 2–4 substantial
end-to-end passes, aiming for no more than 5. Within a pass, `implement` keeps
building while the next item is the same kind of work, and stops cleanly rather
than starting another pass when context is already heavy. Before iterating, it
collapses the finished pass in `.lf/scratch/plan.md` to one line with its commit and
names the next pass; if a counterexample breaks the plan, it notes what broke
and advances so review can replan.

`concept-review` simplifies and decides the outer loop: it judges the work
against real use, writes `.lf/scratch/concept-review.html`, and updates
`.lf/scratch/plan.md` directly (no separate scribe step). A speculative failure
case is a note, not a fix. A finding goes under `## Review targets` only when it
blocks the intended outcome, contradicts recorded direction, or shows the model
wrong in the area; everything else goes under `## Deferred findings`, where
`ship-review` puts it in front of a person. The outer loop advances once the
intended outcome and all `## Review targets` hold.

Aim for one diff a person can review in a sitting. Around 2,000 lines of
non-test change is a soft ceiling.

The deciding step sees which pass it is on and how many steps the loop
repeats, including the decision itself.

```text
Decision pass 3. Iterating repeats 2 steps, back to sync.
```

The Skill's rule for the case takes precedence. By default, the decider
iterates for a substantial next pass, even past five, and stops as `blocked`
if passes fail to converge, the last pass made no progress, a failure repeats
with nothing learned, or input is missing. `lf work show` shows the reason.
If the step succeeds and the Run then fails, `lf run status <run-id>` shows the
Run error.

### Docs-first (`write-docs`) and QA playbooks (`.lf/qa/`)

- **`write-docs`** updates your actual README, guides, or reference docs right
  after planning so you can read and edit what is being built while
  implementation runs (in Loopflow Desktop, the edited files open in the Files
  pane automatically; elsewhere, their paths are printed in the conversation).
- **`qa`** maintains repo-local verification playbooks under `.lf/qa/`, one
  file per surface. The first line of each file states when to read it, so runs
  open only the playbooks relevant to their diff, and update them when a
  surface changes.

### Conditional routing (`xor:`)

`xor:` picks exactly one branch based on a router Skill's `{"path": "NAME"}`
output (an empty branch exits cleanly):

```yaml
- qa
- xor:
    router: triage
    paths:
      repair:
        flow: code
        description: "Reproduced defects within the change need repair"
      silence:
        description: "No actionable defect in the supplied change"
```

### Optimization loops (`optimize`)

```bash
lf run LOO-12 optimize
```

`optimize` measures a baseline, plans one change, implements it, and keeps or
reverts based on the measurement until no clear improvement remains, then
compresses and re-measures. Compose it with `deliver` to ship the win:

```yaml
# .lf/flows/speed-up.yaml
- flow: optimize
- flow: deliver
```

(`- graph:` remains a compatible alias for `- flow:`.)

## Where a person takes part

```bash
lf work create "Compare two layouts for the Task list"
lf run <ID> feature
```

`explore` runs first, on its configured agent, which can differ from the one
you talk to in the Task conversation. When it finishes, the Run reaches a
**checkpoint**. Find it with `lf machine ready` and open the Task conversation
with `lf session attach --work <ID>`. It links to the layouts in
`.lf/scratch/explore.html`, recommends one and presents numbered questions.
Ask why a layout was recommended and the Run stays parked. Reply “Use the
compact layout and keep the keyboard shortcuts” and planning starts with
that choice. To take the recommendation as written, answer the checkpoint or
run `lf run <ID>`.

Put `- checkpoint` (or `- breakpoint`, its compatible alias) where you want a
Run to stop and wait for a reply before continuing. The builtin `feature` Flow
has two such stops.

```yaml
# feature (builtin)
- step: explore
- checkpoint
- flow: plan
- loop:
    - flow: build
    - step: ship-review
    - checkpoint          # review the PR before delivery
- flow: deliver
```

A checkpoint's `question` is its name (or the preceding step's name when
unnamed), and its one option is `continue`. `lf machine ready` lists
checkpoints waiting for you across this Machine and every live registered
Machine, with the exact command that answers each:

```bash
lf run answer <run_step_id> --generation <generation> continue --work <ID>
```

Passing `--work <ID>` uses the Work route in this Machine's plan to reach the
Machine running it. Omitting `--work` answers a checkpoint in this Machine's
local store.

An answer's `value` (`continue`, or a loop decision: `advance`, `iterate`,
`blocked`) is recorded on the step. It does not select an `xor:` branch.

**Who receives a checkpoint.** `lf work open <ID>` and `lf work close <ID>`
set `WorkExecution.watching` on the Machine running the Work. With `--json`,
both commands return the updated `WorkExecution`. The Machine determines the
checkpoint's addressee when it reads or answers the stop.

- Watched Work addresses checkpoints to you. `lf machine ready` includes those
  checkpoints when the Work's status is `ready`.
- With `watching: false`, the Machine looks for the nearest watched ancestor
  with an unfinished primary Session here and sends it a single notice steer.
  The checkpoint falls back to you when there is no such Session.
- Opening a child redirects any waiting checkpoint to you immediately. A late
  reply from the previously addressed Session receives `conflict`.

Replies check `(run_step_id, generation)` atomically so two clients racing on
the same checkpoint cannot advance the Run twice: one receives `accepted` and
advances the cursor; the other receives `already_answered` with the winning
`answer` (`answered_at`, `answered_value`, `answered_from` naming the Machine
that answered, and `answered_by`). In `run.get`, each `RunStep.stop` is typed
(`{"kind": "checkpoint", ...}` or `{"kind": "external_wait", ...}`). In Run detail
and `machine.state`, a `Checkpoint` carries `run_id`, `work_id`, and a nullable
`answer`. Completing or abandoning Work
closes any waiting stop (`Interrupted` in `lf run status`); reopening opens a
fresh waiting step with a new `run_step_id`, so a delayed reply from before
completion returns `conflict`.

After `ship-review`, the conversation links to `.lf/scratch/ship-review.html`
and explains what ships and what was left out. If the worker recommends
delivery, you can still reply “Fix keyboard focus first.” The build loop
runs again with that feedback. Open the review with
`lf page open .lf/scratch/ship-review.html` or in Desktop Files, then use
`⌘↩` to send your choices to the Task. If a worker reports that it is
blocked, the reason stays visible until you resolve it. Delivery merges the
PR and completes the Task.

The built-in `research` Flow uses `step: research` to select the Skill with
the same name as the Flow. It runs once per pass. To repeat the investigation
with new direction, include the decision and your reply:

```bash
lf run LOO-12 --decision iterate --reason "Compare keyboard use"
```

The Task conversation includes `--at-arrival` when it continues a review.
A reply from an earlier visit leaves the current visit available.

To give a checkpoint a name, write `- checkpoint: layout-choice`.
`lf run <ID> --from layout-choice` goes directly to that marker.
`lf run <ID> --from explore` runs the Skill again. A jump straight to
a checkpoint shows where continuing will take you. In an existing repository
Flow, legacy `interactive: explore` still compiles as `explore` followed by
a checkpoint (prefer the two-line `- explore` / `- checkpoint` form in new
Flows). A Run already in progress finishes in the Flow captured when it
started; its recorded step numbers stay the same in history.

Inspect and manage Runs with `lf run`. The list shows one row per Run, newest
admission first. Its IDs work with `lf run status`, even after a Run continues
past a checkpoint. Pass the last ID as `--after <run-id>` to read the next
page with the same filters.

```bash
lf run ls                                 # recent and active Runs
lf run ls LOO-12                          # Runs for one Work
lf run status <run-id>                    # inspect a saved or live Run
lf run pause LOO-12                       # hold the Run and keep the conversation open
lf run pause --stop LOO-12                # stop the current Run so another can start
lf run resume LOO-12                      # continue the primary Run (alias for `lf run LOO-12`)
```

### Ephemeral Flows and primary Runs

Any agent or person can draft a one-off Flow for a single Run without adding a
file to `.lf/flows/`. Write a YAML file in `.lf/scratch/` (or pass inline YAML)
and admit it with `--flow`:

```bash
cat > .lf/scratch/migrate-flow.yaml <<'EOF'
- cmd: help work
- checkpoint: approve
- cmd: help ws
EOF

lf run LOO-12 --flow .lf/scratch/migrate-flow.yaml --request-id mig-1 --json
```

When the Run reaches `approve`, `lf machine ready` lists the parked checkpoint
and its generation if it is addressed to you:

```bash
lf machine ready --json
lf run answer <run_step_id> --generation <generation> continue --json
# {"kind": "accepted", ...}
```

A Run freezes either a named repository/builtin Flow (`flow.kind = "named"`)
or an ephemeral Flow (`flow.kind = "ephemeral"`). `--flow <path-or-yaml>` reads
an existing YAML file path or parses inline YAML directly through the same Flow
compiler, resolves its Skills in the Workspace checkout, and freezes the
compiled definition onto the Run at admission — so recovery and Machine moves
never re-read `.lf/scratch/migrate-flow.yaml`. `lf run status <run-id> --json`
(`run.get`) shows it as `{"kind": "ephemeral", "compiled": …}`. Reaching the end
of an ephemeral Flow finishes the Run without completing the Work. A primary
Run of a named Flow still requests Work completion when it reaches the end.
Pass `--request-id` to retry admission and recover the same Run ID (on the
socket, `run.admit` carries `request_id` in the operation body with a `null`
envelope `request_id` and selects Flows through `flow: {"kind": "named", ...} |
{"kind": "inline", ...}`). Replaying a completed `request_id` after the Run was
replaced or its Workspace retired returns the live `Ended` reading (with
`workspace.ended_at` when retired) instead of `outcome_unknown`. A second answer
for an already answered checkpoint returns `already_answered` with the winning
answer.

At most one live primary Run holds a Workspace at a time — including while
waiting at a checkpoint or recovering after a carrier exit — until it ends,
fails, or is explicitly replaced. Admitting a second concurrent primary Run on
the same Workspace fails with `conflict` naming the active `run_id`. Non-primary
Runs started with `lf run standalone <flow>` run beside the primary Run
without moving its cursor. Continue a parked standalone Run with
`lf run continue <process-id>`, using the exact handle printed at the checkpoint.
`lf run status` accepts that handle as well as the stable Run ID.

### Build and customize review pages

Review skills (`ship-review`, `explore`, `concept-review`, `qa`, `demo`,
`arch-map`, `arch-review`, `surface-map`, `surface-review`, `tech-review`)
write body-only HTML fragments under `.lf/scratch/<name>.page.html` and compile
them into self-contained pages with `lf page build`:

```html
<!-- .lf/scratch/ship-review.page.html -->
<h1>Retry budget per Task</h1>

<h2>How it works</h2>
<lf-diff path="src/retry.rs" lines="40-68">
  <lf-note line="52">Counts attempts per Task ID rather than per process.</lf-note>
</lf-diff>

<h2>Findings</h2>
<lf-component name="decision" id="f1" title="Cap retry log growth" recommendation="File Task">
  <p>Long-running Tasks append one row per backoff tick without pruning.</p>
</lf-component>

<button data-lf='{"kind":"task.create","title":"Prune retry log rows"}'>File Task now</button>

<div data-question="q1" data-label="Rented Machine retry default">
  <p>1. Keep the 3-attempt default for rented Machines?</p>
  <textarea></textarea>
</div>
```

```bash
lf page build .lf/scratch/ship-review.page.html              # → .lf/scratch/ship-review.html
lf page build .lf/scratch/ship-review.page.html --base main  # override diff base
lf page open .lf/scratch/ship-review.html                    # open in browser or Desktop Files
```

Source files contain body HTML only—no `<html>`, `<head>`, `<style>`, or
`<script>`. `lf page build` wraps the body with the theme CSS, runtime script,
and a `#lf-page` JSON work stamp (work target, checkout, base/head, build hash,
and a `controls` list describing each `data-choice`, `data-multiselect`, and
`data-question` control—including controls emitted by `<lf-component
name="decision">`—so Chat on Mac and iPhone can render inline selectable cards
without parsing HTML; pages built earlier appear as plain links until rebuilt),
and expands:

- `<lf-diff path="…" [lines="40-68"]>`: real hunks from Loopflow's diff engine
  (including untracked files and renames; omit `lines` for every hunk in the
  file). Add `<lf-note line="52">` (new line) or `<lf-note old-line="48">`
  (deleted line) children; readers can toggle line notes off.
- `<lf-file path="…" [lines="1-40"]>`: numbered lines as they stand on disk,
  with optional `<lf-note line="…">` children, for unchanged code.
- `<lf-map [group="node"] [lens-group="lens"]>`: compiler-drawn clickable
  architecture map with wrapping HTML nodes and SVG wires. Each `<lf-node>`
  holds content (`key`, `title`, optional `kicker` and `delta`), each
  `<lf-lens>` (`key`, `label`, optional `caption`) arranges node keys into
  ordered `<lf-tier>` rows left to right, and `<lf-edge from="…" to="…">`
  declares connections (`style="dashed"`, `dir="forward|both|none"`). Two or
  more lenses emit a segmented lens switcher above the stage; a single lens
  renders without one. Cyclic or hub topologies that do not fit tiers can use
  hand-drawn SVG elements with `data-show` and get the same controller and
  build checks.
- `data-panel="group:key"` and `data-show="group:key [group2:key2 …]"`:
  declarative mutually exclusive focus panels. The first `data-panel` in source
  order for each `group` starts visible; all others start hidden. Clicking (or
  pressing `Enter`/`Space` on) any `data-show` element activates its target
  panels (multi-token values jump across groups, such as `data-show="view:map
  node:work"`). Non-default selections sync to the URL hash (`#node:work`,
  `#lens:ux&node:run`), so sibling pages can deep-link directly. Use
  `data-panel-label` to set the note label for a panel. By default the runtime
  uses its first heading.
- `<lf-component name="…">`: expands `.lf/components/<name>/template.html` (and
  optional `style.css`), overriding builtins. Substitutes HTML-escaped
  `{{attr}}` attributes and `<slot>` / `<slot name="…">` children. Built-in
  components are `decision` (`id`, `title`, `recommendation`, body slot) and
  `before-after` (`before` and `after` slots).
- `data-choice`, `data-multiselect`, `data-question`: interactive controls
  included in the `⌘↩` reply.
- `data-lf='<partial JSON>'`: expands partial JSON into a strict Machine
  `Operation` using the build checkout (injecting `directory` and per-click
  `request_id` where needed) and validates it at build time.

Pair `<lf-map>` with `data-panel` inside `.lf-split` (sticky map beside detail
pane) or `.lf-rail-layout` (persistent topic rail beside content pane); pages
using either layout widen from 860 px to 1280 px while standard review pages
stay at 860 px:

```html
<!-- .lf/scratch/arch-map.page.html -->
<div class="lf-split">
  <div class="lf-sticky">
    <lf-map>
      <lf-node key="work" title="Work &amp; Workspace" delta="+3 RPC">Work · Workspace</lf-node>
      <lf-node key="run" title="Flow &amp; Run">Steps · Checkpoints</lf-node>

      <lf-lens key="core" label="Core → Out">
        <lf-tier label="Core">work</lf-tier>
        <lf-tier>run</lf-tier>
      </lf-lens>
      <lf-lens key="ux" label="Experience → In">
        <lf-tier>run</lf-tier>
        <lf-tier>work</lf-tier>
      </lf-lens>

      <lf-edge from="work" to="run"/>
    </lf-map>
  </div>

  <div class="lf-pane">
    <section data-panel="node:work">
      <h2>Work &amp; Workspace</h2>
      <lf-file path="src/work.rs" lines="1-40"></lf-file>
    </section>
    <section data-panel="node:run">
      <h2>Flow &amp; Run</h2>
      <lf-file path="src/run.rs" lines="1-40"></lf-file>
    </section>
  </div>
</div>
```

`lf page build` fails—naming the element and line—on:

- Any missing path in `<lf-diff>`, `<lf-file>`, or `[data-path]`, or any
  `<lf-diff>` path or range not present in the diff.
- Any unknown 7–40 hex commit SHA inside `<code>` (add `data-no-check` to opt
  out), invalid `data-lf` operation, or `<script>`, `<style>`, `<html>`, or
  `<head>` tag.
- Malformed `group:key` syntax, duplicate `data-panel="group:key"`, a
  `data-show` targeting a missing panel, or an unreachable `data-panel`.
  These checks include bindings from `<lf-component>` templates and point
  to the invocation for template-provided bindings.
- Invalid `<lf-map>` structure or topology in any lens: unknown attributes,
  duplicate or unknown node keys, a node missing from or repeated in a lens, an
  empty map or tier, a self-loop or duplicate edge, a `<lf-node>` without a
  matching `data-panel="<group>:<key>"`, a same-tier edge blocked by an
  intervening node, crossing adjacent-tier edges (reporting both edges and the
  tier to reorder), or a skip-tier edge that cannot share an outer column
  within two non-interleaving gutter lanes per side.

Customize review pages for your repository without forking builtins:

- **Theme:** add `.lf/theme.css` setting CSS custom properties for light and
  dark modes; `lf page build` uses it in place of the built-in theme.
- **Components:** add `.lf/components/<name>/template.html` (and optional
  `style.css`) to define new `<lf-component>` blocks or override `decision` /
  `before-after`.
- **Skill rules:** extend a built-in review skill with `extends: lf:ship-review`
  (or `explore`, `concept-review`, `qa`, `demo`, `arch-map`, `arch-review`,
  `surface-map`, `surface-review`, `tech-review`) in `.lf/skills/` to add
  repository-specific sections or checks while keeping the base skill.

Run `lf help page` for the full authoring contract, and see
[Review pages](surfaces.md#review-pages) for how pages behave in browsers,
Desktop, and offline.

### Living architecture maps and batch reviews (`arch-review`)

Review a batch of shipped work (`<base>..HEAD` of the current checkout) in two
stages: first map the changed seams and read the structural diff, then fan out
parallel reviewers into one-by-one discussion topics.

```bash
lf run LOO-42 arch-review
```

The Run parks at a checkpoint with the map open, then parks again with the
topics page open. Continuing past the final checkpoint ends the Flow and
requests completion of the Work.

Run the two Skills directly to review a Work without starting a Run.

```bash
lf arch-map origin/main~38
lf skill arch-review
```

Pass a base to `arch-map`. On a Work with delivered children, it can use the
first parent of their earliest integration commit. Without either, it asks for
a base. The batch ends at the checkout's `HEAD`. To review an older batch,
use a Workspace at that revision because page builds read the working tree.

`arch-map` opens `arch-map.html` and writes the resolved range, structural
changes, and verified documentation drift to `arch-diff.md`.
`arch-review` uses that diff and the map to choose two or three parallel
reviewer jobs. It verifies their findings, opens the ranked topics in
`arch-topics.html`, and links each topic to its map nodes in both directions.
Both Skills write under `.lf/scratch/`. Rebuilding the map clears its topic
links until the next review.

List the contract files to diff first in `.lf/skills/arch-map.md`.

```markdown
---
extends: lf:arch-map
---
## Surface files

- `api/schema.json`
- `db/SCHEMA.md`
- `src/contract/`
```

### Public interface maps and reviews (`surface-review`)

Audit a repository's living public interface at `HEAD`—a CLI, HTTP or RPC API,
or GUI—without needing a diff base. These are the interfaces a repository
exposes to callers, distinct from the host surfaces (Desktop, browsers, Rex,
tmux) where Loopflow itself opens in [Surfaces](surfaces.md).

```bash
lf run LOO-42 surface-review
```

The Run builds `.lf/scratch/surface-map.html` and
`.lf/scratch/surface-inventory.md`, parks at a checkpoint with the map open,
and then fans out three parallel read-only reviewers into ranked discussion
topics before parking a second time. Continuing past the final checkpoint ends
the Flow and requests completion of the Work.

Run the two Skills directly to inspect a surface without starting a Run:

```bash
lf surface-map cli
lf skill surface-review
```

`surface-map` maps the whole living interface at the checkout's `HEAD`. It
writes `.lf/scratch/surface-map.html` with two `<lf-map>` lenses (**Surface
Structure** and **Who Calls It**), static `delta` badges showing per-node
weight or pressure behind a show/hide toggle, and `<lf-file>` definition
excerpts. Alongside the map it writes `.lf/scratch/surface-inventory.md`
(headed `> Surface: <surface> @ <head-sha>`) with machine-verified counts
cross-checked against `HEAD` source and verified doc or help drift.

`surface-review` verifies that `surface-inventory.md` and
`surface-map.page.html` describe the same snapshot at `HEAD`, then launches
three parallel headless reviewers—**Grammarian** (naming, verbs, flag and schema consistency),
**Journeys** (end-to-end tasks, surprises, missing escape hatches), and
**Boundaries** (ownership across interfaces, thin vs. leaky adapters)—with
instructions to use read-only probes, skip builds, and write only their own
reports. It verifies their citations, opens the ranked topics in
`.lf/scratch/surface-topics.html`, and links topics and
map nodes in both directions. Rebuilding the map clears its topic links until
the next review.

Declare a repository's public surfaces, definition files, read-only probes, and
caller or doc boundaries in `.lf/skills/surface-map.md`:

```markdown
---
extends: lf:surface-map
---
## Public surfaces

- **CLI** (`cli`): definitions in `src/cli/mod.rs`; probe `mycli help --all --json` (cross-checked against `HEAD`); docs in `docs/cli.md`
- **HTTP API** (`api`): schema in `openapi.json`, handlers in `src/http/`; docs in `docs/api.md`
```

When a repository declares multiple surfaces and none is named, `surface-map`
checks `.lf/scratch/arch-diff.md` for `HEAD` first and picks the surface(s)
touched by that batch. If there is no matching batch or no public interface
moved, it maps the surface(s) relevant to the current Work, all declared
surfaces when they fit in one map, or the primary surface. The inventory names
any omitted interfaces.

### Unified technical reviews (`tech-review`)

Review internal architecture seams (`<base>..HEAD`) and public interfaces
(`HEAD`) together when a batch shifts both backend contracts and external APIs:

```bash
lf run LOO-42 tech-review
```

`tech-review` runs `arch-map` and then `surface-map` before parking once at
`after-maps` with both `.lf/scratch/arch-map.html` and
`.lf/scratch/surface-map.html` ready. Because `arch-diff.md` already exists for
`HEAD`, `surface-map` selects the batch-touched public surface(s), notes
batch-touched nodes in their detail panes while keeping static `delta` weight
badges, and links directly to `arch-map.html`.

Continuing past `after-maps` runs the `tech-review` Skill: one parallel wave of
read-only reviewers covering both changed internal seams and affected public
interfaces. Decisions that span a backend seam and a public verb or RPC merge
into a single ranked `.lf/scratch/tech-topics.html` bidirectionally linked into
both `arch-map.html` and `surface-map.html`, then the Run parks at its final
checkpoint so every choice travels in one `⌘↩` reply.

On a Work without delivered children, supply an explicit base for `arch-map`—or
run the three Skills directly:

```bash
lf run LOO-42 tech-review --reason "base origin/main~38"
```

```bash
lf arch-map origin/main~38
lf surface-map
lf skill tech-review
```

If `arch-diff.md` is missing or either map's recorded `HEAD` SHA is stale,
`tech-review` names the map that needs to run first (for example,
`lf run LOO-42 --from arch-map --reason "base <sha>"`). If the batch touched a
declared public surface not covered by `surface-inventory.md`, `tech-review`
flags that gap explicitly instead of skipping it.

### Built-in Flows

```bash
lf run LOO-13 quick         # builds from the brief, runs qa, and lands when CI passes
```

| Flow | What it does |
|---|---|
| `feature` | Choose a direction after `explore`, then review the built change after `ship-review` |
| `code` | Same as `feature`, starting at `plan` (default when no Flow is configured) |
| `quick` | loop(`sync` → `implement`) → `qa` → `land` |
| `pursue` | `plan` then `build` from request to published PR |
| `research` | Review the findings after each research pass and decide whether to investigate further |
| `optimize` | Iterative measure → change → keep/revert loop |
| `arch-review` | Park at the architecture map and structural diff (`arch-map`), then park again at the discussion topics (`arch-review`). Continuing past the final checkpoint requests Work completion. |
| `surface-review` | Park at the living public-interface map and inventory at `HEAD` (`surface-map`), then park again at the discussion topics (`surface-review`). Continuing past the final checkpoint requests Work completion. |
| `tech-review` | Build `arch-map` (`<base>..HEAD`) and `surface-map` (`HEAD`), park once at `after-maps`, then park again at unified discussion topics (`tech-review`) linked into both maps. Continuing past the final checkpoint requests Work completion. |

`quick` takes a small, clear change straight from the brief to a merged PR with
no checkpoint. Desktop's Start menu marks it **merges without asking**, and
`lf work auto off <ID>` still pauses before `land`. A brief bigger than one
bounded change stops `quick` at `implement`, blocked, before anything is built.

Copy any builtin to customize it for your team:

```bash
lf flow customize feature                # writes .lf/flows/feature.yaml
lf flow show feature                     # inspect the resolved Flow definition
```

### Describe a Flow

```yaml
# .lf/flows/ship-api.yaml
description: Build the endpoint, audit it, then deliver.
steps:
- implement
- audit
- demo
- checkpoint
- flow: deliver
```

```console
$ lf flow list
# reading .lf/flows/
code       Build and deliver. You review the change before it merges.
my-flow
ship-api   Build the endpoint, audit it, then deliver.
```

`description:` is one line saying what running the Flow gets you. Desktop's
Start menu shows it beside the Flow's name and counts its checkpoints. A Flow
written as a bare list still runs and appears under **More ›**.

This command shows the compiled step structure, including checkpoints in
composed Flows and branches:

```bash
lf flow list --json | jq '.[] | select(.name=="code") | .workflow'
```

A Flow whose definition cannot load has a null `workflow`.

### Auto

Auto is a setting on the Task: on, off, or never set. Flows without checkpoints
run straight to `ended` without needing auto. While auto is on, the Run follows
each worker’s proposed continuation through checkpoints (using the same atomic
reply path) and may merge the PR. Turning on **Auto** in Desktop also starts
the Task.

```bash
lf work auto on LOO-12              # continue through checkpoints and allow merge
lf work show LOO-12                 # LOO-12  moving · auto: on by Maya, Nov 18 09:04
lf work auto off LOO-12             # LOO-12: auto off
```

- Turn auto on while `build` runs and the Run takes the recommendation
  when it reaches the checkpoint after `ship-review`.
- `lf work auto off` kills nothing. The Run waits at its next checkpoint,
  or before a merging step (`lf land`, `lf pr arm`, `pr-land`): "Waiting at pr
  land: auto is off (Maya). `lf work auto on INF-1` lands it." Auto-merge that
  Loopflow armed is disarmed.
- Off stands: only `lf work auto on` turns it back on; an `auto: on` in
  configuration never does. `lf -b run` crosses checkpoints for that invocation only.
  With auto off it still waits at the landing step.
- Never set, a Run that reaches a merging step lands; `lf run` says so on
  its `merges:` line. A failing Run leaves auto alone.
- Reopening a Task clears auto.

### Failure and retries

- A failed step is tried again, up to three attempts, starting at that step (earlier steps stay done).
  Pre-launch failures (such as a missing harness CLI) fail immediately so you
  can fix them and run `lf run`.
- If a headless OpenCode or Pi agent asks a question, the Run stops and prints
  it; answer with `lf steer LOO-12 "…"` and continue with `lf run LOO-12`.

| Task state | Meaning |
|---|---|
| `unstarted` | No Workspace yet |
| `idle` | Checked out and ready to run, stopped, or paused by [`lf run pause`](work.md#pause-a-task) |
| `active` | Needs attention, including a Task parked at a checkpoint |
| `moving` | Run executing, whatever the auto setting |
| `done` / `abandoned` | Completed / dropped |

## Run Tasks on pools or rented machines

```bash
lf run LOO-12 --pool lab --rent code --quote   # preview placement and max cost
lf run LOO-12 --pool lab --rent code           # run on the least-loaded `lab` box or rent from `code`
```

Commit and push Flow and Skill changes before starting a Task on another
Machine. A new Workspace reads definitions from the commit it will hold.
Each unfinished Task occupies one pool slot, including while it waits for
review. A rented run copies its Sessions and Run history home before the
box is returned. For slot sizing and failed launches, see [Machines](ops.md#machines).

## Work briefs

Save an area's operating brief with `lf work update <area> --description -`
and pipe in Markdown. The area conversation and its descendants inherit it.

Next: [Troubleshooting](troubleshooting.md): what survives crashes and how to
diagnose anything that stops.
