# Orchestration

You've launched a Skill and a Flow. This page makes them yours: which agent
runs each step, which machine runs the Flow, how a Task moves from idea to
landed PR, and how an agent can draft an ephemeral Flow for a single Run.

Loopflow ships reasonable Flows for software engineering, and they are
templates. Copy one with `lf flow customize feature`, change it, or write down
the way you work in `.lf/flows/` and share it.

`lf skill` and `lf flow` share the same four verbs (`ls`, `show`,
`customize`, `run`); bare `lf <name>` also runs any Skill or Flow directly.
`lf run` owns Task Run lifecycle (`start`, `ls`, `show`, `pause`, `answer`).

## Skills

A Skill is one job in Markdown: `design` plans, `implement` builds, `compress`
simplifies, `qa` verifies. Chain Skills in a Flow rather than cramming
everything into one prompt; steps pass work through Git commits and notes in
the scratch directory.

### Extend or replace a Skill

```bash
lf skill customize pr-message    # creates .lf/skills/pr-message.md extending lf:pr-message
lf skill customize qa --full     # copies the full builtin text to replace it
lf skill ls                      # shows which Skills extend or replace others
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
Direct builtin extensions also keep following upstream builtin updates during
[in-flight Runs](#what-a-run-freezes), while your file's own frontmatter and
addendum stay fixed from admission.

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
lf --machine mini -b run LOO-12 ship-api          # run on a remote Machine
lf --explain flow run ship-api --json    # preview resolved Work, checkout, and target without launching
```

**One Flow directory per repository.** New repositories store Flows in
`.lf/flows/`. While an unmigrated repository still has `.lf/graphs/`, Loopflow
reads exclusively from `.lf/graphs/` and ignores `.lf/flows/` (never merging
both). Once `.lf/graphs/` is moved (`git mv .lf/graphs .lf/flows`), `.lf/flows/`
becomes the Flow directory. `lf flow ls` prints which directory it read, and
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
```

`build` (and `pursue`, which runs `plan` then `build`) leaves commits on the
branch without opening a PR, so a calling Flow decides whether to publish,
review, iterate, or land.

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
`review-and-publish` and `ship-review` fix clear small items in place (typos,
missed callsites, formatting). `ship-review` surfaces larger follow-ups as
decision cards.
The outer loop advances once the intended outcome and all `## Review targets`
hold.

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
If the step succeeds and the Run then fails, `lf run show <run-id>` shows the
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
**checkpoint**. Find it with `lf ready` and open the Task conversation
with `lf resume <ID>`. It links to the layouts in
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
    - review-and-publish
    - step: ship-review
    - checkpoint          # review the PR before delivery
