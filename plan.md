# Match Work IDs by their leading characters

Task 1c12d3. Indivisible change, one PR, `desktop` flow (Swift matcher changes; no pixels change).

## Problem (observed)

Search treats a Work ID as text to search inside. IDs are 32 hex characters, so
short terms hit nearly everything, and every Work minted on one Machine shares
its last eight characters (`…6c667700`).

Measured on the live store, `lf work ls --json <term>` in this repository:

| term | rows | rows matched only inside an ID | of those, ID begins with term |
|---|---|---|---|
| `67` | 62 | 51 | 0 |
| `a8` | 47 | 42 | 1 |
| `12` | 72 | 16 | 0 |
| `6c66` / `667700` | 27 | 21 | 0 |
| `ac3` | 3 | 3 | 0 |

Two things the brief did not name:

- **The CLI leaks through a second column.** Local Work stores
  `issue_identifier = 'lf-' || <32 hex>` (`work_records.rs:810`), and the list
  filter runs `instr` over it. Anchoring `w.id` alone fixes nothing in
  `lf work ls`.
- Desktop never sees that stored form (wire `tracker` is null for local Work),
  so there only `work.id` leaks.

## What to build

One rule, in both places:

> A term finds Work by ID only when the ID **begins** with it. The kind prefix
> (`repo_`, `proj_`, `task_`) is optional and dashes are ignored.

| ID | finds it | does not |
|---|---|---|
| `1c12d39f-671e-8dda-afd7-61a16c667700` | `1c12d3`, `1C12D39F-67`, `1c12d39f67`, full ID | `671e`, `667700`, `c12d` |
| `task_a80074415fa6…` | `a80074`, `task_a8`, `task_` | `0074`, `ask_a8` |
| `repo_30115cfb…` | `301`, `repo_301` | `115c`, `repo_101` |

Titles, short names and tracker identifiers (`LOO-12`, `913`) keep matching
anywhere in the text. A term that is only dashes matches no ID.

## Demo

```bash
lf work ls 667700     # before: 27 rows. after: no Work
lf work ls 1c12d3     # this Task, and nothing matched by ID alone besides it
lf work ls lf-1c12d3  # still this Task
```

Desktop ⌘K and the Portfolio filter: `667700` shows no Work rows, `1c12d3`
shows this Task, `a80074` shows LOO-1270.

## Rust: `rust/loopflow-storage/src/sqlite/work_tree.rs`

`work_list` binds one more parameter: the term lowercased with dashes removed
(`?12`; `?6` stays the lowercased term). The text clause becomes:

```sql
AND (?6='' OR instr(lower(w.issue_title),?6) OR instr(lower(w.short_name),?6)
  OR (w.issue_identifier IS NOT {LOCAL_IDENTIFIER} AND instr(lower(w.issue_identifier),?6))
  OR (?12<>'' AND (leads({ID_KEY})
        OR (kind-prefixed AND leads(substr({ID_KEY},6)))
        OR leads(replace(lower(w.issue_identifier),'-','')))))
```

- `ID_KEY` = `replace(lower(w.id),'-','')`.
- kind-prefixed = `substr(w.id,1,5) IN ('repo_','proj_','task_')`, the same
  closed list as `uuid_id!(WorkId, …)` in `loopflow-model/src/id.rs`.
- `LOCAL_IDENTIFIER` = `'lf-' || replace(replace(w.id,'task_',''),'-','')`,
  the same test `TaskIdentifiers::short` makes in `children.rs`. A local
  identifier is an ID spelling, so it is only ever tested from its start;
  that test is what keeps `lf-1c12d3` working with no query rewriting.
- `leads(x)` is `substr(x,1,length(?12))=?12`, a format helper, not a SQLite
  function (the store registers none).

Filtering stays in SQL because the closed page applies `LIMIT` after it.

CLI help for `[QUERY]` and `docs/work.md:210` say: title, name or tracker
identifier contains the text, or the Work ID starts with it.

## Swift: `swift/LoopflowMac/Work/WorkTreeProjection.swift`

IDs leave the search buffer. One allocation-free function is the whole rule:

```swift
extension PreparedQuery {
    let idNeedle: [UInt8]?            // ASCII-lowercased, dashes dropped; nil if empty or non-ASCII
    func leadsID(_ id: String) -> Bool // walks id.utf8, skipping dashes; tries offset 0, then past a kind prefix
}
```

- `idNeedle` is built for every locale. IDs are machine strings, so the
  Turkish/Danish guard on the ASCII fast path does not apply to them.
- `WorkSearchIndex.Slot` loses `idRange`; `init` stops appending IDs
  (about 36 bytes per Work). `Matcher.match` calls `query.leadsID(work.id.rawValue)`
  for `.identity`. A mismatch usually exits on the first byte, cheaper than
  the `memmem` it replaces.
- `WorkPalette`: a visit missing from the snapshot has only its ID and today
  matches it as keyword text. It matches with `leadsID` too, so one rule covers
  every Work row. Exact-identity ranking (`identityPositions`) is unchanged.
- Unchanged: `.identity` matches still do not carry descendants; tracker
  identifiers still use the buffer.

## Delete — do not maintain

- `Slot.idRange` and the ID append in `WorkSearchIndex.init`.
- `instr(lower(w.id),?6)` and the unconditional `instr` over `issue_identifier`.
- Test references that model ID search as `localizedStandardContains`
  (`WorkSearchProjectionTests.swift:143`, `:269`); they become `leadsID`.

Must survive: full-ID search (`parent_id_only`, `deep_target_99`, `ITEM`
fixtures all still match from the start), exact identity leading ⌘K past the
80 cap, `lf work show`/selector resolution (untouched, already prefix-based).

## Verify

One case table, `tests/fixtures/work_id_search.json`
(`[{ "id", "term", "matches" }]`, the rows above plus a dashes-only term and
uppercase), read by both sides so SQL and Swift cannot drift:

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-storage --lib work_tree:: < /dev/null
```
Expected: a new test inserts each fixture ID with a non-matching title, runs
`work_list` with `text`, and gets exactly the `matches: true` rows; a second
asserts a tracker identifier still matches mid-text and a local `lf-` one does
not. `query_plans` still passes.

Swift: `WorkSearchProjectionTests` reads the same table through
`PreparedQuery.leadsID`, `catalog(matching:)` and the palette, including with a
`tr` locale. Re-run `DesktopLatencyMeasurement` filter timing; expect no
regression.

After: re-run the measurement table; the third column should fall to the
fourth.

## Slices

1. Fixture table + SQL clause + Rust test (the stored-identifier leak is the
   least obvious part).
2. `leadsID`, drop `idRange`, palette stale visits, Swift tests.
3. Help text and `docs/work.md`.

## Visual Intent

- **Chrome budget.** No chrome added, folded or removed.
- **Hierarchy.** Unchanged; ⌘K and Portfolio show fewer rows for hex-like terms.
- **Surfaces and themes.** No new primitives; existing `PaletteShell` rows and `InputField`.
- **Visual verification.** Screenshots of ⌘K for `667700` (no Work rows) and
  `1c12d3` (one) in Loopflow Dark, Loopflow Light and Terracotta.

## Not in this change

Mobile lists do not search IDs. The Portfolio's unbound Workspace and Session
rows match their own IDs as text; those are not Work IDs.
