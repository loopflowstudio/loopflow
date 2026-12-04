# Direction — LOO-1096 (Breakpoints)

## Exact words (Jack Heart, 2026-11-24)

Original problem:
> right noe task sessions will say things like "waiting for you at ship-review" instead of seeing oh were at ship-review, thats an interactive step, ok lets get started

Explore & pivot to Breakpoints (`scratch/explore.html`):
> ok i think i changed my mind; i think we should move to the model where instead of interactive steps, we have breakpoints. we might have to slightly rewrite some prompts

> the nice thing about that is then you can have models other than the session's model do the work

> I think we still want some amount of this, because you can still do lf X to get an interactive X session

> Right. I think its better if we try to not have 3 different cases in the skills though, and have the headless steps basically propose a plan of action that would continue if i dont intervene

> 1a
> 2a

> i also wonder how this interacts with 1078; should breakpoints be "Paused" state, i think maybe it should be the same

> 1a 2a

> ok so there is a big diference in that Paused right now is meant to mean like shelved an put in a lower pri part of the sidebar. we want the opposite for these tasks -- these are the firsto nes you should be talking to

(Where the first `1a / 2a` chose: repurpose LOO-1096 for Breakpoints, and wake/open the Task conversation in a held terminal at a breakpoint to present what the preceding step produced. The second `1a / 2a` chose: keep Breakpoint `Active` separate from LOO-1078's `Paused` shelved state, and use standalone `- break` YAML items.)

## Settled model

1. **Replace `interactive:` steps with Breakpoints (`- break`):**
   - Every skill (`explore`, `ship-review`, `verify`, `design`, `research`, `demo`) is an ordinary Graph step running headlessly on its own configured `agent:` / model (with quota fallthrough), independent of the Task conversation's model.
   - Standalone `- break` (or named `- break: <name>`) is an explicit pause point between steps in a Graph (e.g., `explore → break → plan → build → ship-review → break → deliver → verify → break`; `research.yaml` collapses to `loop: [ research, break ]`; `kickoff-demo.yaml` becomes `pursue → demo → break`).
   - `auto: on` and `lf -b` run straight through breakpoints; `lf task run` continues past the current breakpoint.
   - Keep backwards-compatible parsing of existing `.lf/graphs/*.yaml` and captured `task_graphs.graph` JSON containing `interactive: <skill>` (desugared as `<skill>` followed by a breakpoint) until released `lf` ships, marked with a filed removal Task per `AGENTS.md`.

2. **Two skill modes only (interactive vs. headless):**
   - **Interactive (`lf <skill>`):** someone is in the conversation directly; collaborate as before.
   - **Headless (Graph step):** do the work, produce the artifact/checks (`scratch/explore.html`, `scratch/ship-review.html` + `tour.yaml`, `scratch/verify.md`, `scratch/demo.md` / built `.dev` bundle without focus-stealing popups), pose numbered questions, and **propose the default plan of action that continues if nobody intervenes**. The skill never needs to know whether a breakpoint sits after it: if a breakpoint follows, the Graph pauses before executing the next step; under `auto: on` / `-b`, the Graph continues on that default path.

3. **Task conversation wakes / opens held at a breakpoint (2a):**
   - When the Graph pauses at a breakpoint, wake the Task's primary conversation—or start it in a held terminal if closed/quit (see reference commits `83232c9b4d` and `3e59fc7d1d` preserved at `13c443c955` on `origin/jack-heart/ba45eb-interactive-step-should` for held-terminal wake & arrival tracking).
   - Hand the conversation a breakpoint handoff (not a passive `update:`): present what the preceding step produced—summary, artifact links, proposed default continuation, and numbered questions—so the conversation never stops with *"Waiting at breakpoint."* Once the person answers, record their words and continue (`lf task run` / `--from <step>`).
   - No `lf help <skill>`, no `task-session` cosplaying `ship-review`, no special `opening_step` / `Waiting("explore")` hack on Task creation (`feature` Tasks immediately start running `explore` as step 0 and pause at the breakpoint after `explore`!).

4. **Interaction with LOO-1078 (`lf task pause`):**
   - Keep **At Breakpoint** distinct from LOO-1078's **`Paused`** (shelved, lower-priority sidebar group): a Task at a breakpoint is the opposite—highest priority in **`Active`** (and surfaced in **Now**), the first ones you should be talking to—and `lf task run` / `lf task auto on` moves straight past it. `lf task pause` composes cleanly on top to shelve a Task into `Paused`.

## Exact words — Ship review (Jack Heart, 2026-11-27)

From `scratch/ship-review.html` (`⌘↩` reply):
> for 5i think i want explore * {head} & * plan, no "after-explore" though (1) `scratch/ship-review.html` § 1. Sync & small fixes: 1a (2) `scratch/ship-review.html` § 2. Plain Continue on iterate recommendation: 2a (3) `scratch/ship-review.html` § 3. Sidebar order when Sort by status is off: 3a (4) `scratch/ship-review.html` § 4. Workflow bar breakpoint display: 4b (5) `scratch/ship-review.html` § 5. Blocked breakpoint button in Desktop: 5a (6) `scratch/ship-review.html` § 6. Pre-existing QA edges: 6a

Earlier question (2026-11-26):
> is this going to work with interactive steps tat are the initial steps?

## Exact words — Non-Task Graphs, YAML naming, Workflow UI, and Paused+Idle collapse (Jack Heart, 2026-11-30 – 2026-12-02)

> ok im realizing this creates a weird tension in the way graphs are run in and outside tasks. in particualr the new graph files just straight up dont really work for nontasks

> alternatives to break? check-in? human?

> is there any prior art for any of this?

> /explore some different options to go forward

> under what circumstances would you choose A B C or D

> i am intrigued by C. i think there is someting to the the idea that interative steps in a graph could be a better expereince if they were on a single continuous thread

> that said, review pages are an example of something Then I think it should be at the task level. A task is at the work tree, at the PR, and at the linear task level. All of them, all those, are sort of like: this is a concrete set of changes that we're going to evaluate together and decide what to do with
>
> A graph is not that. A graph is: do these agent operations in this sequence or run this flow of agent operations, which is a unit that could be combined in order to make APR

> Okay I think one thing we could try is just completely dropping interactive steps inside graphs. I think they're not strictly necessary and it does give a kind of awkward user experience where you go into a session. You have to know that you're supposed to use Control-C or Control-Bracket in order to sort of move on to the next step and that's just kind of weird
>
> I think at that point we would say, "Okay graphs can have breakpoints in them and then they have to be resumable, which is kind of close to the CC setup." Then you're kind of free to do your own interactive session on top to discuss what to do for a graph. With tasks you kind of get this: you get the task session, which kind of automatically helps navigate you through the breakpoints

> so what is the most natural word
> stop?
> what is a train stop
> or pause?
> we also have a notion of pause already, that we could maybe slightly adjust -- do we WIN by collapsing those ideas or LOSE by making one word represent two things?

> /explore Lets think through what the Workflow/Graph UI should look like and how it it represents these two concepts differently and then consider waht that means for a word

> i like vision 1 but i like the green running  state on vision 2

> i do think Paused makes more sense as not running. Alternatively that could be "waiting?

> some ADEs/terminals use waiting to just mean teh task session's turn is ended

> im not sure whether it makes sense to stay away from that word or reclaim it to mean something in different and claim that as a differentiator

> Then in terms of paused, it was introduced basically because i wanted to Have the ability to stop a run that was basically putting too much load on the machine But I think that, right now, it's occupying too much similar space to the unassigned tasks

> In the ammo I'm starting to lean towards pause or wait

> I don't think I want what's currently paused to be called paused and I sort of want it to, I think, be kind of equivalent to unstarted. Although unstarted is definitely wrong I think there are too many states between unassigned, unstarted, and paused. Can we collapse that somehow?

> ok but what is the right thing to happen if youre hit the pause button on something that is actively running

> i dont know that it should go back to backlog

> so basically we want to collapse Paused and Idle

> yes
> lets do all of that here actually

> i would think either we use a different word in yaml or we rename lf task wait

> i think maybe wait in the yaml should change. breakpoint is the best option?

> breakpoint it is

## Exact words — Ship review & demo (Jack Heart, 2026-12-03)

> /demo

> does lf -b on graphs now just skip through the breakpoints?

> 1. You run lf task pause (answers "paused") and the Task lists as Idle. What should its status sentence say?
> would prefer to collapse Pause and Idle terminology as much as psosbiel

> [Screenshot at 2543a5 (paused/Idle at after-explore)] the Continue here looks weird to me

> like isnt the play button the continue button
> shoudlnt it be stopped somewhere where the person is

> i generally find it weird that the currently running one get the dropdown for other random skills/grpahs to run from

> im not sure that needs to be a button at all

> if anything it shoud be merged wit the play / pause button
> otherwise its relaly just highlighting

> im not sure we need those ations available for now

> nah lets go for another round

## Reference history

- Previous `interactive:`-handoff branch commits (Passes 1–5) are preserved at commit `13c443c955` (`origin/jack-heart/ba45eb-interactive-step-should`), including:
  - `3e59fc7d1d` — `task_graphs.arrival` + scoped handoff delivery so repeated loops (e.g. Loop 2 at `ship-review`) re-trigger once and stale handoffs hide automatically when the Task moves on.
  - `83232c9b4d` — starting a quit Task primary conversation in a held terminal on arrival.
- Branch was reset cleanly onto `origin/main` (`80cced1bd4`) so this implementation builds Breakpoints cleanly from `main` and deletes `interactive:` machinery rather than carrying forward unmerged `interactive:` handoff code.