- flow: deliver
```

A checkpoint's `question` is its name (or the preceding step's name when
unnamed), and its one option is `continue`. `lf ready`
lists checkpoints waiting for you across this Machine and every live registered
Machine, with a compact copyable answer command and `lf work show` hint:

```bash
lf run <ID>                                                # continue whatever stop waits now
lf run <ID> --generation <n>                               # only the stop you reviewed, as `lf ready` prints it
lf run <run-id>@<n> --decision iterate --reason "Try B"    # choose a loop's next move with direction
```

Plain `lf run <ID>` continues the current stop. To answer only the checkpoint
you reviewed, use `<ID> --generation <n>` for a Work (or `--generation <n>`
inside a Task checkout) or `<run-id>@<n>` for one Run. These replies route to
the Machine running the Work and do not combine with `--from` or `-b`. Pass
`--reason <TEXT|->` on any of those forms to send direction or Review page
control lines in the same command. `--reason -` reads from stdin and rejects
empty or whitespace-only input before advancing the checkpoint. Use
`lf steer <ID>` when you want to direct running or paused Work without
answering a checkpoint.

An answer's `value` (`continue`, or a loop decision: `advance`, `iterate`,
`blocked`) is recorded on the step. It does not select an `xor:` branch.

**Who receives a checkpoint.** `lf attend <ID>` and `lf unattend <ID>`
(`lf work attend` / `lf work unattend`) set `WorkExecution.attended` on the
Machine running the Work. With `--json`, both commands return the updated
`WorkExecution`. The Machine determines the checkpoint's addressee when it
reads or answers the stop.

- Attended Work addresses checkpoints to you. `lf ready` includes those
  checkpoints when the Work's status is `waiting`.
- With `attended: false`, the Machine looks for the nearest attended ancestor
  with an unfinished primary Session here and sends it a single notice steer,
  without starting or waking the child's own conversation.
  The checkpoint falls back to you when there is no such Session.
- Unattending Work (`lf unattend <ID>`) also makes any idle, unviewed Task
  conversation eligible for clean dormant shutdown once its turn settles.
- Attending a child redirects any waiting checkpoint to you in `lf ready` and
  notifications immediately. The addressee determines who gets the notice.
  It doesn't restrict who can answer.

**Which checkpoint a reply reaches.** Each Machine counts generations across
all primary Runs of a Work, including replaced Flows. Completing or abandoning
Work interrupts the waiting step. Reopening it creates a new step ID at the
next generation.

```console
$ lf work abandon LOO-12                # closes waiting checkpoint at generation 2
$ lf work reopen LOO-12                 # restores the checkpoint at generation 3
$ lf run LOO-12 --generation 1          # generation 1 was already answered earlier
Already answered continue.
$ lf run LOO-12 --generation 2          # generation 2 closed when LOO-12 was abandoned
Error: Checkpoint step_0000… no longer waits
$ lf run LOO-12 --generation 3          # advances only the reopened checkpoint
Answered continue.
```

Replies check `(run_step_id, generation)` atomically. If two clients answer
the same checkpoint, one gets `accepted` and advances the Run. The other gets
`already_answered` with the winning answer (`answered_at`, `answered_value`,
`answered_from` naming the Machine, and `answered_by`).

`lf run show <run-id>` prints each checkpoint's step ID, generation, and
recorded answer. In `run.show`, a `RunStep.stop` is a `checkpoint` or an
`external_wait`. In `lf run show <run-id> --json` and `lf machine state --json`,
a `Checkpoint` carries `run_id`, `work_id`, a nullable `answer`, and `page_path`.
The path is relative to the Run’s checkout, or `null` if the preceding step
showed no [review page](surfaces.md#review-pages).

Older stores keep existing step IDs, generations, and receipts. If a generation
matches multiple checkpoints in the named Run or Work, `lf run` stops and
prints an inspection command. If one match still waits, it also prints
`lf run <step-id> --generation <n>` (equivalently, `lf run <step-id>@<n>`).
For another Machine, the inspection command includes `--machine <machine-id>`
and the reply includes `--work <work-id>`.

Before building `.lf/scratch/ship-review.html`, `ship-review` fixes small,
clear improvements on the branch (such as a release-note typo or missed
callsite that ships without another `concept-review` or `qa`) and refreshes the
PR; if the PR should not ship without a larger fix, it writes
`## Review targets` into `.lf/scratch/plan.md` and recommends `iterate`. After
`ship-review`, the conversation links to `.lf/scratch/ship-review.html`,
summarizing what ships, any in-place fixes, and decision cards (`File Task` or
`Drop`) for real scope or trade-off calls (click `Fix here` on a card to pull
one into the PR). If the worker recommends delivery, you can still reply “Fix
keyboard focus first.” The build loop runs again with that feedback. Open the
review with `lf page show .lf/scratch/ship-review.html`,
then use `⌘↩` to send your choices to the Task. If a worker reports that it is
blocked, the reason stays visible until you resolve it. Delivery merges the
PR and completes the Task.

The built-in `research` Flow uses `step: research` to select the Skill with
the same name as the Flow. It runs once per pass. To repeat the investigation
with new direction, include the decision and your reply:

```console
$ lf run LOO-12 --generation 1 --decision iterate --reason "Compare keyboard use"
Answered iterate.
```

The Task conversation uses the same `--generation <n>` command from its
handoff when it continues a review. An accepted answer prints `Answered <value>.`
Any next step runs in the background. Replaying an earlier
generation prints `Already answered <value>.` and leaves any later visit
waiting.

To give a checkpoint a name, write `- checkpoint: layout-choice`.
`lf run <ID> --from layout-choice` goes directly to that marker.
`lf run <ID> --from explore` runs the Skill again. A jump straight to
a checkpoint shows where continuing will take you. In an existing repository
Flow, legacy `interactive: explore` still compiles as `explore` followed by
a checkpoint (prefer the two-line `- explore` / `- checkpoint` form in new
Flows). A Run already in progress finishes in the Flow captured when it
started; its recorded step numbers stay the same in history.

Inspect and manage Runs with `lf run`. The list shows one row per Run, newest
admission first. Its IDs work with `lf run show` and `lf run pause`, even after
a Run continues past a checkpoint. Pass `--limit <n>` to cap rows or the last
ID as `--after <run-id>` to read the next page with the same filters.

```bash
lf run ls                                 # recent and active Runs
lf run ls --work LOO-12 --current         # current Run for one Work
lf run show <run-id>                      # inspect a saved or live Run
lf run pause <run-id>                     # hold the Run and keep the conversation open
lf run pause <run-id> --stop              # stop the current Run so another can start
lf run LOO-12                             # continue the primary Run (`lf run start LOO-12`)
```

### Answer Review page controls

When `lf ready` shows a page path, run `lf work show <ID>` on the Machine
running the Work. Add `--machine <machine>` for another Machine. Plain output
lists unanswered controls for checkpoints addressed to you or to a Session.

```console
$ lf work show API-12
API-12 · Retry budget
Waiting for your reply at ship-review.
  Run run_8f2a
  Workspace you/api-12 · /Users/you/.lf/workspaces/repo/api-12
  Waiting checkpoint · ship-review
    page: .lf/scratch/ship-review.html
    Open review controls — pass chosen lines with `--reason - <<'EOF'` on `lf run`:
      `.lf/scratch/ship-review.html` § f1: Fix here
      `.lf/scratch/ship-review.html` § f1: File Task
      `.lf/scratch/ship-review.html` § areas: UI, Store, CLI
      `.lf/scratch/ship-review.html` § why: <answer on this line>
    lf run API-12 --generation 1
```

