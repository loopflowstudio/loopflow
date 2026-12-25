# Match Work IDs by their leading characters

Task `1c12d3`. Indivisible change, one PR, `desktop` flow (Swift matcher changes; no pixels change).

## Outcome & demo

Short and hex-like search terms stop returning mid-UUID noise in `lf work ls` and Desktop search (Portfolio, ⌘K, and Work pickers).

**Rule (shared across SQLite and Swift):**
Every Work ID has one **search key**: the ID lowercased, minus its kind prefix (`repo_`, `proj_`, `task_`, the list `WorkId` accepts), minus dashes. It is the same string `lf work ls` prints the first six characters of. A term gets the same treatment (lowercased, one leading `repo_`/`proj_`/`task_`/`lf-` spelling dropped, dashes dropped) and matches a Work ID only when the key **begins** with what is left. Nothing left (`---`, `task_`, `lf-`) matches no Work ID. The kind spelled in a term is not compared (`task_301` finds `repo_301…`), as in `WorkSelector`. Titles, short names, and tracker identifiers of tracker-linked Work (`LOO-12`, `913`) keep matching anywhere in the text.

The kind prefix is never searchable text: 282 of 309 open rows have `task_` IDs, so a rule that lets a term lead the stored ID from byte 0 returns 284 rows for `task` (61 by name) and 290 for `ta` (108 by name).

| ID | matches | does not match |
|---|---|---|
| `1c12d39f-671e-8dda-afd7-61a16c667700` | `1c12d3`, `1C12D39F-67`, `1c12d39f67`, full ID | `671e`, `667700`, `c12d`, `---` |
| `task_a80074415fa642f6b74ebbda211093b6` | `a80074`, `task_a8`, `lf-a800`, `repo_a8` | `0074`, `ask_a8`, `task_`, `task`, `ta`, `t` |
| `repo_30115cfb3a8ecb51494082029703a1fa` | `301`, `repo_301` | `115c`, `repo_101` |
| `proj_9f8c10475f0c41009df333cd81174f59` | `9f8c`, `proj_9f8c` | `5f0c`, `roj_9f` |

**Measured on the live store (`~/.lf/loopflow.db`, 309 open Work rows in `loopflow`):**

Two placeholder formats live in `tasks.issue_identifier` (`lf-<32 hex>` for local Work via `work_records.rs:810`, and `work:<uuid>` for migrated Areas/Waves). Both are derived from the ID, so searching them mid-text leaks mid-UUID hits. `tasks.external_issue_id IS NOT NULL` separates them exactly: across the whole store, 2104 tracker identifiers are all linked and 705 placeholders (633 `lf-`, 72 `work:`) are all unlinked, and the writer (`work_records.rs:1341`) sets both columns from the same `work_links` row.

| term | current `work_list` | after (probe on live DB) | why |
|---|---:|---:|---|
| `67` | 57 | 6 | drops mid-UUID hits including `work:<id>` Areas (`apps`, `flow`) |
| `a8` | 44 | 1 | drops mid-UUID hits including `work:<id>` (`foundations`); keeps `task_a80074…` |
| `667700` | 21 | 0 | drops shared Machine UUID suffix |
| `4071` | 1 | 0 | drops mid-UUID hit in `work:cb366067-4821-4071-…` (`flow`) |
| `work:` | 6 | 0 | drops synthetic Area placeholder |
| `lf` | 53 | 36 | drops 17 unrelated local Tasks whose titles lack `lf` |
| `lf-` | 24 | 3 | drops 21 unrelated local Tasks; keeps titles containing `lf-` |
| `lf-1c12d3` | 1 | 1 | explicit `lf-` spelling still finds this Task |
| `1c12d3` | 1 | 1 | leading UUID prefix finds this Task |
| `LOO-1270` / `1270` | 2 / 2 | 2 / 2 | tracker identifiers still match anywhere |
| `task` | 284 | 61 | drops 223 rows matched only by the `task_` kind prefix |
| `ta` | 290 | 108 | same |
| `task_` | 282 | 1 | one title contains `task_` |
| `task_a8` | 1 | 1 | kind spelling still accepted in front of the key |

(Probe population: the 309 open rows; `lf work ls` adds a few context parents, so it prints 286 for `task` today.)

**Headless acceptance check:**

