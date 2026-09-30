# Subwaves: naming, finding, and reading them (Product · LOO-330)

Status: **gated on Infrastructure LOO-329 by Jack Heart, 2026-09-28.** No
Product build starts until the LOO-329 design is accepted; this design is then
re-reviewed against it. The model follows Jack's direction from the LOO-329
review the same day. Product proposals are
marked *proposed*; none is confirmed yet. No implementation or live Wave change
follows from this document.

Review notes: [subwave-product-review.md](subwave-product-review.md).
Open questions: [questions.md](questions.md).
The kickoff draft this replaces is at commit `e15e3a03f`.

Companions: Infrastructure
[LOO-329](https://linear.app/loopflow/issue/LOO-329) owns identity, the
registry, rename, and Project moves. Intelligence
[LOO-331](https://linear.app/loopflow/issue/LOO-331) owns what a prompt
includes and how the Run record explains it. This document owns what a person
or agent says, types, and sees.

## The model Product builds on

Decided by Jack Heart in the LOO-329 review on 2026-09-28. Quoted from
[that session's notes](../../loopflow.define-durable-subwave-identity-and/scratch/subwave-identity-review.md).

| Decision | Jack's words |
|---|---|
| A Wave's name is its identity. No Wave id. Renames do not preserve identity. | "wave id = wave name. no suriving renames." |
| A subwave is a Wave. | "in most ways they should be treated as separate" |
| A Task's Wave is its Project's Wave. | "task.wave = task.project.wave maybe?" |
| A Run reads its own Wave directory and every ancestor's. No children, no siblings. | "just wave/mywave/* and everything of your parents (not your siblings)" |
| Wave files are read top level only, every `.md`, memory included. | "wave should be top level only, but all top-level .md (inlcudes memory)" |

What this removes from the kickoff draft: held scopes, the operated/held
distinction, Task placement at a scope, the child index, union reads, moved
notices, and the `lf memory` command family.

## Problem

`wave/infrastructure/release/MEMORY.md` exists and no prompt contains it. Once
subwaves are Waves, three things are still missing for the person and the agent
using them:

- **Saying it.** No surface shows `infrastructure/release` as a name, so people
  paste file paths.
- **Seeing it.** No surface shows that release sits under Infrastructure, or
  what a release Run reads.
- **Choosing it.** Curation has no rule for whether a finding belongs in
  release or in Infrastructure.

## The demo

```
$ lf wave list
product
infrastructure
  infrastructure/release
intelligence
growth

$ lf wave status infrastructure/release
…
Reads
  infrastructure            inherited   GOAL.md, MEMORY.md
  infrastructure/release    own         GOAL.md, MEMORY.md
```

Jack opens Loopflow. `release` sits indented under `infrastructure` in the
sidebar. A release Task's breadcrumb reads
`loopflow › infrastructure › release › LOO-400`. The Task's prompt carries the
same four files, in the same order, under the same two labels.

## Approach

### One name

The name is the path below `wave/`.

```
infrastructure/release                      the Wave
infrastructure/release#observed-chain       one heading in its memory
loopflow:infrastructure/release             the same Wave, said from outside the repository
```

- The same string works everywhere a Wave name is accepted today:
  `lf wave status`, `--wave`, `--as wave:`, Run subjects.
- The files are always at `wave/<name>/`. An agent with no tool can find them.
- A memory entry is a heading, linked the ordinary Markdown way. The three
  cross-memory links that exist today already do this. *Proposed:* no tool
  resolves `#entry`; it is a link form, not a feature.
- The repository prefix appears only where the reader is outside the
  repository: Linear, another repository's memory.

### Typing a name

*Proposed.*

| Form | Example | Allowed |
|---|---|---|
| Full | `infrastructure/release` | Everywhere. The only form Loopflow prints or stores. |
| Relative | `./release`, `..` | Typed input, resolved against the ambient Wave |
| Leaf | `release` | Typed input, when exactly one Wave ends in that segment |

1. A name without a leading `.` is read from the root first.
2. Otherwise a leaf resolves when exactly one Wave ends with it, and the
   command echoes the choice: `release → infrastructure/release`.
3. Two matches resolve to nothing. The command lists both and exits nonzero.
4. Loopflow never stores a relative or leaf form.

### What a Wave reads, shown

LOO-331 owns the rule. Product owns how it is shown. *Proposed:* two labels,
used identically in the prompt, CLI, and app.

| Label | Meaning | Write here? |
|---|---|---|
| **own** | This Wave's files | Yes |
| **inherited** | An ancestor's files | Only through work at that ancestor |

Every included file is headed by the Wave it came from and its label. A
reader never has to infer which `MEMORY.md` a block is.

A parent sees nothing of its children in its prompt. Child files remain
ordinary files: an agent at `infrastructure` that needs release memory reads
`wave/infrastructure/release/MEMORY.md`.

### Choosing where a finding belongs

*Proposed*, taught in `update-wave` and `record-learnings`:

> Write a finding in the narrowest Wave whose every reader needs it.

| Finding | Belongs in | Why |
|---|---|---|
| "Cron must observe the operation's result" | `infrastructure/release` | Only release work acts on it |
| "Preserve the populated Home before proposing a new chapter" | `infrastructure` | Every Infrastructure subwave can trip on it |
| "PR openings explain the user's experienced change" | `product` | Another Wave's; link, never copy |

A finding two siblings need moves up. A finding one child reads moves down.

### Finding Waves

*Proposed.* No new command.

- `lf wave list` prints the tree, children indented under parents, full names.
- `lf wave status <name>` gains a **Reads** section: each Wave on the path,
  its label, its files. It uses the same code path as prompt assembly.
- `--json` on both carries `parent` (a name or null) and the reads list.

### Creating a subwave

A subwave is created the way a Wave is: a directory with a Wave file,
connected through `lf wave connect`. It gets its own objective, chapter,
Linear Initiative, crons, and chat.

*Proposed:* a person decides to create one. An agent may propose it in a PR
and never creates one during curation, because creating a Wave creates an
Initiative and a chapter.

### Rename, as experienced

LOO-329 owns the operation. What the person sees:

- The new name is a new Wave. The old name is retired.
- Runs, chat, and receipts recorded under the old name stay there and say the
  old name.
- Relative Markdown links inside a moved directory keep working. Links into it
  from outside break and are fixed by hand in the same PR.

### App

The accepted hierarchy stays Repo → Wave → Task → Session. *Proposed:*

- **Sidebar.** A subwave is a Wave row indented under its parent. Same row
  component, sans, no glyph. The row shows the last segment, `release`.
- **Breadcrumb.** `loopflow › infrastructure › release › LOO-400`. Each segment
  opens that Wave.
- **Wave page.** Title is the last segment in serif, with the full name in
  mono beneath it when nested. A **Subwaves** list names direct children. A
  **Reads** list matches `lf wave status`.
- **Task and Session views.** Unchanged. The breadcrumb carries the Wave.

## Unresolved tradeoffs

1. **A place for findings now costs a whole Wave.** The motivating file is
   memory only. Under this model release memory reaches a prompt only when
   release has an objective, a chapter, and an Initiative. That is right if
   release is something to operate. It is heavy if it is only somewhere to put
   notes, and it means large memories shrink only by creating Waves.
2. **Inherited files make subwave Runs larger.** A release Run reads all of
   Infrastructure (about 18,900 tokens) plus its own. Sibling isolation is the
   only saving, and it arrives when sections move out of the parent.
3. **Curation at a parent.** With no children in the prompt, `update-wave` at
   `infrastructure` reconciles child memory only if it goes and reads it.
4. **Leaf shorthand.** Convenient with five Waves. A source of "which release"
   as soon as two exist.
5. **Sidebar label.** `release` is short and ambiguous across parents. The full
   name is long and unambiguous.

## Boundaries

| Question | Owner |
|---|---|
| Identity, registry, rename, Project moves, how release Runs get a subject | LOO-329 |
| Which files a Run reads, order, checkout, size warnings, Run record | LOO-331 |
| Wave file name (`GOAL.md` or `<NAME>.md`) | LOO-329, open |
| Name forms, labels as shown, tree in CLI and app, the placement rule | LOO-330 |

Product needs two things from the others: `parent` and the reads list
available from files alone, and one composition path shared by the prompt and
`lf wave status`.

## Scope

- In scope: name forms and resolution, the two labels, the tree in
  `lf wave list`, Reads in `lf wave status`, sidebar, breadcrumb, Wave page,
  the placement rule in two skills.
- Out of scope: identity and migration; prompt composition rules; rename
  mechanics; a memory command; entry-level tooling; making release a Wave;
  splitting any memory file.

## Done when

For this Task: Jack Heart completes review-design, and the three designs use
one vocabulary.

For the build, in a fixture where `infrastructure/release` is a Wave:

- `lf wave list` shows it indented under `infrastructure`.
- `lf wave status infrastructure/release` Reads and the recorded prompt of a
  release Task list the same files, order, and labels.
- `lf wave status release` succeeds with an echo while one Wave matches, and
  lists candidates when two do.
- The sidebar and breadcrumb show the nesting.

## Forbidden outcomes

- A stored relative or leaf name.
- An ambiguous name that resolves to the first, newest, or nearest match.
- A Reads list computed differently from the prompt.
- A file in a prompt with no Wave name and label on it.
- A `lf memory` command, a memory index, or a cache.
- A Project tier or a second hierarchy in the UI.

## Internal slices

1. **Name and list.** Resolution rules; tree in `lf wave list`; `parent` in
   JSON.
2. **Reads.** Labels in the prompt; Reads in `lf wave status`. Depends on
   LOO-331's gatherer.
3. **Teach.** The placement rule in `update-wave` and `record-learnings`.
4. **Show.** Sidebar nesting, breadcrumb segments, Wave page lists.

## This slice

This design and its review. No code.

## Slice ledger

- 2026-09-28: Kickoff draft, commit `e15e3a03f`.
- 2026-09-28: Jack Heart gated this Task on LOO-329: "i think we should
  probably gate this on the infra task for now".
- 2026-09-28: Review-design. Rewritten to Jack's direction from the LOO-329
  review and narrowed to Product. Corrected the kickoff claim that relocation
  carries path-nested children; it carries registry children only
  (`controller/wave/relocate.rs`, `plan_moves`).

## Measure

Not a token change; LOO-331 owns that instrument. Product's check is the
walkthrough: Jack names release without a file path, finds it in the sidebar,
and states what a release Run reads from one screen.
