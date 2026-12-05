# Open choices for LOO-1199

**Do not return `blocked` in `realign` before `ship-review`** — keep advancing through Passes 2–5.

The three Pass 2 cutover cases are resolved in `plan.md` (concept review 2026-12-04): `works.branch` synced, one supersede operation replacing `adopt_hub_waves`, no "on the board" predicate.

Open for `ship-review` (challenges a Locked Decision; fence kept):
- **Ending verbs** (concept review 2026-12-04, question 1): keep `retire` lifts / `abandon` keeps / `complete` asks (Locked Decision 6), or two verbs `complete`/`abandon` that both refuse with open children and ask `--children rehome | abandon`, `lf wave remove` = hidden `abandon --children rehome` (recommended by the review). Pass 2 stores only the shared shape (`ended_at`, `end_reason`, word in `status`), so either works on the same Hub v2 record.
- **Case-only names** (question 3; challenges settled "case-insensitive `short_name`"): fence kept — `UNIQUE(parent_id, lower(short_name))`, and the upgrade merges case-only twins with the supersede operation (live store has none). Review recommends instead an exact-case index with case-folded lookup when unique, so no released store can refuse the upgrade.

Settled (2026-12-04):
1. **No `is_wave` column and no `lf wave create`:** `short_name IS NOT NULL` is the synced named-area signal across Machines (`lf work list --named`, read by `s1`–`s5` and `capture-tasks`); `work_pins` stays strictly personal Machine-local sidebar state (off Hub v2). Builtin skills migrate to `lf work`; thin hidden compat aliases stay only where needed.
2. **Root `lf config set`:** Writes `work_settings` on the repo root row (syncs across your own Machines via Hub v2); Machine-only overrides use an explicit local flag (`.lf/config.local.yaml`); repo-root `--shared` keeps editing `.lf/config.yaml`.
3. **Telemetry:** `lf session usage`, `lf session history`, and `lf activity` take `--work <selector>` over the downward subtree CTE (repo root when omitted).
4. **Ended state:** Single `ended_at` / `end_reason` / `superseded_by_id` column set; `retire` lifts open children, `abandon` keeps them.
5. **`.lf/wave/`:** Import once, stop writing, keep existing files on `main` until `task_ee98b54cfeb64fe1bff4d6812a9bc41a` (`ee98b5`) deletes files and fallback together after release.

Chosen in headless realign after the 2026-12-04 concept review (recommended options; surface at `ship-review`, see plan.md "Two derived roles", "Upgrade cutover", "Deferred findings"):
6. **Vocabulary:** "A Wave is a Work you named; a Task is one you have not." Skill names stay. Alternatives: rename Wave to "area"; say Work everywhere.
7. **Upgrade cutover:** drop a frozen v1 page at upgrade and resend current values; one field can revert only if a reply was lost and the hub edited that field before both Machines upgraded. Alternative: a one-shot v1→v2 page translator.
8. **Area with a PR:** shows in Working via `TaskSection` where it runs (no rule of its own). Alternative: `run` on an area operates its children.
9. **Extra Project on one Wave:** merge the held Project into the Wave's Work; every Project's Tasks become its children; no node for the unheld one (its link and `proj_` ID drop). Passed over: a migration-generated name on a child node.
10. **No board predicate:** area (`short_name IS NOT NULL`) is the only synced role; issue creation reads only it; display stays `TaskSection::of`. Passed over: a synced `started_at` fact.
11. **Naming a Work with a Linear issue:** the issue stays linked and syncs; only new named Work gets no issue.
12. **Pending completion with no checkout:** keep the pending request and error in one local row per Task. Graph `end` and `lf task complete` can queue before placement or after checkout removal. The checkout keeps its slug. Both tables stay off Hub v2.

