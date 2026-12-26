# One name for the repository set: Portfolio scope and standing sentences

Task 76ee0a. Follow-up from 8b8381 (PR #2236) ship-review Q2 → 2b: "align
Portfolio/Repositories naming". Indivisible, one small PR (~40 changed lines
plus docs and fixtures). Flow: `desktop`.

## Observations

- **Portfolio → Projects** and **Go → Repositories** show the same set. Both
  come from one `WorkTreeProjection.portfolioRows` call
  (`RepositoriesStore.swift:58` filters it to `isRepository`). The set has two
  names: "Projects" in Portfolio, the sidebar and docs; "Repositories" in the
  window, its confirmation copy (`"This card stays in Repositories."`) and the
  Rust run error (`"Choose Add repo in Repositories…"`).
- "Portfolio" has two meanings. In Desktop it is the view of all Work (`M`).
  In Rust copy it is one Machine's repository membership:
  `"Not in this Machine's portfolio ({path})."` (`ops/machine_state.rs:130`)
  and `"Removed from this Machine's portfolio ({path})."`
  (`repository/location.rs:154`). Desktop renders these sentences verbatim on
  set-aside rows in **Portfolio → All records**
  (`WorkOutlinerTable.swift:47`), so a row sitting in Portfolio says it is not
  in the portfolio. `lf work ls --all` prints the same sentences under
  `Set aside (N)`, and the removed sentence leads the `checkout_missing` run
  error.
- The Repositories window already has words for both facts and never says
  "portfolio": **Use a manual list**, `Showing a manual list.`,
  **Remove** / **Remove from this Mac**, **N set aside**.
- Only repositories are ever set aside (`setAside ∩ topLevelIds`). A
  non-repository top-level row is possible in the tree but none exists in the
  live store today (the only root under My Work is `loopflow`).

## What to build

One name per thing, taken from the Repositories window.

| Where | Before | After |
|---|---|---|
| Portfolio scope switch | `Projects │ All records` | `Repositories │ All records` |
| `not_selected`, manual mode | `Not in this Machine's portfolio (/src/other).` | `Not in this Machine's manual list (/src/other).` |
| `not_selected`, removed | `Removed from this Machine's portfolio (/src/old).` | `Removed from this Machine's repositories (/src/old).` |

"Portfolio" then means only the Desktop view. The config key `portfolio`, the
`portfolio.get` / `portfolio.set` RPCs and the Rust `Portfolio` types keep
their names: they are identifiers, released `~/.lf/config.yaml` reads the key,
and docs that name the key (`docs/config.md` "Repository portfolio") stay.

The manual-list sentence names the cause, so the fix is readable from the row:
**Add repo** or **Show every repository again**. The removed sentence says
"repositories", not "Machine", so it cannot read as deleted files.

## Demo

1. `lf config set --global portfolio '{mode: manual, paths: [~/src/loopflow]}'`
   on a Machine with a second checkout.
2. Desktop, press `M`. The switch reads **Repositories │ All records**, and
   Repositories lists exactly the cards in **Go → Repositories**.
3. Choose **All records**. The second repository's row reads
   `Not in this Machine's manual list (~/src/other) · <Machine>`.
4. `lf work ls --all` ends with the same sentence under `Set aside (1)`.

## Changes

**Swift**

- `WorkOutlinerView.swift:99`: segment title `"Repositories"`.
- `PortfolioScope.projects` → `.repositories`, raw value pinned:
  `case repositories = "projects"`. `desktop-preferences.json` stores the raw
  value and a failed decode deletes the whole file (`DesktopPreferencesStore.load`),
  so the stored word stays. Call sites: `DesktopPreferencesStore.swift:13,41`,
  `WorkTreeProjection.swift:288,877`, `WorkPortfolioTests.swift:326`.
- Comment at `WorkTreeProjection.swift:787` ("share Projects visibility") →
  Repositories.

**Rust**

- `ops/machine_state.rs:130` and `repository::location::removed_sentence`:
  new sentences. Both stay the only source; Swift keeps rendering `sentence`
  verbatim.
