# Recorded answers on kept Review pages

Task 1c4698. Follow-up to d4dd19 (PR #2517).

## What to build

A kept Review page shows which option was picked and what was typed, read-only.
A choice or multiselect shows its picked buttons pressed; a question shows its
answer as text in place of the box. A control with no recorded answer looks as
it does today: visible, disabled, nothing pressed.

Shape: **additive series.** This plan details the keystone. Follow-ups are
intent only.

## Measured before (this Machine, 2026-12-31)

`python3 -I .lf/scratch/measure.py` against `~/.lf/loopflow.db` (read-only)
and `~/.lf/review`:

| | count |
|---|---|
| compiled kept pages | 490 |
| with stamped `controls` | 328, across 172 Works |
| controls on those pages | 1,171 |
| controls whose reply prefix appears in any steer for that Work | **0** |
| steers anywhere carrying a page control reply | 14 of 20,160 (12 Works, Nov 28 – Dec 4, none with kept pages) |

Review decisions on this Machine now arrive as prose Task comments, mostly from
a Session standing in at a checkpoint. d4dd19's own ship-review was answered
`Accepted 1a (…) and 2a (…)`, which names an Open-questions list, not the
`f1`/`f2` buttons. Nothing can map that to a button without judgment.

So the keystone is exact and cheap, and on today's habits it fills nothing. It
is still the substrate any other source of answers needs (stamp shape, runtime
rendering, screenshots). Whether to build it before a source exists is the open
question in `questions.md` §1.

## Observations the design rests on

- Page replies leave as text. Browser pages and Desktop chat both send
  `steer.send`; a Work target is saved as a Task comment and a `steers` row
  (`source` `comment:<id>`, body after a `Comment <id> by <who>:` line).
  A reply pasted into a terminal is recorded nowhere.
- The compiled stamp already carries the contract: `controls[]` with `kind`,
  `id`, `reference` (the exact reply prefix, `` `<path>` § <label>: ``) and
  `options[].{value,reply}` (`rust/loopflow/src/lf/commands/page/controls.rs`).
  A reply is `reference` + option replies joined by `, `, or + the answer.
  `ReviewPage.Control.reply(for:)` in Swift builds the same string.
- Retention re-reads the page from the checkout on every call (merge, prune,
  retirement), so it is idempotent and later calls see later replies.
- `html.lf-retained :is(button,…):disabled` outranks `button[aria-pressed="true"]`,
  so a pressed button on a kept page currently renders grey.

## Data structures

Stamp, written by retention:

```json
"retained": {
  "unkept": {"gone.png": "Its file was gone when this page was kept."},
  "answers": [
    {"kind": "choice", "id": "f2", "values": ["File Task"]},
    {"kind": "multiselect", "id": "areas", "values": ["cli", "docs"]},
    {"kind": "question", "id": "why", "values": ["Ship it after the rename."]}
  ]
}
```

One answer type for all three kinds, matching `Control.selected(in:) -> [String]`.
`values` holds option `value`s (what `buttonValue(btn)` compares), not `reply`s.
`answers` present and empty means replies were read and none matched; `answers`
absent means the replies could not be read, or the page was kept before this
change. The runtime renders both the same; the bytes keep the difference.

## Key functions

`rust/loopflow-storage/src/sqlite/steers.rs`

```rust
/// Unretracted reply texts for a Work and its Sessions, oldest first,
/// latest revision per source. Does not initialize or migrate the store.
pub fn read_work_replies_at(database: &Path, work: &WorkId) -> StoreResult<Vec<String>>
```

Modeled on `workspaces::read_workspaces_at` (`open_unmigrated`, one savepoint).
Rows: `task_id` or `wave_id` is the Work, or `session_id` is one of its
`agent_sessions`; `retracted_at IS NULL`; `LATEST`; sources `update:`,
`notice:`, `breakpoint:` and `task-definition:` excluded (Loopflow wrote those).

`rust/loopflow-execution/src/ops/review_evidence.rs`

```rust
fn recorded_answers(controls: &[Control], replies: &[String]) -> Vec<Answer>
fn retain(home: &Path, id: &str, checkout: &Path, replies: Option<&[String]>) -> Result<()>
```

- `retain_from_checkout` keeps its signature and four call sites; it reads the
  replies once via `database_path_from_env()` and warns on failure (`None`).
- `Stamp` gains `controls`. `recorded_answers`, per control: newest reply
  first, last occurrence of `reference` first; take the first that parses.
  - choice: the longest option `reply` that prefixes the remainder and is
    followed by whitespace or the end.
  - multiselect: the same, repeated while the next characters are `, `.
  - question: the remainder up to the first of `` (N) ` ``, ` [already ran:`,
    a newline, or the end; trimmed; empty does not count.
  - Two controls on a page with the same `reference` and the same options
    cannot be told apart: neither gets an answer.
- `retained_marker` serializes `answers` with the same `<` escaping. The reserve
  is the worst-case `unkept` plus the actual answers. If that does not fit, try
  again without answers (warn); if that does not fit, the page stays untouched
  as today.

`rust/loopflow-definitions/src/builtins/page/runtime.js`, in the retained
branch before disabling: for each answer find `[data-<kind>="<id>"]`; set
`setPressed(btn, values.includes(buttonValue(btn)))` on its buttons; for a
question replace the `textarea`/`input` with `<p class="lf-answer">`.

`base.css`: `html.lf-retained button[aria-pressed="true"]:disabled` restores the
accent fill and text; `.lf-answer` is body text, pre-wrapped, no box.

## Constraints

- No migration, no wire DTO, no protocol bump. The stamp is page data.
- Exact matching only. No fuzzy match, no reading of prose, no time window: a
  reply applies when the kept build still asks the same question with that
  option (`questions.md` §2).
- `lf` adds nothing to a live page; answers appear only on kept copies.
- A failed reply read never drops or delays keeping the page.

## Demo

On a Task whose ship-review page has a choice: open the page with
`lf page show .lf/scratch/ship-review.html`, click **File Task**, send. Land the
Task. In Desktop open the Work under **Landed** → the page: **File Task** is
filled, the other two are grey, nothing is clickable. Then:

```bash
lf work review <ID> --page .lf/scratch/ship-review.html | grep -o '"answers":\[[^]]*\]'
```

prints `"answers":[{"kind":"choice","id":"f2","values":["File Task"]}]`.

## How to verify (headless)

```bash
cargo test -p loopflow-execution --lib ops::review_evidence::   # matcher, reserve, fallback
cargo test -p loopflow-storage --lib sqlite::steers::           # Work + Session replies, retracted and superseded excluded
cargo test -p loopflow --test page_tests page_runtime_renders_retained_pages_as_records
cargo test -p loopflow --test served_reads retain                # steer before merge → answers in kept bytes
```

Matcher cases that must fail when the feature breaks: `Yes` vs `Yes, later`
options; a later reply overriding an earlier one; a retracted reply ignored; a
label changed since the reply (no answer); a question followed by item `(2)`;
the real comment shape with the `Comment … by …:` line and trailing
`<!-- loopflow-steer:… -->`.

Real store: rerun `measure.py` after the change with the matcher's rule; expect
0 today, and >0 once a reply is sent from a page on a Work that is then kept.

## Visual Intent

No Swift view changes; the kept page renders inside the existing Desktop and
Mobile Review hosts, so screenshots are still the check.

- **Chrome budget.** None added or removed. No header, badge, or caption for
  answers.
- **Hierarchy.** In a squint the picked button is the only filled control in
  its group; unpicked options recede as today. A question's answer reads as
  body text under its label, not as a field.
- **Surfaces and themes.** Page tokens only: `--lf-accent`, `--lf-accent-text`,
  `--lf-surface-muted`, `--lf-text`. No green, no new color, no check glyph.
- **Visual verification.** Extend `RetainedPageFixture.compiled` with one
  answered choice and one answered question; `readsAsRecord` asserts
  `[data-choice] button[aria-pressed="true"]:disabled`. Re-render the retained
  Desktop and iOS captures and inspect them in Loopflow Dark, Loopflow Light,
  and Terracotta.

## Delete — do not maintain

Nothing is retired. Do not add: a second answer store, a build-id column on
steers, or answer state on the live page.

## Slices (riskiest first)

1. **Render.** `retained.answers` in the runtime and CSS, `page_retained.mjs`,
   Swift fixture, screenshots in three themes. Hand-written stamp; no Rust.
2. **Match.** `Stamp.controls`, `recorded_answers`, marker and reserve, unit tests.
3. **Read.** `read_work_replies_at`, wire into `retain_from_checkout`,
   `served_reads` end-to-end test.
4. **Docs.** `docs/work.md` and `docs/surfaces.md`: kept pages show recorded
   answers; answers given in prose or pasted into a terminal are not shown.

About 350 lines with tests. One PR.

## Follow-ups (intent only)

- **A source for prose decisions.** Let whoever answers a checkpoint in words
  (a person in chat, a Session standing in) also record which options were
  chosen, in the page's own reply form, so it lands in the same steers and this
  keystone picks it up. This is what would move the measured 0.
- **Answers on the open Work.** The same rendering on a live page after its
  reply was sent, so a reopened ship-review shows what was already decided.

Wave: already placed under LOO-1270 in `flow`.