13. **Hub read positions at the v2 upgrade:** reserve slots `2n` and `2n+1` for the Work and link from v1 change `n`, then translate each stored hub read position to `2n+1`. This keeps unread links reachable without replaying the plan. The upload counter keeps its original value, and pending rows keep their field scope. Match the migrated field names in the v2 writer.
14. **Upgrade ownership with missing legacy rows:** a note in a registered repository with a missing owner goes to its root. A tracker action whose old Project's remote binding disappeared retires with its original payload and a reason. If the surviving Work still links the same remote object, keep the action queued.
15. **Hub dependencies across repository locators:** resolve each dependency within the repository path, including its registered aliases. Order independent records by arrival during partial retry. Hub v1 can still accept a note before its owner. The WorkMemory foreign key makes that owner required in v2.
16. **Bare names through released `--wave`:** use repository-wide uniqueness when a command supplies no parent scope. Keep authored config addresses usable with an absent or unreadable registry until store-native settings take over.
17. **Wave-scoped inventory during the cutover:** follow the parent Task for a Task's Wave membership, including Sessions counted under that Task. A Wave's own Sessions still follow their declared scope. Use this rule for Wave counts and lists now and carry it onto `works.parent_id` when the writers switch. Tracker Project selection and Wave removal still use their existing membership.
18. **Pending Project name in the upgrade:** keep an existing linked Project's tracker name in `work_links.config_json.name`, apart from the Work title and the tracker slug. Translate a queued `project_name` edit onto that link. Dropping it would lose a name changed on a spoke before the hub received it.

Chosen in headless realign after the second 2026-12-04 concept review (surface at `ship-review`):
19. **Rebound repository:** one root per repository ID; Tasks filed under an old ID stay there, reachable with `--repo-id`; no list changes at upgrade. Narrows 15 to one root per exchange. Alternative: fold old IDs under the selected root (own Task if wanted).
20. **Creating an area:** `lf work create --name platform`, title defaults to the name; `--pin` leaves `create`. Alternative: `--short-name` + `--pin` as first planned.