- Doc comments that reach the schema: `portfolio.rs:49` ("outside this
  Machine's portfolio" → "outside this Machine's manual list") and
  `contract/machine_state.rs:73` ("which repositories Projects leaves out" →
  "…Repositories leaves out").
- Tests and fixtures that quote the sentences: `machine_state.rs:450`,
  `location.rs:619`, `server/service.rs:3584`,
  `loopflow-execution/tests/fixtures/dto/server/machine_stated.json`,
  `tests/fixtures/dto/contract_machine_state.json`. Regenerate
  `tests/fixtures/dto/server_schema.json` with
  `cargo run -p loopflow --bin lf -- server describe --json`.

**Docs** (write-docs step)

- `docs/surfaces.md` lines 179, 229–245, 252, 321, 654: **Projects** scope →
  **Repositories**. Where a sentence would then say "Repositories" for both
  scope and window, say it once: the scope and the window list the same
  repositories.
- `docs/server.md:762`, `docs/config.md:467,785`, `docs/ops.md:463`,
  `docs/view-ontology.md:163–164`, `.lf/qa/iphone-simulator.md:81`: quoted
  sentence and "Machine's portfolio" prose.
- `release/` notes are shipped records; leave them.

## Constraints

- State sentences live once in Rust and travel on the wire; no Swift-side
  rewriting of `sentence`.
- No wire shape changes: `standing` values, DTO keys and RPC names are
  untouched. Only string contents and schema descriptions move.
- A Desktop older than the server shows the new sentences unchanged, and a
  newer Desktop shows an older peer's old sentence until that Machine
  upgrades. Both read correctly; no skew handling.

## Delete — do not maintain

Nothing structural. The words "this Machine's portfolio" must not survive in
person-visible copy or docs prose after this change; `git grep -n "Machine's portfolio"`
returns only `release/` if anything.

## Visual Intent

- **Chrome budget.** No chrome added, folded or removed. The scope switch
  keeps its place at the head of Portfolio's one control row; one segment
  grows from 8 to 12 characters.
- **Hierarchy.** Unchanged: the outliner table dominates, the control row
  recedes. At narrow widths the status chips already collapse to a dropdown
  (`ViewThatFits`); the longer segment must not clip or push the filter field
  under its 124 pt minimum.
- **Surfaces and themes.** Reuses compact `SegmentedSwitch`, `FilterChip`,
  `InputField`, and `MetaLine` for the row sentence. No colour or new
  primitive.
- **Visual verification.** `uv run python scripts/loopflow-dev.py screenshots`;
  inspect `portfolio`, `portfolio-all-records` and `portfolio-unread` at narrow
  and wide in Loopflow Dark, Loopflow Light and Terracotta. Check the switch
  label fits and the All records set-aside row shows the new sentence unclipped
  (or clipped with the hover tooltip intact).

## How to verify

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib ops::machine_state:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib repository::location:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --lib server::schema:: < /dev/null
git grep -n "Machine's portfolio" -- . ':!release'      # no output
git grep -n '"Projects"' -- swift/LoopflowMac            # no output
```

Expected: tests pass with the new sentences, the schema fixture matches
`server describe`, both greps are empty. Swift contract tests
(`ContractFixtureTests`, `ServerProtocolTests`) and screenshots run in the
flow's qa step.

## Slices

1. Rust sentences, tests, fixtures, regenerated schema.
2. Swift label and enum case; screenshots.
3. Docs.

## Not in this change

- **"Project" for a repository root elsewhere.** Docs and code still describe
  the sidebar as a "project tree (`project → area → Work`)", with
  `projectCatalog`, `projectLabels`, and the snapshot scene "Projects sharing a
  name". That is tree vocabulary, not the scope name, and it collides with
  tracker Projects and the **Project & Wave Config** settings pane. Renaming it
  is a wider vocabulary decision; see `questions.md`.
- Renaming the `portfolio` config key or RPCs.