Copy one line per choice, trim each multiselect to your picks, and replace
each question placeholder with a one-line answer. Put any rationale on a
separate line. Append `--reason -` to the printed command to answer and
continue. Quoting `'EOF'` preserves the backticks.

```console
$ lf run API-12 --generation 1 --reason - <<'EOF'
`.lf/scratch/ship-review.html` § f1: File Task
`.lf/scratch/ship-review.html` § areas: UI, Store
`.lf/scratch/ship-review.html` § why: Keep retained answers complete.
EOF
Answered continue.
```

The next step receives the reply once in its handoff. The
[retained page](work.md#review-pages-and-landed-work) shows answers alongside
direct clicks and `lf steer` replies. If another reply wins the race,
`--generation <n>` and `<run-id>@<n>` return `already_answered` without
saving your reply.

A Task conversation’s handoff prints the same `lf run API-12 --generation 1`
command and lists controls as of arrival. Check `lf work show API-12` for
later answers and pass the remaining choices to
`lf run API-12 --generation 1 --reason -`.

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

When the Run reaches `approve`, `lf ready` lists the parked checkpoint
and its generation if it is addressed to you:

```bash
lf ready --json
lf run <ID> --generation <generation> --json
# {"kind": "accepted", ...}
```

A Run freezes either a named repository/builtin Flow (`flow.kind = "named"`)
or an ephemeral Flow (`flow.kind = "ephemeral"`). `--flow <path-or-yaml>` reads
an existing YAML file path or parses inline YAML directly through the same Flow
compiler, resolves its Skills in the Workspace checkout, and freezes the
compiled definition onto the Run at admission — so recovery and Machine moves
never re-read `.lf/scratch/migrate-flow.yaml`. `lf run show <run-id> --json`
(`run.show`) shows it as `{"kind": "ephemeral", "compiled": …}`. A named primary
Flow requests Work completion at `end` if it includes `land` (`code`, `feature`,
`quick`, `deliver`) or ends at a checkpoint (`research`). Admission checks the
compiled Flow, so a `land` on any XOR path counts even if the Run takes another
path. All other Flows, including ephemeral and publish-only Flows, leave the
Work open. After `lf run <ID> pursue`, you can publish with `lf publish`, land
with `lf run <ID> deliver`, or finish with `lf work complete <ID>`.

Pass `--request-id` to retry admission and recover the same Run ID (on the
socket, `run.admit` carries `creation_id` in the operation body with a `null`
envelope `idempotency_key`, takes `work_id` with no `directory`, and selects
Flows through `flow: {"kind": "named", ...} | {"kind": "inline", ...}`).
Replaying a completed `creation_id` after the Run was
replaced or its Workspace retired returns the live `Ended` reading (with
`workspace.ended_at` when retired) instead of `outcome_unknown`. A second answer
for an already answered checkpoint returns `already_answered` with the winning
answer.

At most one live primary Run holds a Workspace at a time — including while
waiting at a checkpoint or recovering after a crash — until it ends,
fails, or is explicitly replaced. Admitting a second concurrent primary Run on
the same Workspace fails with `conflict` naming the active `run_id`. Standalone
Flows started with `lf flow run <flow>` (or bare `lf <flow>`) run beside any
primary Run without moving its cursor. A standalone Run prints
`lf run <run-id>@1` at its first checkpoint and `lf run <run-id>` on
[failure or interruption](#failure-and-retries). To stop a live standalone
attempt, use `lf run pause <run-id> --stop`. Plain `pause` requires a Work.

### What a Run freezes

Suppose `LOO-12` starts on `code`, pauses at a checkpoint, and then you upgrade
`lf` and edit `.lf/skills/` before resuming:

```bash
lf run LOO-12 code              # captures Flow steps, bindings, and repo Skill text
# ... pause at checkpoint, upgrade lf, add .lf/skills/implement.md, edit .lf/skills/qa.md ...
lf run LOO-12                   # next steps run updated builtin wording, not the new checkout edits
```

At admission, a Run freezes its step graph (order, loops, checkpoints, `xor:`
branches, commands, and step-level settings) and which definition each Skill
step binds to. What stays fixed versus what follows the installed `lf` depends
on how the Skill was defined at admission:

| Skill at admission | Fixed at admission | Follows installed `lf` |
|---|---|---|
| Shipped builtin (such as `implement`) | Binding to the builtin and any step-level Flow settings | Builtin instructions and frontmatter |
| File directly extending a builtin (`extends: lf:<name>`, `extends: builtin`, or `extends: <name>` resolving straight to a builtin) | Binding to that builtin plus the file's own frontmatter and addendum | The builtin base composed underneath the saved addendum |
| Plain repository/personal Skill, file-to-file `extends:` chain, or native Claude/Codex Skill | Full Skill copy | Nothing |

Adding `.lf/skills/implement.md` or editing `.lf/skills/qa.md` after admission
does not rebind or rewrite an in-flight Run; start a new Run to pick up
checkout edits. Upgrading `lf` updates builtin instructions and frontmatter
for in-flight Runs — including the builtin base beneath a direct `extends:`
addendum — without re-running completed steps. If a newer `lf` removes a
builtin that an active Run references, that step fails with
`skill not found: <name>` before launching an agent.

On upgrade, existing primary Runs pick up current wording for shipped builtins.
Older Runs saved extended Skills as a single merged prompt. Those steps keep
the saved prompt because the original addendum can’t be separated reliably.

### Build and customize review pages

Review skills write body-only HTML under `.lf/scratch/<name>.page.html` and
compile it with `lf page build`. Keep referenced screenshots alongside the page.

```html
<!-- .lf/scratch/ship-review.page.html -->
<h1>Retry budget per Task</h1>

<figure data-region="retry-card">
  <img src="screenshots/retry-card-dark.png" alt="Retry card in Loopflow Dark">
  <figcaption>Rendered desktop capture (click to zoom, or press M to mark).</figcaption>
</figure>

<h2>How it works</h2>
<lf-diff path="src/retry.rs" lines="40-68">
  <lf-note line="52">Counts attempts per Task ID rather than per process.</lf-note>
</lf-diff>

<section data-region="findings">
  <h2>Findings</h2>
  <lf-component name="decision" id="f1" title="Cap retry log growth" recommendation="File Task">
    <p>Long-running Tasks append one row per backoff tick without pruning.</p>
  </lf-component>
</section>

<button data-lf='{"kind":"work.create","title":"Prune retry log rows"}'>File Task now</button>

<div data-question="q1" data-label="Rented Machine retry default">
  <p>1. Keep the 3-attempt default for rented Machines?</p>
  <textarea></textarea>
</div>
```

```bash
lf page build .lf/scratch/ship-review.page.html              # → .lf/scratch/ship-review.html
lf page build .lf/scratch/ship-review.page.html --base main  # override diff base
lf page build .lf/scratch/catalog.page.html --no-retain      # live only; skip merge retention
lf page show .lf/scratch/ship-review.html                    # show in your browser
```

Use `--no-retain` for pages a command can regenerate, such as the screenshot
catalog. The page stays interactive in the checkout and uses none of the
[retention budget](work.md#review-pages-and-landed-work).

Source files contain body HTML only—no `<html>`, `<head>`, `<style>`, or
`<script>`. `lf page build` writes the first `<h1>` into `<title>` (escaping
HTML entities once, falling back to the file stem when there is no `<h1>`) so
`lf work review` and **Companion → Review** can list pages by title. It wraps
the body with the theme CSS, runtime script,
and a `#lf-page` JSON work stamp (work target, base/head, build hash,
the validated `images` manifest authorizing embedded `.lf/scratch/` captures,
the validated `data-lf` `operations` authorized for browser loopback grants,
and a `controls` list describing each `data-choice`, `data-multiselect`, and
`data-question` control—including controls emitted by `<lf-component
name="decision">`—so Chat on Mac and iPhone can render inline selectable cards
without parsing HTML; pages built earlier appear as plain links until rebuilt),
and expands:

- `<lf-diff path="…" [lines="40-68"]>`: real hunks from Loopflow's diff engine
  (including untracked files, renames, and deleted files; omit `lines` for
  every hunk in the file). Add `<lf-note line="52">` (new line) or
  `<lf-note old-line="48">` (deleted line) children; readers can toggle line
  notes off.
- `<lf-file path="…" [lines="1-40"] [changes="inline" | rev="base"]>`: numbered
  lines as they stand on disk, with optional `<lf-note line="…">` children. Add
  `changes="inline"` to highlight lines added since the page's base and show
  deleted lines in place without `@@` hunk headers; when the path has no diff
  against the base, it renders plainly so the same source builds as a diff or a
  snapshot. Add `rev="base"` to read the file as it was at the base (including
  files deleted or rewritten since); pair it with the current file in
  `<lf-component name="before-after">` when a new type replaces an earlier one.
  Use `<lf-diff>` for raw hunks.
- `<lf-map [group="node"]>`: compiler-drawn clickable architecture map with
  wrapping HTML nodes and SVG wires. Each `<lf-node>` holds content (`key`,
  `title`, optional `kicker`, `delta`, and `diff="added|changed|removed"`),
  `<lf-tier>` rows arrange every node key left to right, and
  `<lf-edge from="…" to="…">` declares connections (`style="dashed"`,
  `dir="forward|both|none"`, optional `diff="added|changed|removed"`). `kicker`
  shows current size or pressure and stays visible; `delta` states what changed
  since the base and hides when `delta:off` is selected, which also neutralizes
  `added`/`changed` highlights and dims `removed` nodes and wires. Give each
  `<lf-map>` its own `group` to place multiple focused maps on one page (for
  example, inside `view:<id>` tabs or stacked `.lf-split` sections). Cyclic or
  hub topologies that do not fit tiers can use hand-drawn SVG elements with `data-show` and get the same controller
  and build checks.
- `data-panel="group:key"` and `data-show="group:key [group2:key2 …]"`:
  declarative mutually exclusive focus panels. The first `data-panel` in source
  order for each `group` starts visible; all others start hidden. Clicking (or
  pressing `Enter`/`Space` on) any `data-show` element activates its target
  panels (multi-token values jump across groups, such as `data-show="view:map
  node:work"`). The URL hash lists only visible, non-default selections
  (`#node:work`, `#view:api&node:run`). It clears when all visible groups
  return to their defaults. Hiding a parent removes nested selections from
  the hash. Showing it again restores them. A plain `#id` link changes only
  the panels needed to reveal its target. Use `data-panel-label` to set a
  panel’s note label. By default the runtime uses its first heading.
- `<lf-component name="…">`: expands `.lf/components/<name>/template.html` (and
  optional `style.css`), overriding builtins. Substitutes HTML-escaped
  `{{attr}}` attributes and `<slot>` / `<slot name="…">` children. Built-in
  components are `decision` (`id`, `title`, `recommendation`, body slot) and
  `before-after` (`before` and `after` slots).
- `<img src="screenshots/…">` embeds a PNG or JPEG under `.lf/scratch/`
  (up to 16 MiB, relative to the page). The compiler sets the dimensions and
  records the source, path, SHA-256, dimensions, and MIME type in `#lf-page`.
  The stylesheet scales the image to fit. If you replace a capture, rebuild
  the page. Loopback and the apps refuse changed or missing images. At merge,
  Loopflow [embeds verified captures](work.md#review-pages-and-landed-work)
  in the retained HTML. For a missing, changed, or over-budget capture, the
  page names the image and explains why it was skipped.
- `data-region="<name>"` labels an element and its descendants. Marking one
  includes the nearest region name alongside the CSS selector in the reply.
- `data-choice`, `data-multiselect`, `data-question`: interactive controls
  included in the `⌘↩` reply. Give each control a unique ID within its kind
  and a unique reply label across the page. The label comes from `data-label`
  or falls back to the ID, with whitespace collapsed to single spaces.
  A decision component uses `id` for `data-choice` and `title` for `data-label`.
  Controls in comments and `<template>` are ignored.
- `data-lf='<partial JSON>'` declares a Machine operation. The compiler fills
  in IDs from the checkout, validates the operation, and stamps eligible actions
  in `#lf-page` for browser loopback. These are `work.create` without `run` or
  an adopted Session, `work.update`, `steer.send`, and memory writes.
  Omit `creation_id` to generate one per click.

Memory buttons carry the checkout's `repository` ID. Desktop and Mobile can
run them on any Machine where the repository is registered, even if the
checkout folder is missing.

- `memory.add` saves to the page's Work by default. Repository and Session
  pages save to the repository. Set `work_id` to choose another Work.
- `memory.edit`, `memory.promote`, and `memory.retire` take a note ID or unique
  prefix from `lf memory ls`. Promotion moves one level up when `target` is
  omitted or `null`. Set `target` to choose a specific ancestor.

Both `work_id` and `target` accept a Work ID or an address such as `billing`
or `LOO-14`. `lf page build` resolves addresses in this repository and fails
if it cannot find the Work. The serving Machine checks IDs when the button runs.

```html
<button data-lf='{"kind":"memory.add","body":"Retry budgets reset per Task, not per process."}'>Save note</button>
<button data-lf='{"kind":"memory.edit","id":"mem_4d8b","body":"Allow three retries per Task."}'>Update retry policy</button>
<button data-lf='{"kind":"memory.promote","id":"mem_4d8b"}'>Promote one level up</button>
<button data-lf='{"kind":"memory.promote","id":"mem_4d8b","target":"billing"}'>Promote to billing</button>
```

In the browser, **Run** applies the change and shows the note's full ID for use
with `lf memory show`. On Desktop and Mobile, confirm in the native dialog.
**Cancel** restores the button without sending the change.

A note ID found only in Personal Work or another repository appears as missing.
To edit a Personal note, use
[`lf memory edit`](work.md#memory) with its full ID.

Pair `<lf-map>` with `data-panel` inside `.lf-split` (sticky map beside detail
pane) or `.lf-rail-layout` (persistent topic rail beside content pane); pages
using either layout widen from 860 px to 1280 px while standard review pages
stay at 860 px:

```html
<!-- .lf/scratch/tech-map.page.html -->
<div class="lf-split">
  <div class="lf-sticky">
    <lf-map>
      <lf-node key="work" title="Work &amp; Workspace" kicker="12 RPC" delta="+3 RPC" diff="changed">Work · Workspace</lf-node>
      <lf-node key="run" title="Flow &amp; Run">Steps · Checkpoints</lf-node>

      <lf-tier label="Core">work</lf-tier>
      <lf-tier>run</lf-tier>

      <lf-edge from="work" to="run" diff="added"/>
    </lf-map>
  </div>

  <div class="lf-pane">
    <section data-panel="node:work">
      <h2>Work &amp; Workspace</h2>
      <lf-file path="src/work.rs" lines="1-40" changes="inline"></lf-file>
    </section>
    <section data-panel="node:run">
      <h2>Flow &amp; Run</h2>
      <lf-file path="src/run.rs" lines="1-40" changes="inline"></lf-file>
    </section>
  </div>
</div>
```

`lf page build` fails—naming the element and line—on:

- Any missing path in `<lf-diff>`, `<lf-file>`, or `[data-path]`, any
  `<lf-diff>` path or range not present in the diff, or an unknown `changes`
  value on `<lf-file>` (only `inline` is allowed), an unknown `rev` (only
  `base`), `rev="base"` combined with `changes`, or a path absent at the base.
- Any non-`data:` `<img src>` that uses a remote URL (`http://`, `https://`,
  `file://`, `//`) or absolute path, resolves outside `.lf/scratch/` (including
  through symlinks), is missing, exceeds 16 MiB, or lacks a PNG or JPEG
  header with dimensions. Use one source per capture. An `<img>` or
  `<source>` with `srcset` could swap the pixels under a mark and fails the build.
- Any unknown 7–40 hex commit SHA inside `<code>` (add `data-no-check` to opt
  out), invalid `data-lf` operation, or `<script>`, `<style>`, `<html>`, or
  `<head>` tag.
- Malformed `group:key` syntax, duplicate `data-panel="group:key"`, a
  `data-show` targeting a missing panel, or an unreachable `data-panel`.
  These checks include bindings from `<lf-component>` templates and point
  to the invocation for template-provided bindings.
- Repeated control IDs within a kind or duplicate reply labels anywhere
  on the page. The first collision stops the build before it writes
  the output. The error names both controls and points to their source lines
  when available, including component invocations. If both ID and label
  repeat, fix the ID first because the controls share a pick.
- Invalid `<lf-map>` structure or topology: unknown attributes,
  unknown `diff` values (only `added`, `changed`, or `removed`), duplicate or
  unknown node keys, a node missing from or repeated in the tiers, an
  empty map or tier, a self-loop or duplicate edge, a `<lf-node>` without a
  matching `data-panel="<group>:<key>"`, a same-tier edge blocked by an
  intervening node, crossing adjacent-tier edges (reporting both edges and the
  tier to reorder), or a skip-tier edge that cannot share an outer column
  within two non-interleaving gutter lanes per side.

Customize review pages for your repository without forking builtins:

- **Theme overrides** in `.lf/theme.css` follow the built-in Loopflow Light
  and Dark themes in `lf page build`. Set only the properties you need.
  A bare `:root` rule applies in both modes, so give background and text
  colors dark values too.
- **Components:** add `.lf/components/<name>/template.html` (and optional
  `style.css`) to define new `<lf-component>` blocks or override `decision` /
  `before-after`.
- **Skill rules:** use `extends: lf:<name>` in `.lf/skills/<name>.md` to add
  repository-specific checks to a built-in review skill.

To switch to blue, set both `--lf-accent` for button and badge fills and
`--lf-accent-ink` for links, borders, and focus rings. Note highlights use
their own `--lf-highlight`, `--lf-highlight-active`, and `--lf-highlight-line`.
In browsers and Desktop, set `--lf-text-selection-fill` and
`--lf-text-selection-ink` for `::selection`. Keep the fill translucent so
code, diffs and notes remain visible. Loopflow Mobile uses the built-in
Loopflow Light or Dark selection tint.

```css
/* .lf/theme.css */
:root {
  --lf-accent: #1d4ed8;
  --lf-accent-hover: #1e40af;
  --lf-accent-ink: #1d4ed8;
  --lf-text-selection-fill: rgba(29, 78, 216, 0.14);
  --lf-text-selection-ink: #171615;
}

@media (prefers-color-scheme: dark) {
  :root {
    --lf-accent: #2563eb;
    --lf-accent-hover: #1d4ed8;
    --lf-accent-ink: #93c5fd;
    --lf-text-selection-fill: rgba(147, 197, 253, 0.24);
    --lf-text-selection-ink: #f5f1ea;
  }
}
```

Run `lf help page` for the full authoring contract, and see
[Review pages](surfaces.md#review-pages) for how pages behave in browsers,
Desktop, and offline.

### Technical maps and reviews (`tech-review`)

One Skill maps internal seams, public interfaces, or both at `HEAD`—with
in-place diff highlights against a base revision—then turns the map into ranked
discussion topics. It is a Skill, not a Flow, so it runs in your conversation
with nothing to park at.

```bash
lf tech-review                       # map changes on this checkout, then review them into topics
lf tech-review origin/main~38        # pin an explicit diff base
lf tech-review cli snapshot          # snapshot the CLI surface at HEAD with no diff marks
lf tech-review map only              # stop after tech-map.html
```

It opens `.lf/scratch/tech-map.html` with `.lf/scratch/tech-map.md` beside it,
then `.lf/scratch/tech-topics.html`, where you answer the ranked decisions in
one `⌘↩` reply.

**Scope and base are independent.** Scope chooses which maps to draw—internal
seams, named public surfaces, or both—matched to the request or Work. When a
review spans multiple domains, it builds focused `<lf-map>` views on one page,
one `<lf-map group="<id>">` per slice (internal seams, `cli`, `api`,
`desktop`). Node panels show defining data structures, schemas, and API
contracts—omitting implementation bodies—using `<lf-file changes="inline">` for
contracts at `HEAD`. When new files or types replace an earlier concept, pair
the new contract against the one that served the closest role at base in
`<lf-component name="before-after">` (`<lf-file rev="base">` before,
`<lf-file>` after) instead of a wall of added lines, and show replaced nodes
on the map with `diff="removed"`. Measured size or pressure stays
in `kicker`; change since the base goes in `delta` alongside `diff` highlights
on nodes and edges.

Base is one revision that marks changes across the whole page. `tech-review`
always picks a base without stopping to ask:

1. A revision named in the request.
2. On a Work with delivered children, the first parent of their earliest
   integration commit (including squash merges).
3. The checkout's default diff base (the Task diff base, or merge-base with the
   default branch—so running on a Task branch maps that branch's changes).
4. `HEAD`, producing a snapshot with no `diff` marks, `delta` badges, or change
   toggle. Asking for a snapshot also sets the base to `HEAD`.

Because page builds read the working tree, the map always ends at the
checkout's `HEAD`; to review an older range, use a Workspace at that revision.
`.lf/scratch/tech-map.md` records the resolved scope, base SHA, and head SHA
alongside structural changes, surface counts, reproducible
queries, and verified doc or help drift.

The review chooses angles to fit the mapped scope (internal write/recovery
seams, naming and concepts, caller journeys, or public boundaries and doc
drift), reading directly when scope fits in one window or fanning out parallel
headless `lf -b` sessions into `.lf/scratch/tech-review/<angle>.md` when
breadth warrants it. It spot-checks uncertain or conflicting claims, shows
contrasting perspectives only on genuine disagreement, opens the ranked
decisions in `.lf/scratch/tech-topics.html`, and links each topic to its map
nodes in both directions.

Declare core contract files and public surfaces once in
`.lf/skills/tech-review.md`:

```markdown
---
extends: lf:tech-review
---
## Contract and schema paths

- `api/schema.json`
- `db/SCHEMA.md`
- `src/contract/`

## Public surfaces

- **CLI** (`cli`). Count commands in `src/cli/mod.rs` and check `mycli help --all --json` and `docs/cli.md`.
- **HTTP API** (`api`). Compare `openapi.json` with handlers in `src/http/` and callers in `clients/`.
```

### Built-in Flows

```bash
lf run LOO-13 quick         # builds from the brief, runs qa, and lands when CI passes
```

| Flow | What it does |
|---|---|
| `feature` | Choose a direction after `explore`, then review the built change after `ship-review` |
| `code` | Same as `feature`, starting at `plan` (default when no Flow is configured) |
| `quick` | loop(`sync` → `implement`) → `qa` → `land` |
| `pursue` | `plan` then `build`, leaving commits on the branch with no PR |
| `research` | Review the findings after each research pass and decide whether to investigate further |
| `optimize` | Iterative measure → change → keep/revert loop |

`quick` takes a small, clear change straight from the brief to a merged PR with
no checkpoint. Desktop's Start menu marks it **merges without asking**, and
`lf work update <ID> --auto off` still pauses before `land`. A brief bigger than one
bounded change stops `quick` at `implement`, blocked, before anything is built.

Copy any builtin to customize it for your team:

```bash
lf flow customize feature                # writes .lf/flows/feature.yaml
lf flow show feature                     # inspect the resolved Flow definition
```

### Describe a Flow

Compose `pursue` with your own checks. Here `ship-web` waits until after the
audit to open a PR, then pauses for review before landing.

```yaml
# .lf/flows/ship-web.yaml
description: Build the site, audit it, then deliver.
steps:
- flow: pursue
- audit
- review-and-publish
- checkpoint
- flow: deliver
```

```console
$ lf flow ls
# reading .lf/flows/
code       lands      Build and deliver. You review the change before it merges.
my-flow
pursue                Plan, then build on the branch with no PR.
redesign   publishes  Rethink a started Task. You settle the new design, then it is planned, built and published.
ship-web   lands      Build the site, audit it, then deliver.
```

`description:` is one line saying what running the Flow gets you. Desktop's
Start menu shows it beside the Flow's name and counts its checkpoints. A Flow
written as a bare list still runs and appears under **More ›**.

`lf flow ls` shows `lands` if any path includes `cmd: land`. Otherwise it shows
`publishes` for `review-and-publish`, `cmd: publish`, or `cmd: submit` and leaves
the column blank for other Flows.

Inspect the compiled steps, checkpoints, and `delivery` (`"land"`, `"publish"`,
or `null`) with this command.

```bash
lf flow ls --json | jq '.[] | select(.name=="code") | .workflow'
```

A Flow whose definition cannot load has a null `workflow` (and a blank delivery
column in `lf flow ls`).

### Auto

With **auto on**, the Run follows each worker’s proposed continuation at
checkpoints and may merge the PR. Turning on Auto in Desktop also starts or
continues the Run. On the CLI these are separate commands.

```bash
lf work update LOO-12 --auto on
lf run LOO-12
```

With **auto off**, the Run waits for you at checkpoints. To allow a merge,
take a checkpoint after the most recent `--auto off`. Continue from a terminal,
Desktop, Mobile, or the Session the checkpoint is addressed to. Auto stays off,
so later checkpoints still wait for you.

```bash
lf work update LOO-12 --auto off --reason "hold PR"
lf work show LOO-12
lf run LOO-12   # continue after reviewing the waiting checkpoint
```

Turning auto off lets the current step finish and disarms any auto-merge
Loopflow armed on GitHub. If you turn it off after review, skip review, or run
a Flow with no checkpoint before merge (such as `quick`), the Run waits at
`land` or `pr-land`. Status shows how to continue.

- To keep auto off, return to an earlier checkpoint if one exists with
  `lf run LOO-12 --from after-ship-review`, then review and run `lf run LOO-12`.
- To allow automatic delivery, turn auto on and continue as shown above.

`lf -b run <WORK>` crosses checkpoints for that invocation only. Neither batch
mode nor another agent Session continuing a checkpoint counts as your review.
Replies to a specific checkpoint generation reject `-b`.

- With **auto never set**, a Run that reaches a merging step lands. Check
  the `merges:` line from `lf run`.
- A failed Run, a restart, and `auto: on` in configuration leave an explicit
  off setting intact. Reopening a Task clears auto.
- `lf run pause <RUN_ID>` disarms auto-merge without changing auto.
- Turning `auto` on never starts a Task conversation, lets any existing idle,
  unviewed Task conversation shut down cleanly once its turn settles, and keeps
  `lf steer <ID>` from booting or waking one. To start a conversation on an
  `auto` Task anyway, message it in Desktop **Chat**, switch to **TUI**, or run
  `lf steer <session>` / `lf resume <ID>` (an explicit Chat conversation stays
  warm across turns).

### Failure and retries

```console
$ lf run show run_019a4f8c
ship-api failed at land.
  1. implement (Succeeded) · Session session_8e2b · exit 0
  2. audit (Succeeded) · Session session_91c0 · exit 0
  3. land (Failed) · exit 1
     gh pr checks failed

$ lf run run_019a4f8c                   # or `lf run LOO-12` for a Work's current Run
# skips implement and audit, retries land, then runs any remaining steps
```

Retry with `lf run <RUN_ID>` or, for a Work's current Run, `lf run <WORK>`.
A superseded ID reports the latest Run ID. Retry keeps the same Run history,
Workspace, PR, and Sessions. It resumes the frozen Flow at the same step,
`xor:` branch, loop pass, and direction even if you edit `.lf/flows/`.

Use `--reason "…"` (or `--reason -` from stdin) to steer the next attempt or
`lf run <WORK> --from <step>` to jump elsewhere. Only waiting checkpoints
accept `@N`, `--generation`, or `--decision`.

Standalone Flows print the retry command and wait for you. A primary Run gets
up to three attempts per launch, including the first. Automatic retries stop
on an interrupt, hold, worker block, retained stash edits, pre-launch failure,
exhausted provider refusal, or unanswered agent question.

When a headless worker asks a structured question, the Run stops with
`unanswered_question` without trying another agent. Read the question in
`lf work status LOO-12`, send your answer, then resume the Run.

```sh
lf steer LOO-12 "Keep the legacy flag behind a deprecation warning"
lf run LOO-12
```

Loopflow detects structured questions from Codex, OpenCode, and Pi. It also
detects Claude’s `AskUserQuestion`, which Claude Code 2.1.346 normally omits
in headless mode. Antigravity hides questions in its headless output.

Retry requires confirmation that the previous step process has exited.
Check the effects of interrupted custom commands first. Only steps recorded
as complete are skipped. If GitHub already merged the PR, `land` confirms
the merge and proceeds without creating or arming another PR.

`lf work show`, `lf run show`, `lf run ls`, and `lf machine state` report the
stop. Run history also labels repeated passes, such as `implement · pass 2`.

| Stop | Exit | Step state |
|---|---|---|
| Failed | Other failure | Failed |
| Blocked by a worker | 3 | Failed |
| Held for handoff | 3 | Interrupted |
| Interrupted | 130 without an error | Interrupted |

### Task states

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