```bash
# Shared fixture + Rust SQLite contract & query plans
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-storage --lib work_tree:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-storage --lib query_plans::tests::a_wave_lists_tasks_and_sessions_by_index < /dev/null

# Live CLI demo
lf work ls 667700     # before: 21 open rows; after: no Work
lf work ls 4071       # before: flow (via work:<uuid>); after: no Work
lf work ls 1c12d3     # this Task only
lf work ls lf-1c12d3  # this Task only
lf work ls task       # before: 286 rows; after: only Work named with "task"

# Swift contract + Desktop surfaces
swift test --package-path swift --filter WorkSearchProjectionTests
swift test --package-path swift --filter WorkPortfolioTests
```

## Noun inventory

| Noun | Disposition | Reason / target |
|---|---|---|
| `WorkSearchIndex.Slot.idRange` | `deleted` | IDs leave `ASCIISearchBuffer`; `Matcher.match` calls `query.leadsID(work.id.rawValue)` directly (~36 B/Work saved, no `memmem`). |
| `PreparedQuery.idNeedle` & `leadsID(_:)` | `survives` (new) | Locale-independent search-key bytes of the term (lowercased, one `repo_`/`proj_`/`task_`/`lf-` spelling dropped, dashes dropped) + zero-allocation UTF-8 prefix scan that starts past the ID's kind prefix. One comparison, no retry at a second offset. Distinct from `asciiNeedle`/`matches`, which is locale-guarded substring prose search. |
| `WorkPaletteController.CatalogItem.missingWork(WorkId)` | `survives` (new) | Splits stale Work visits out of `.keywords(Result, String)` so stale visits match via `leadsID` instead of substring text search. |
| `WorkPaletteController.Catalog.identityPositions` | `survives` | Exact full ID / tracker identifier ranking ahead of the 80-row palette cap; distinct from prefix filtering. |
| `WorkListQuery.text` (`?6`, `?12`) | `survives` | Existing query field; `work_list` binds `?12` (the term's search key) alongside `?6` (lowercased) with no struct or CLI flag change. |
| `tasks.issue_identifier` synthetic placeholders (`lf-<hex>`, `work:<id>`) | `collapsed` | Not searched: the identifier is searched only when `w.external_issue_id IS NOT NULL`. No string-shape test of the placeholder formats. |
| `lf-<hex>` as a search spelling | `collapsed` | Was a gated three-condition SQL clause against `issue_identifier`. Now one more prefix dropped from the term in both engines, the spelling `WorkSelector::parse` already accepts. |
| Search key of a Work ID | `survives` (existing) | `children.rs::work_hex` already computes it for the printed short ID. `work_hex` strips only `task_`; search strips all three kinds. Reuse or widen it for the term; do not add a second helper. |
| Kind prefix as matchable text (`task_` finds every `task_` ID) | `deleted` | 282 of 309 open rows; it is storage spelling, shown nowhere. |
| `tests/fixtures/work_id_search.json` | `survives` (new) | Single cross-language contract table read by both Rust (`work_tree::`) and Swift (`WorkSearchProjectionTests`) so SQL and Swift cannot drift. |

No SQLite migration, no wire DTO change, no new CLI flags.

## Source of truth & affected surfaces

**Canonical rule:** `tests/fixtures/work_id_search.json` (`[{ "id", "term", "matches" }]`) pins the shared contract. Both engines implement it without runtime coupling:

1. **Rust SQLite — `rust/loopflow-storage/src/sqlite/work_tree.rs` (`SqliteStore::work_list`)**
   - Binds `?12` = the term's search key, computed in Rust (lowercase, drop one leading `repo_`/`proj_`/`task_`/`lf-`, drop `-`). `?6` stays the lowercased term.
   - Text predicate:
     ```sql
     AND (?6='' OR instr(lower(w.issue_title),?6) OR instr(lower(w.short_name),?6)
       OR (w.external_issue_id IS NOT NULL AND instr(lower(w.issue_identifier),?6))
       OR (?12<>'' AND substr({WORK_KEY},1,length(?12))=?12))
     ```
     - `WORK_KEY` = `replace(lower(CASE WHEN substr(w.id,1,5) IN ('repo_','proj_','task_') THEN substr(w.id,6) ELSE w.id END),'-','')`
   - Stays in SQL so `--closed` pagination (`LIMIT ?10`) runs after filtering.
   - Consumers: `lf work ls [QUERY]` (open, `--closed`, `--subscribe`), `ops::work::inventory`. (`lf work ls --all` rejects `[QUERY]` in `list_saved` and has no search path.)

2. **Swift — `swift/LoopflowMac/Work/WorkTreeProjection.swift` & `WorkPalette.swift`**
   - `PreparedQuery` adds `let idNeedle: [UInt8]?` (ASCII-lowercased bytes, one leading `repo_`/`proj_`/`task_`/`lf-` dropped, `0x2D` dropped; `nil` if nothing is left or any byte is `>= 0x80`) built unconditionally for every locale (the `tr`/`da`/collation guard applies only to `asciiNeedle` for prose).
   - `PreparedQuery.leadsID(_ id: String) -> Bool` walks `id.utf8` (using `withContiguousStorageIfAvailable` with UTF-8 index fallback for bridged `NSString`), starting at offset 5 when `id` begins with ASCII case-insensitive `repo_`, `proj_`, or `task_` and at 0 otherwise, skipping `0x2D`, comparing ASCII-lowercased bytes against `idNeedle`.
   - `WorkSearchIndex.Matcher.match(_:)` tests `query.leadsID(work.id.rawValue)` for `.identity`. `.identity` still does not carry descendants; tracker identifiers stay in `ASCIISearchBuffer`.
   - `WorkPaletteController.Catalog` stores stale Work visits as `.missingWork(WorkId)` and matches them with `prepared.leadsID(id.rawValue)`.
   - Consumers: Portfolio filter & `setAsideMatchLabel` (`WorkOutlinerView`), ⌘K (`WorkPalette`), and Work pickers (`WorkDetailView`, `WorkRoutingMatrixView`).

3. **Docs & CLI help**
   - Edited docs: `docs/work.md` (`lf work ls` search example and matching rule), `docs/surfaces.md` (Portfolio / ⌘K / Work pickers search bullet).
   - Remaining for implementation: `rust/loopflow/src/lf/mod.rs` (`TaskListArgs::query` doc comment).

**Absent & edge states:**
- Empty query: bypasses matcher (`?6 = ''` in SQL; early return in Swift).
- Query with an empty search key (`"---"`, `"task_"`, `"lf-"`): `?12 = ''` / `idNeedle == nil` → matches no Work by ID, still searches titles/short names/tracker identifiers.
- Non-ASCII query (`"café"`, `"⌘k"`): `idNeedle == nil` → matches no Work by ID; prose search behaves as before.
- Opaque historical ID with no kind prefix (`deep_target_99`, test fixtures only; the live store has none among 2890 rows): key is the whole ID, so it matches from its first character.
- Special collation locales (`tr_TR`, `da_DK`): `idNeedle` still builds and matches ASCII Work IDs (`"ITEM"` finds `"item"` under `tr_TR`).

**Sibling surfaces checked (unchanged):**
- `lf work show` / `WorkSelector` (`loopflow-model/src/id.rs`, `work/ancestry.rs`): already exact/prefix-based (`4..=32` hex chars).
- Desktop `#` chat completions (`SessionChatCompletions.work`): searches `tracker?.identifier` and `title` only, never `work.id`.
- Desktop unbound Workspaces & Sessions (`WorkOutlinerView.unboundRows`, `WorkPalette`): search `ws_`/`session_` IDs as text; not Work IDs.
- Loopflow Mobile (`TaskListView`, `MobileRepositoryPicker`): searches title/worktree/repo name/path only; does not search Work IDs.

## Boundaries & security

- **Query plan & scale:** `EXPLAIN QUERY PLAN` on the live store confirms the exact same indexed plan (`SEARCH tasks USING INDEX sqlite_autoindex_tasks_1` + `idx_tasks_repository`, zero table scans). `query_plans::tests::a_wave_lists_tasks_and_sessions_by_index` remains green.
- **Desktop latency:** Drops ~36 B/Work from `ASCIISearchBuffer` and replaces `memmem` on IDs with an allocation-free prefix check that exits on byte 0 for most mismatches. Re-run `DesktopLatencyMeasurement` to confirm no regression in `outliner_filter_draw` or `palette_query_draw`.
- **Security & privacy:** Pure local read-only text matching. No auth, secrets, outbound data, credential forwarding, sync, or install/release changes. `lf security-review` is not needed.

## What goes

- `WorkSearchIndex.Slot.idRange` and the `buffer.append(work.id.rawValue)` call in `WorkSearchIndex.init`.
- Any match of a term against the kind prefix of a stored ID (`task`, `task_`, `repo`).
- `instr(lower(w.id),?6)` and the unconditional `instr(lower(w.issue_identifier),?6)` in `rust/loopflow-storage/src/sqlite/work_tree.rs`.
- Stale Work visits routed through `CatalogItem.keywords` in `WorkPalette.swift`.
- `localizedStandardContains` ID checks in `WorkSearchProjectionTests.swift:143` and `:269` (updated to `leadsID`).

**Must survive:** full-ID search (`parent_id_only`, `deep_target_99`, `ITEM` fixtures still match from byte 0), exact-identity ranking leading ⌘K past the 80-row cap, tracker identifier mid-text search (`913` → `LOO-913`), `lf-1c12d3` in `lf work ls`, `lf work show` selector resolution.

**Out of scope:** Mobile lists, unbound Workspace/Session IDs, ⌘K prefix ranking (exact full ID/tracker ID still leads), minimum character floor for ID matching (see `.lf/scratch/questions.md`).

## Passes

1. **Shared fixture + Rust SQLite (`work_tree.rs`)** — Add `tests/fixtures/work_id_search.json`. Update `SqliteStore::work_list` with `?12` (search key) and the `external_issue_id IS NOT NULL` guard on the identifier. Add `work_tree` unit tests covering every fixture case, tracker mid-text match, unlinked `lf-<hex>` / `work:<id>` rows not found mid-text, `task`/`task_`/`lf`/`lf-` finding no Work by ID, and `lf-1c12d3` match; verify `query_plans`.
2. **Swift matcher + palette + tests** — Add `PreparedQuery.idNeedle` and `leadsID(_:)` (one offset, no retry), remove `Slot.idRange`, and route stale Work visits through `.missingWork(WorkId)` in `WorkPalette.swift`. Update `WorkSearchProjectionTests` and `WorkPortfolioTests` to read `tests/fixtures/work_id_search.json` across `leadsID`, `catalog(matching:)`, `portfolioRows`, and ⌘K (including `tr_TR` locale, bridged `NSString`, and stale visits). Re-run `DesktopLatencyMeasurement`.
3. **Help & visual check** — Update `TaskListArgs::query` help text (user docs in `docs/work.md` and `docs/surfaces.md` are written). Re-verify live-store `lf work ls` counts and inspect Desktop screenshots across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`.

## Visual Intent

- **Chrome budget.** No chrome added, folded, or removed (`WindowHeader`, `PaneHeader`, and `PaletteShell` geometry unchanged).
- **Hierarchy.** Unchanged; ⌘K and Portfolio show fewer noisy rows for hex-like queries, keeping matching titles and leading-ID hits clean.
- **Surfaces and themes.** No new primitives; reuses existing `PaletteShell` rows and `InputField` across all 24 bundled themes.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots` (covering `work-palette` and `work-palette-disambiguated`) and inspect the rendered PNGs in `Loopflow Dark`, `Loopflow Light`, and `Terracotta` before publishing.

## Deferred findings

- **`tasks.issue_identifier` stores derived state.** For 705 of 2809 rows it is `lf-<hex>` or `work:<id>`, both computed from `id`; every reader then un-derives it (`shorten_task_label`, `ShortIds::short`, `WORK_COLUMNS` title fallback, now search). Making it nullable and deriving the label at read is a staged migration (expand, wait, contract) across `work_records.rs`, `children.rs`, `work_detail.rs`, `planning.rs`. Separate outcome, about one Task. This plan only stops searching the placeholders.
- **Search and `lf work show` share a key but not a test.** `WorkSelector` (4 to 32 hex, `lf-`/`task_` spellings, index range seek in `ancestry.rs::prefix_matches`) resolves one Work; search filters many with no floor. They agree on every fixture case of four or more hex characters. A fixture-driven assertion that `lf work show <term>` resolves whenever search finds exactly one Work would pin that; `WorkSelector` not accepting `repo_`/`proj_` in front of a prefix is the one known difference. Note, not a fix here.
- **`work_hex` strips only `task_`.** Harmless today (non-root Work never has a `repo_` or `proj_` ID in the live store), but it is the second copy of the kind list beside `uuid_id!(WorkId, …)`.