Chosen in headless realign after the third 2026-12-04 concept review (surface at `ship-review`):
21. **Shared-store transition:** extend `tasks` in place this release (new columns, root and Wave rows, two transition triggers), rename to `works` in a contract Task 30 days later. Follows the staging rule; older running `lf` keeps writing rows the new one reads. Alternatives: rename now (older Graphs fail next write); build-beside (their writes go unseen — Pass 4's counterexample). Replaces the earlier build-beside fence.
22. **Note owner:** read `work_memories.owner_id` (already the Work ID for all 235 notes); no new `work_id` column.

23. **Released Task creation is a two-write operation.** The installed CLI inserted the row, then wrote `parent_task_id=NULL` during hydration. The existing standing-update trigger now supplies the Work parent on that write too. A released Task list also decodes the synthetic rows as Tasks and requires their legacy slug to be a string. Root and named rows carry an empty slug through the transition. LOO-1261 removes the compatibility logic with the rename.
## Pass 2b ownership cutover

- The v1 writer still supplies Project records to board and tracker adapters. Move the note reads and repository tracker queue first. Keep the published note shape until Hub protocol 2 and the Desktop DTO pass.
- Keep the released tracker destination columns for destination-specific retries. `tracker_actions.work_id` owns repository scope. An action targeting a Project link discarded at upgrade is retired with its destination and last send still visible. The insert trigger supplies the Work owner for released writers until LOO-1261 contracts the schema.

## Pass 2c named Work cutover

- Split the writer cutover at named Work. The existing Hub v1 Wave fields read the Work row. Project delivery and the upload format switch together in the next slice.
- Keep the released Wave row for its live foreign keys until their callers move or LOO-1261 contracts the schema. On the expanded fixture, a named Work with no Wave row fails creation of a `wave_lifecycle_operations` receipt. `agent_sessions`, `session_events`, `projects` and `tracker_actions` also retain Wave foreign keys. Project and tracker writes still need a destination identity during that same transition.

## Pass 2c Project writes

- A linked tracker Project can report `completed` while its named Work still has an open name and children. Filter and reserve names by recorded ending time. The physical fields are `abandoned_at` and `planning_completed_at`; the latter is filled for a completed Wave on upgrade.
- Preserve an existing WorkLink's provider and URL when the tracker observation is unavailable. Relinking tombstones the old link. The first link retains the deterministic `link_<legacy Project ID>` used in the upgrade, and a new link can coexist with that ID's tombstone.
- Hub v1 still carries released Project fields. When switching to v2, carry the link owner move and any tombstones, including when two Machines made separate link IDs before a Wave supersede. Keep tracker action destination IDs through the schema transition.
- The link read, write and unlink used indexed lookups with 10,000 linked Projects and 77 repository roots. In-memory edit transactions measured 49 µs median with a retained observation and 92 µs without one, with zero foreign-key violations.

## Hub protocol 2

- Repository memory travels with the bound root Work ID. Two registrations at the same checkout path retain distinct roots and exchanges accept only the selected repository identity.
- Incoming Work applies parent placement before links and notes. The released board mirrors the parent's nearest Project while its readers move to Work. Section and tracker destination reads still need their own pass.
- A replacement link can arrive before the old link's tombstone. The receiving Machine retires the previous active binding in the same transaction. Fresh Work and links can carry observed tracker fields without queuing edits to write those observations back.
- The initial wire contract carries saved settings grouped on Work. Check conflict granularity when Pass 3 adds settings writes so a later whole-Work reading can incorporate edits to distinct settings keys.

## Work placement and tracker order

- An area without a linked ancestor ranks its own Tasks. Once there is a link, rank covers that Project's subtree and stops at nested links for the same tracker.
- Project actions keep the tracker object's ID in their existing receipt field. A read of a replacement link cannot answer a send to the previous Project.

## LOO-1197 sync

- Kept the shorter developer docs from the parent branch. Moved the Hub v2 details into Planning and repointed the architecture link when accepting the deletion of `docs/dev/wire.md`.

## Work configuration cutover

- Work settings use Hub v2's existing settings map. Edits at the same Work follow that field's Hub ordering. An explicit Machine-file declaration wins at the same scope and target. A directory outside Git keeps the file destination.
- The first CLI slice gives config get, set, unset, explain, and settings a repository-scoped Work selector. The legacy Wave spelling still reaches authored files until the import pass. Scope-relative lookup and the other command families move in Pass 4.
- An authored Wave can exist before its Work row. Its file settings still inherit the selected repository's stored root declarations. The import must preserve that result.

## Legacy Wave import

- An import receipt is local to the selected repository and its legacy path. Keep it through renames, retirements, and same-name replacements so rescans leave saved Work alone. Drop the receipts with the old reader in ee98b5.
- On first import, the checkout goal becomes the brief in place of the released Project description. Stored settings outrank matching file keys. An existing or retired initiative link takes precedence over the file.
- A Machine that encounters an older checkout before its own first import can still propose values for absent settings. A local receipt protects unsets on repeat scans. A peer joining from older files after an unset has no cross-Machine import receipt. Surface that case at ship-review.
- An interrupted legacy lifecycle operation can leave partial file changes in a checkout. The new retry finishes its planning operation while preserving the checkout contents.
- Import on the tracker-carrying Machine keeps the checkout charter in Work and leaves the tracker outbox empty. While the saved brief differs from the last observed tracker description, a Project refresh keeps it. Publishing the brief deliberately lets later tracker edits replace the shared value.
- Spoke imports still use ordinary Hub v2 Work edits. A hub that never imported the original checkout can treat a spoke's imported description as an authored edit and queue it for the tracker. Review this with the existing cross-Machine import receipt limitation.

## Tracker delta placement

- Before the unified CLI lands, `lf wave create --project` carries the explicit Linear or Asana creation request. Pass 4 moves that choice to `lf work create --project` and drops the public Wave command.
- A matching Project confirms the current Work parent. A different linked Project supplies the parent when the tracker has no usable parent issue. A tracker that omits a parent observation keeps an existing parent issue until a parent change is observed. The Asana adapter continues to omit that observation.
- Released Project handles still carry tracker move and order receipts. A Work link can accept Project content and supply issue placement without a handle. Port direct Task lookup and Project actions for these links with the unified Work commands.

## Work CLI cutover

- Put the Work subcommands on the existing execution path with `task` as its hidden alias. Keep the released Wave command hidden until the remaining lifecycle handlers can share the Work commands.
- Naming a released `task_` row exposed a Wave UUID decode in Task hydration. Released Task DTOs now derive their Wave from the nearest Work with a released Wave row. Work addressing, memory inheritance and pins keep using the unchanged Work ID.
- The new `--project` spelling reaches the existing named Project creator on the hub. Handle-free creation and retries still need a Work-link command. No live tracker was used in the CLI rehearsal.

## Work tracker links and retirement

- A Work carrying a tracker issue and a Project needs distinct external IDs in the same provider namespace. Issue-bearing or unnamed Work derives the Project ID from the Work UUID and the Project kind. Named areas keep the released creation UUID for retries. Resolve the ID rule before ordinary filing begins minting bare UUIDs.
- Project links can be removed without tracker access on the plan hub. The remote Project and its existing issue memberships remain, and later creations use their nearest active link.
- Retire ends the selected Work and lifts only its direct open children to its immediate parent in one transaction. In-flight cleanup uses the existing abandonment machinery. The installed `lf task retire` cleanup schedule keeps its released meaning.
- A direct SQL insert with only `tracker_actions.work_id` failed the released one-owner CHECK. Reusing `task_id` makes older drains treat a Project order as an unsupported Task action and retire it. Do not move the Project edit and order queue until the writer transition accounts for both readers.

## Concept review at 03a5dcf5c5 (headless realign choices)

- **Name selects no reader:** question 1 (a) — naming changes the address only; one list, one status. Passed over (b) areas out of the plain list, (c) as built.
- **Vocabulary:** switched to "Work everywhere; named is an adjective" (question 4 (c)), since one reader leaves no difference to name. Passed over (a) Wave/Task-by-name, (b) "area".
- **Ending verbs and case twins:** fences kept (retire/abandon; `lower()` uniqueness with upgrade merge); review re-recommends two verbs and an exact index. For a person at ship-review.

## Sync onto 7051c2da8e

- Kept the Project field mapping in `docs/dev/planning.md` and expressed the incoming tracker identity rules in terms of Work and its links.

### Pass 4b(ii) CLI placement

- A filtered text tree can show the immediate parent as a heading, including an ended parent. JSON contains only the selected rows. The default text list keeps the existing child indentation for ordinary Work.
- Status and show expose the repository root as the parent of top-level Work. The list preserves unnamed rows and subscription frames; Pass 5 aligns their wire parent IDs.
- In a private migrated store, the 101-row scope beside 10,000 other Work rows read in 0.242 ms median. The subtree used the primary key for the anchor and `tasks_parent` for descent. The Work-only tracker `order` insert failed the required released-owner CHECK.

## Work telemetry

- CLI usage and activity default to the repository root in a checkout. Outside a checkout, the existing Machine-wide view remains available. An explicit selector there must resolve in one registered repository.
- A turn's recorded Task ID takes precedence over its recorded Wave ID. Both resolve through the current tree. Repository-only evidence can use a recorded local checkout path. A copied turn without a Work owner supplies no portable repository identity, so it stays in the Machine-wide view.
- Work status totals the local turn ledger on the Machine answering status. A missing cost stays null. Usage continues to include collected turns and their provenance.
- Keep the released served Wave, Project, and Task filters until the Pass 5 wire cutover. CLI usage and activity use a single Work scope with hidden Wave and Task flag spellings. Activity aliases the Session history feed.
- Persisted Session owners and provider history can carry bare Work UUIDs. Their decoder validates Work IDs and keeps the released `task_id` field for this release. Apply the same identity rule as the remaining navigation reads move to Work.


## Pass 4c(ii) navigation choices

- Resolve names in the checkout's Work tree before falling back to the registry for portable IDs and released issue aliases. An explicit repository keeps selection inside that tree. This keeps a saved area Session openable by ID from another checkout.
- Use the Work parent for refiling. The released Desktop write envelope still carries `task.move` membership during the wire transition. Its CLI fallback uses `work update --parent`.
- Area Session routing still uses the released Wave-shaped primary record. An existing `task_` Work that is later named and has no checkout still enters through its Task conversation. Carry that case into the Pass 5 Session identity review.
- The private nested demo used a local tracker-free repo. It retained a clean checkout, exercised Work settings and memory, opened links, prepared and listed the area Session, saved a steer, changed a parent, and found zero foreign-key violations.
- With 10,000 Work rows and 10,000 corresponding Sessions, the 100-member Session selection took 0.17 ms median and used the Work parent and Session-owner indexes. With 10,000 copied inputs and transcripts, a 1,000-input window found 100 candidate transcripts in 0.55 ms median using the input-time and transcript-Session indexes. The copied Session inventory took 21.75 ms median over 10,000 copied Session rows. These are synthetic SQLite query measurements.

## Work CLI receipts

- Creation and status use `task` for the Work row. Its direct parent is `task.parent_id`, including the repository ID for top-level Work. The CLI creation response uses the same shape for named and unnamed Work. The stored recovery receipt and served `task.create` reply carry the released snapshots through this pass so installed clients can recover their requests.
- The Desktop pane reader behind `work show --json` still exposes planning under `row.task`. Align the Desktop pane and its Swift mirror in the identity pass. Preserve the internal operation envelopes that released Desktop clients send.
- Reading a family of 200 rows in a 10,001-row SQLite fixture took 0.37 ms median. The query used primary-key seeks for each requested Work, ancestor and pin.
- The headless Swift build needed `swift package resolve --package-path swift` once to populate the SwiftTreeSitter submodule and binary artifacts. The Desktop test script limits Git to local transport. After resolving, the package built and the three selected receipt and planning tests passed.

## Work IDs in memory and activity

- Memory and activity send the Work ID as a string. Their displays use the current Work address. A note on a deliverable keeps its ID and owner when the deliverable gains a name.
- Released writers can still promote a note to a Project after the shared store expands. The expand migration translates that write to the owning Work. Remove the two `work_memory_project_owner_*` triggers alongside the released ownership columns in LOO-1261.
- The ordinary filing ID and tracker import must change together. Today the tracker receives the local UUID without its prefix. A Machine that sees only the tracker item reconstructs `task_<hex>`, so changing only filing would give the same remote issue two local IDs. Preserve the existing spelling through retries and verify discovery on a second Machine before changing what new filings mint.
- The existing Session area record uses `primary_scope='wave'`. `agent_sessions.wave_id` and `session_events.wave_id` still reference `waves`. A renamed `task_…` Work has no matching Wave row. Use the existing scope mark and Work owner column for that case, including membership and wake checks.

- Named Work without a checkout uses the existing area-primary mark. Legacy Sessions keep their Wave foreign key. Work with no matching Wave records its owner on the existing Work owner column, which leaves Task membership empty. Session JSON emits a Work ID string. Desktop can also read its cached tagged Session records. The served revision and remaining planning projections land together in Pass 5b(iii).

## Desktop Work planning

- Server revision 16 is the minimum on this branch. Revision 15 decodes Session, memory, and activity Work as tagged objects. An earlier client gets the negotiated incompatibility response before it reads any Work.
- The existing Desktop Wave view uses the closest named Work when it has a matching Wave entry. A row whose area has no entry stays reachable in the standalone inventory until Vision D. The server supplies the direct parent, pin, and effective links in the same saved planning read.
- The released Wave lookup is still needed where execution writes a foreign key to `waves` or runs a released Wave mutation. The Desktop planning projection and named Work placement no longer depend on those rows.
- New ordinary filings use a bare UUIDv8 with a Loopflow marker. The tracker already carries the creation UUID, so the marker lets an upgraded Machine distinguish a new filing from a released `task_` ID even when it only sees the tracker item. An ordinary provider-issued ID still derives its released spelling. A two-store test covers sent-create recovery, tracker-only discovery, and replay for both providers. The test uses local tracker observations. Live provider admission and discovery remain release verification. [RFC 9562 §5.8](https://www.rfc-editor.org/rfc/rfc9562.html#section-5.8)
- Keep the legacy Wave lookup in the storage bridge for released Wave foreign keys, saved Wave lenses and personal placement preferences. Using named ancestry there sent named Work without a Wave row through a lookup that required one. The revision 16 planning rows use Work ancestry directly.
- With 10,000 Work rows, a 200-row saved placement read took 1.14 ms median and its effective links took 1.44 ms. Bare UUID prefix lookup took 7 µs. EXPLAIN used the Work, pin, link and identifier indexes. The fixture had zero foreign-key violations.
- Naming existing Work keeps any released Wave mirror it already has. The canonical UUID alone no longer causes an existing filing to acquire a Wave row and switch its Session foreign key. A fresh named Work still supplies the released reader's mirror during the transition.
- The private protocol test refused revision 15 before dispatch and accepted revision 16. Replaying the same served creation returned its original Work ID and direct parent. A private store copy preserved 2,158 released Task IDs, 34,844 Sessions and 60,368 events with zero foreign-key violations.

## Concept review #4 at a12a94e755 (headless realign choices, for ship-review)

- **Q1 ending verbs:** fence kept (Locked Decision 6); review recommends two verbs `complete`/`abandon`, both asking about open children, no `retire`.
- **Q2 JSON record:** chose (a) — one set of field names (`title`, `status`, `ended_at`) under `task`; key becomes `work` with LOO-1261. Alternative (b): `.work` now.
- **Q3 Desktop placement after naming:** chose (a) — stays where it was until the Desktop redesign (0af6af). Alternative (b): moves to the standalone list, release note.
- **Q4 `lf wave`:** chose (b) — thin alias to `lf work` handlers, keeping LD8 and the settled shared-handlers memory. Review recommends (a) delete with an error naming `lf work list --named`; LD8 permits it since no script calls `lf wave`.

## Sync with main at 7f8af01eb9

- Kept the imported research agent’s `personal` source after removing the Machine-local override. Main’s dedicated test covers legacy `release` warnings and rejected writes. The legacy area-file fallback keeps its released-row fixture and uses `land` to test a repository-only setting.

## Pass 5c Work readings

- Naming an unstarted filing exposed two sidebar dependencies. Its section was changed to Area and then removed from the planning inventory, and its nearest named ancestor lacked a Wave entry. The released Desktop grouping and Area section now follow the existing Wave projection. The board retains the actual nearest named ranking scope separately when there is no tracker Project.
- The shared CLI Work fields are under `task`. List rows also carry tracker and ordering facts there. Status and CLI creation put lifecycle, next action, PR, and other execution evidence alongside it. The served creation receipt and saved recovery record keep their compatibility fields. Revision 17 negotiates the changed reads, and Swift decodes cached revision 16 plans.
- The aliases retained are `wave list`, `wave status`, `wave show`, and `wave sync`. Creation, cross-repository rename, recursive removal, Project setup, and graph-default reads had different released contracts. Their old CLI handlers are gone. Native Desktop still uses its typed Wave operations until the separate navigator Task. Some older tests and mock argv paths still address the retired commands.
- The ordinary name search keeps the open-only expression index. A miss checks ended names in the requested repository. In a 10,000-row SQLite fixture the indexed open lookup took 0.028 ms and the ended lookup took 1.877 ms. The released Wave mirror follows ending and reopening in the same transaction so its active-name constraint cannot keep an ended Work's name occupied.
- Alias checks compare text and saved JSON fields. Independently observed timestamps and evidence ages can differ between commands. Private CLI replay verified nested placement, reuse, both IDs in an ambiguity, the ended heading, and reopen with clean Git and zero foreign-key violations. A separate text replay verified receipts, help, and Work-scoped configuration.


## Pass 5d compatibility tests

- Desktop's Wave operations have their own response shapes. The CLI reads through Work, while the Desktop tests send the typed requests and use the current server schema.
- The retired cross-repository Wave rename fixture moved the released address on its first call. Replay refused with `Work belongs to another repository`. Remove this CLI-only proof under the existing cross-repository rename deferral. Keep same-repository relocation, recovery, recursive removal, and tracker lifecycle coverage.
- The file-change subscription now exercises `lf config scope` at repository scope because its fixture edits only repository and Machine files. The documented `lf --work frontend config scope` still refuses `--work`; keep it visible for the last CLI cleanup.
- Selecting a Linear Team through shared settings uses the existing claim validator. The setup diagnostic now points at a Team already claimed for the repository. First-time claim creation with no already-claimed Team needs a supported entry point before the setup path can serve that case.

## Pass 5e command contracts

- `config scope` reads the selected Work lineage for effective settings. The editable destinations remain file slots. Checkout subscriptions follow planning changes as well as files, so an inherited setting updates an open reading.
- The CLI uses `work update --parent` for tree placement. Desktop still sends its typed membership write to exercise tracker Project delivery and its retry semantics. The retired CLI membership preview had no Work counterpart. Its end-to-end fixture leaves with that command.
- Use the typed refresh operation for immediate Project inventory. The shared `work sync` command exchanges the repository plan with no selector and drains the issue queue with an issue selector. The retired Wave inventory spelling is outside that contract.
- Seed tracker fixtures with a Work Project link only when the Project is mapped. Clearing the released Project mirror no longer clears the live link or its ordering scope.

## Concept review #5 at b9785f464f (headless realign choices, for ship-review)

- **Q1 naming a filed Work:** chose (a) — it becomes an area; `--name none` makes it a Task again. One rule (`short_name IS NOT NULL`) for section, `--named`, tracker and Session skill; the `waves` row is only a released mirror. Alternatives: (b) separate stored area fact (reverses no-`is_wave`); (c) as built until 0af6af.
- **Q2 ending verbs (third time asked):** fence kept (Locked Decision 6). Review recommends two verbs `complete`/`abandon`, both asking about open children, no `retire`.
- **`lf wave` aliases:** kept with one-line help each (LD8); review again recommends deleting them.

## Pass 5f name and Desktop projection

- A named parent without a released Wave row cannot supply a legacy Wave locator. Use the Work tree for that branch and keep the old row retired if an existing mirror moves there. A CLI replay before the fix showed that the old bridge flattened the child into the top-level Wave namespace and refused a valid sibling name. The CLI and Desktop both read the child's saved Work regardless of the mirror.
- Desktop keeps a Work row in the nearest available Wave backlog when it has a matching ancestor there. Otherwise it stays reachable from the repository until the navigator Task. The Work list derives Area from the saved name in both cases.
- Title-only filing stores a NULL description. The upgraded reader already coalesces it for the legacy string-shaped execution record. Explicit descriptions survive even when they supply the title. In a private upgraded store, the installed `lf task list --json` reported `Query returned no rows` after a filing with an explicit brief and again after a title-only filing. Mixed-build reads of new Work remain an upgrade check for ship-review.
- The mirror upsert and retirement used primary-key probes. In a 10,000-row in-memory SQLite fixture the named upsert took 7.08 µs median and clearing a name took 6.88 µs for both statements.

## Pass 5g addresses

- Bare names check actual children as they climb the scope. Unnamed parents can disappear from a displayed path, so a child behind one must enter the repository-wide fallback instead of tying a direct child. When a displayed path resolves ambiguously or points to a different Work from the current scope, the ambiguity error gives the candidate's ID.

## Concept review #7 at 9aca7827c0 (headless realign choice, for ship-review)

- **Q1 full address of a named Work under an unnamed one:** chose (a) — the address is the parent chain, an unnamed segment prints as its short ID (`platform/sync/c537a0/deep`); a path segment accepts a child name, then a child ID prefix. Public format, so a person confirms at ship-review. Alternatives: (b) as built, named ancestors only (two open Works can share an address); (c) names unique within the nearest named ancestor (un-naming or moving a parent must refuse).
- Q2 (name makes an area) and Q3 (ending verbs) asked again; unchanged, already in the plan's deferred findings.

- **Pass 5h addressing edge cases for ship-review:** Qualified paths try the repository first, then the checkout's Work and its ancestors. Bare names still start at the checkout. An exact child ID always identifies that row; open names win over abbreviated IDs, and old names remain a fallback. Printed paths use a full ID for ended named segments and when another child owns the short spelling. Standalone unnamed labels retain the existing tracker identifier or short Task ID. This keeps ordinary path reads on the current indexes without expanding the migration.

- **Compress (2026-12-05):** `scripts/render_architecture_html.py` reads the ignored `website/docs/` copy before `docs/`, so a stale local copy renders old text and `--check` reports stale against it. Rendered `docs/dev/index.html` from canonical `docs/` only; left the local copy alone.

## Reflection scope

Treat the request to keep going until ship-review as a delegated checkpoint for this run. The reusable instruction applies when someone explicitly names a review.

### CI repair handoff for #2101

The two reported failures at `a74f2f25b0` were the storage Clippy diagnostics and a stale `--tree` example. The same run also exposed an independent Python fixture rename and failures in additional jobs. Keep the first repair narrow enough to verify locally. The reconnect proof still drives a retired CLI refresh spelling. Desktop uses the typed `wave.sync` request, and its background tracker poll must not settle the Graph-boundary proof. The installation topology proof's scripted Codex fixture runs a context recorder it does not inspect. Check the remaining Rust shards for both stale expectations and actual migration regressions before changing assertions.

## CI repair for d3b6768664

Keep the old `wave status --sync` spelling on the shared `work sync` handler. An issue link takes precedence after a rename. Named Work without an issue refreshes planning and keeps forced inventory for existing Wave-backed project links. The reconnect fixture uses the Work list for its subscriptions.

### CI repair for 4a0e571c88

Treat the landing's named library shard as this repair's acceptance target. The same GitHub run eventually reported other shards. In particular the planning statement-count failures need a batched Work-settings lineage read, not wider limits, and the served creation receipts still have an intentional compatibility shape to keep in the tests. Do not count a new pending check as green.

Assert placement through the canonical Work row in Hub v2 tests. The legacy Task projection omits named parents by design. Resolve a running Graph's area from the Work tree even if the Hub never sent a retired Project row. Session ancestry still cannot cross repositories.

The release-upgrade proof compares the prior tagged Work ID with the candidate's bare Work ID. The local Mac has no Docker daemon, and the macOS v0.14.3 binary does not implement the Linux fixture's `session ensure` entry point. Keep the promotion check in CI. Always set explicit `LF_HOME` for local release probes on macOS. A first probe set only `HOME` and created disposable Work against the default Machine, under `/private/tmp/lf-2101-upgrade.as3B28/home/retained`. No install or promotion was run.

### CI repair for 8fafe35f44

Use the Work CLI's title-only filing, status evidence, and synced settings contracts in tests. Keep the released served creation envelope intact. A peer resume still has to normalize its selector before deciding whether the Work moves. Keep the planning performance limits unchanged and batch settings ancestry for saved Work. Desktop's legacy Wave scope can read authored files but does not offer a shared Wave edit.

### CI repair for 33ffbfc682

Keep the released Session Wave column as a current-membership projection during the expand window. Recompute it from the moved Work subtree and use the Project fallback only for Waves with no Work row. Do not rewrite capture history or relax the ancestry check to allow the old tracker placement.

### CI repair for e0c7bcc6e6

Keep tracker Project membership independent of Work ancestry once the Wave has a Work row. Move the Work parent in the two Session tests and retain their checkout and transaction assertions.

### CI repair for 1e53f738c5

Keep the unified Work list order unchanged. The settings regression fixture creates both a named parent and an unnamed child with the same planning rank, so their generated IDs can put either row first. Check the configured child's Graph by its returned ID.

### CI repair for 49514bc749

Keep the historical-navigation coverage on the served `wave.plan` read. The CLI callback cannot see it after Wave command retirement. Make the test fail if the lookup completes without sending the request, and keep the reply in flight across newer navigation.
