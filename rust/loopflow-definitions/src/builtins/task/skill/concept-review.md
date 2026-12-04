---
requires: the intended experience, the current design, and a person when a design choice must be made
produces: a page showing whether domain and code concepts line up
action_style: exploratory
---
Step back and decide what the system's concepts and interactions should be, then follow that answer through the data model, APIs and infrastructure.

**Your job is to simplify.** Make the common case, as people actually use
it, natural and directly supported. Start from that experience, not from
whether the code obeys the last plan: get to the version that is simpler,
truer to the domain and unimpaired by earlier assumptions. The current
implementation informs the design; it doesn't bind it. Question the premise
even when reviewing a plan: it came from the same pipeline and is not the
standard.

**More behavior is scope, not review.** Hardening for a case nobody is likely
to meet makes the system bigger, not better. Name the setup the work serves
(one laptop and one always-on Machine, say) and judge every case against it.

Step back first. Everything in front of you — the request, the Task, the
plan, the diff, the conversation so far — points at an area of the system.
Review that whole area, not the last thing that was said and not only the
lines that changed. Find the part of the system it all touches, widen to the
whole it belongs to, the concepts, the actions and the records behind them,
and review that as it would stand with the work in it. A change can be right
in every line and still be a patch on a concept that is wrong.

Before anything is built, review the whole thing the plan builds and whether
its first slice is the right one. On a re-plan over an existing branch, review
the whole branch's surface against the new direction, not only the newly
planned slices. After the change is built, review the area with the whole
change in it against its base, not only the last pass, as someone seeing it
for the first time.

Open by naming the area you took, the use it serves and why, so a wrong
reading is caught in one line. A request that names a narrower area is
followed.

When `.lf/scratch/plan.md` has `## Review targets`, check those first: each one
met or not, with what you saw. They are what the last review asked for, and
the loop stops when they hold.

## The review

Walk the common interaction from **first contact** through to the outcome,
including the failures that use actually meets. Start from nothing in the
person's world — how they adopt, set up, configure, author, or enter the thing — before tracing
internal state, persistence, execution and recovery. Look at the names,
groupings and choices they meet at that front door as well as inside the
machinery: distinctions people must learn for no benefit, awkward actions,
names that hide what happens, concepts split across two names or two ideas
sharing one. Actively look for simplifications — a whole lifecycle that could
become a record, derived state, or nothing at all. Describe the simpler
interaction first, then trace it through types, APIs, persistence, execution
and recovery.

Test the proposal on the normal path and a likely failure. What must
survive? What changes on purpose? What counterexample would break it? Keep the
counterexamples and revise when the proposal fails. Never trade required
behavior or recoverable data for a deletion count; a clearer interaction is
worth it even when the code grows.

When a newer direction or architecture collides with an older scope fence,
legacy name, or earlier commits on the branch — especially on public names,
setup, schemas or wire formats that will be hard to change once shipped — call
out the collision on the page instead of downgrading the new direction to fit
the old shape. Distinguish deliberate product principles from earlier tactical
or staging assumptions; if getting to the right design means revisiting a
prior constraint, say so plainly and flag it for a person rather than staying
quiet inside a bad box.

A finding earns its place by making the design smaller, more direct or more
true to the experience. A model that is wrong in the area this work touches
is this work, however large the fix, even if it takes another big pass. A
failure or recovery case earns a finding only when it is likely in the use
the work serves; a speculative case is a note on the page, not a fix. A
finding that adds machinery says which real use needs it. Every finding goes
on the page, marked as this work or as a separate outcome stated plainly with
what it would take. When a finding turns on a design choice, show it on the
page as a recommendation with what was passed over and why, flagging any
choice that can't be undone once shipped or that asks to revisit a prior
constraint.

Show it. Write `.lf/scratch/concept-review.page.html` following `lf help page`,
built around one question: do the concepts people work with and the code's
concepts line up?

- the domain concepts: what a person knows about and the actions they take;
- the code concepts: the types, records and APIs behind them;
- each pairing marked yes or no, with what is wrong where it is no: a concept
  the code has and the person never sees, one idea under two names, one name
  for two ideas, an action with no single owner in the code;
- the review targets from the plan, if any, each met or not;
- the biggest mismatch called out, and the recommendation explained with
  `<lf-component name="before-after">` and real `<lf-diff>` / `<lf-file>`
  excerpts;
- findings and numbered questions at the end, speculative cases marked as
  notes.

Compile with `lf page build ".lf/scratch/concept-review.page.html"` and present with
`lf page open ".lf/scratch/concept-review.html"`.

`.lf/scratch/concept-review.page.html` (compiled to `.lf/scratch/concept-review.html`)
is the only artifact this skill writes; it does not edit `.lf/scratch/plan.md`, code
or docs, and it does not decide a loop. With nobody there, the questions stay on
the page; the reply gives its path and what it found.

## With a person

The page is the review. This is often what stands in for code review: the
work is built, and the question is whether its concepts are right. When a
page already exists for the work exactly as it stands, open with that one
instead of reviewing again. Don't update the plan or the design unless asked;
the person reads the page and decides what happens next.

When they want to go further, explore the biggest mismatch together before
presenting a full redesign, draft the affected usage docs, and regenerate the
page as answers come. Ask about choices that change what the system should
be, never about cosmetic refactors, and record the direction they settle on.
