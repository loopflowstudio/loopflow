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

## Implementation boundaries

- `tests/fixtures/work_id_search.json` maps each Work ID to its search terms and expected booleans. Rust and Swift read the same 43 examples.
- `SqliteStore::work_list` filters before paging closed Work. Only tracker-linked rows search `issue_identifier`. Keep search spellings local to this read to preserve label creation and shortening.
- Desktop uses `PreparedQuery.matches(_ id: WorkId)` for indexed Work and stale visits. Only prose follows the locale guard. ID matches retain ancestors, and only names carry descendants. Exact full IDs and tracker identifiers still lead ⌘K past the 80-row cap.
- Empty search bypasses matching. Empty ID keys and non-ASCII terms still search names and tracker identifiers. Opaque historical IDs match from their first character.

**Sibling surfaces checked (unchanged):**
- `lf work show` / `WorkSelector` (`loopflow-model/src/id.rs`, `work/ancestry.rs`): already exact/prefix-based (`4..=32` hex chars).
- Desktop `#` chat completions (`SessionChatCompletions.work`): searches `tracker?.identifier` and `title` only, never `work.id`.
- Desktop unbound Workspaces & Sessions (`WorkOutlinerView.unboundRows`, `WorkPalette`): search `ws_`/`session_` IDs as text; not Work IDs.
- Loopflow Mobile (`TaskListView`, `MobileRepositoryPicker`): searches title/worktree/repo name/path only; does not search Work IDs.

**Out of scope:** Mobile lists, unbound Workspace/Session IDs, ⌘K prefix ranking (exact full ID/tracker ID still leads), minimum character floor for ID matching (see `.lf/scratch/questions.md`).

## Passes

Built all three in `13d9216ded`. The 43 cases in `tests/fixtures/work_id_search.json`, SQLite index check and 22 Swift tests passed. The branch CLI found 0 open rows for `667700` and `4071`, 1 each for `1c12d3` and `lf-1c12d3`, 61 for `task`, 1 for `a8` and 2 for `1270`. Inspected Portfolio and both palette views across the three themes in `.lf/scratch/screenshots/`. Defer native latency to review because `scripts/benchmarks/desktop_latency.py --native` requires a release build and a display.

Compression kept all 43 examples and passed the focused SQLite test, WorkSearchProjectionTests, and the stale visit test. Native latency remains unmeasured after switching to lazy UTF-8 prefix comparison.

Built concept review at `16228f4720` found no review targets. Re-ran the focused SQLite test (passed) and the branch `lf work ls` demo on the live store (counts equal the "after" column). Swift suites not re-run in that pass. `.lf/scratch/search-green.log` predates the commit and records a failure that `HEAD` does not have.

## Visual Intent

- **Chrome budget.** No chrome added, folded, or removed (`WindowHeader`, `PaneHeader`, and `PaletteShell` geometry unchanged).
- **Hierarchy.** Unchanged; ⌘K and Portfolio show fewer noisy rows for hex-like queries, keeping matching titles and leading-ID hits clean.
- **Surfaces and themes.** No new primitives; reuses existing `PaletteShell` rows and `InputField` across all 24 bundled themes.
- **Visual verification.** Run `uv run python scripts/loopflow-dev.py screenshots` (covering `work-palette` and `work-palette-disambiguated`) and inspect the rendered PNGs in `Loopflow Dark`, `Loopflow Light`, and `Terracotta` before publishing.

## Deferred findings

- **`tasks.issue_identifier` stores derived state.** For 705 of 2809 rows it is `lf-<hex>` or `work:<id>`, both computed from `id`; every reader then un-derives it (`shorten_task_label`, `ShortIds::short`, `WORK_COLUMNS` title fallback, now search). Making it nullable and deriving the label at read is a staged migration (expand, wait, contract) across `work_records.rs`, `children.rs`, `work_detail.rs`, `planning.rs`. Separate outcome, about one Task. This plan only stops searching the placeholders.
- **The kind prefix list is spelled four times.** `uuid_id!(WorkId, …)` in `id.rs`, the Rust term list and SQL `CASE` in `work_tree.rs`, `kindPrefixes` in Swift. The fixture fails for search if a new kind misses one. Note; folding the Rust side into one constant is a few lines.
- **Search and `lf work show` share a key but not a test.** `WorkSelector` (4 to 32 hex, `lf-`/`task_` spellings, index range seek in `ancestry.rs::prefix_matches`) resolves one Work; search filters many with no floor. They agree on every fixture case of four or more hex characters. A fixture-driven assertion that `lf work show <term>` resolves whenever search finds exactly one Work would pin that; `WorkSelector` not accepting `repo_`/`proj_` in front of a prefix is the one known difference. Note, not a fix here.
