# Loopflow release map

**Scope** — full app at the frozen Workspace commit, including unchanged paths. Six views cover the CLI and Machine API, Work and execution, Desktop, Mobile, Machines and sync, and release and stores.

**Base** — `5a72a434032e081765e27322a1f3b20991c422d6` (v0.16.1, rule 1, explicitly requested in Work 4cfbb9).

**Head** — `b185b55efddc395391d8bb66607612ed6c5c2a9e`. [Map](tech-map.html) · [Decisions](tech-topics.html) · [Release review](release-review.md)

## Cutovers

102 commits, 1,923 files, +221,684 / −209,294 lines by `git rev-list --count v0.16.1..b185b55efd` and `git diff --shortstat v0.16.1 b185b55efd`. Color follows the ownership or contract shown. Retired ownership can still have compatibility rows on disk.

| Journey | At the tag → at the review commit | Check the boundary |
|---|---|---|
| Select and launch | Task, Wave, Graph and plan selectors → one Work tree, `lf run`, Skill and Flow definitions. Local Work inventory coexists with the saved tree. | `rust/loopflow/src/lf/{mod.rs:637–860,navigation.rs:52–102,commands/work.rs:235–268,336–366}`. Run admission takes a creation ID. The compiled Flow is stored with the attempt. |
| Advance and recover | Task graphs and task checkouts → primary Runs, attempts, steps, Workspace reservation and generation-bound answers. | `rust/loopflow-storage/src/sqlite/{run_admission.rs:165–378,runs.rs:742–832,session_recovery.rs:174–189}`. A receipt recovers admission, a claim fences restart, and a landed PR still needs its own Work completion. |
| Read from a client | Dashboard and task panes → Work window and phone deck. Both combine `work.ls` with `machines.state` and exact checkpoint readback. | `swift/LoopflowMac/Work/LiveWorkTransport.swift:17–22,64`, `swift/LoopflowMobile/{MobileReadyFeed.swift:18–93,RemoteMobileClient.swift:369–381}`. Cold cache, live and unreachable are distinct. |
| Move and sync | Repository upload v1 → scoped Plan v4. Personal, repository and local execution have different owners. | `rust/loopflow-model/src/plan.rs:12,79–94`, `rust/loopflow/src/server/plan_sync.rs:806–824,942–962`. An upload receipt, a move ID and a provider acknowledgement prove different things. |
| Upgrade | Machine protocol 10–15 → exactly 36. Store migration files 144 → 166. The verification hold is outside this commit. | `rust/loopflow-execution/src/machine/wire.rs:22–28`, `swift/Loopflow/Services/ServerProtocol.swift:6–15`, `rust/loopflow-storage/src/migration_runner.rs:62–69`. Server revision, Plan epoch and SQLite ledger are independent. |

### What carried forward from the earlier review

The seven design questions at `c5c004d177` are separate from the seven rehearsal blockers in the [release memo](release-review.md). These conclusions use the frozen tree.

| Earlier question | Disposition |
|---|---|
| Ready or Waiting | The wire now distinguishes Waiting, Working, Stopped and Idle. Swift receives the status and sentence. Keep `lf ready` for finding actionable stops. See `contract/machine_state.rs:56–85` and `Models/Contract/MachineState.swift:64–76,128`. |
| Dormant Sessions | Closed remains a state and saved conversation identity survives separately. Verify waking a quiet conversation before adding another state. See `loopflow-model/src/session.rs:7–14`, `server/idle_shutdown.rs:71–80` and `server/wake.rs:83–96`. |
| Mixed revisions | Exact revision 36 still requires coordinated adoption. Reconnect and verify Machine identity after restart on both clients. See the upgrade row above and `RemoteMobileClient.swift:351–357`. |
| Page grants and device access | [Personal memory scope](tech-topics.html#topic:9) still needs a decision. Test device removal separately from admission of same-account untagged peers (`server/mobile/tailscale.rs:120–135`). |
| Peer replay | The catalog selects fresh connections. [Replay safety](tech-topics.html#topic:5) still depends on a durable answer for each repeatable write. See `server/peers.rs:100–116,134–144`. |
| RPC, configuration and Desktop | The old dashboard is gone. Follow the current [settings fallback](tech-topics.html#topic:8), [reply paths](tech-topics.html#topic:10) and the retry and generation discrepancies below. |
| Storage cleanup | Compatibility triggers still populate and constrain the repository channel (`migrations/work_modalities_and_sync_channel.sql:8–21`). Defer retiring them, consolidating idle queries and simplifying `steers.kind` until old writers are excluded and recovery has been exercised. |

## Surface census and queries

Reproduce from this checkout with `lf help --all --json > .lf/scratch/help.json` and `uv run --no-project python .lf/scratch/count.py`. The script reads both Git objects. The saved help probe is from 0.16.1+40a2c7e32 (protocol 35). `git diff 40a2c7e32 b185b55efd -- rust/loopflow/src/lf/{mod.rs,navigation.rs,commands/memory.rs}` is empty. Use the checked-in schema for server counts.

| Unit | v0.16.1 | b185b55efd |
|---|---:|---:|
| Visible / hidden root commands | 23 / 1 | 20 / 4 |
| Declared root long options | 23 | 13 |
| Read / Write / ServerOperation / MeasuredOperation arms | 49 / 58 / 25 / 2 | 47 / 40 / 29 / 2 |
| Unique operation kinds | 134 | 118 |
| Named schema definitions | 387 | 352 |
| Definitions referenced directly by at least two operation arms | 22 | 25 |
| Table entries in generated SCHEMA.md, including leaving tables | 115 | 134 |

**CLI.** Count each named variant once in Commands and the nested Command enums in `mod.rs` and `commands/memory.rs`. Exclude External and skipped Reply. Of 159 canonical paths, 36 carry an explicit hide and two more inherit it (Holder Run and Credentials Receive). The help tree contains 121 visible paths including 101 leaves. Count with `jq '[.definition | recurse(.commands[]?)] | length - 1' .lf/scratch/help.json`. Count 16 command alias declarations separately, including the hidden callback alias. The base's `aliases.rs` contained 41 moved-path entries. Six reserved root spellings in `navigation.rs:72–89` and unambiguous abbreviations are routing rules. The 13 long options exclude generated help/version, positional arguments and skipped fields. Help lists 291 long-option placements counting inherited globals once and each command-specific use separately. Examples of callers include `scripts/due_removals.py:71–81,103–105` (hidden Work status/run via task) and `swift/LoopflowMac/Services/ServerClient.swift:188` (install shortcut and hidden server bridge). `lf server describe` is hidden but callable.

**API.** For each revision, collect `.properties.kind.const` in the four `$defs.*.oneOf` lists of `tests/fixtures/dto/server_schema.json`. 42 names persist, 76 enter and 92 leave. Names alone say nothing about payload compatibility. At HEAD 100 are public, 18 internal and 45 subscribable. By effect 56 read, 60 write and two inherit. Replay has 79 body, 35 key and four never. Count shared named payloads by distinct arms containing each direct `$ref`, including results, excluding transitive expansion. 125 names referenced, 25 shared. `server/schema.rs:17–61` combines the wire and catalog. All 118 kinds match `server/catalog.rs:202–349` and occur in the corresponding serde tags in `lf/commands/{read,write}.rs`, `loopflow-execution/src/machine/wire.rs` or `server/wire.rs`. In `swift/Loopflow/Services/RegistryQuery.swift:15–54,159–196`, 36 ServedRead and 26 ServedWrite cases encode 62 direct tags, all present. Other ServerOperation and terminal messages are separate. Seven parseable operation examples from `docs/server.md` and four from `rust/loopflow/src/server/README.md` match the top-level required/allowed field sets. No generation or runtime round-trip was run.

**Desktop.** Count 4 navigable places and 7 subtargets in `swift/Loopflow/Models/ViewAddress.swift:13–17,62–69`. Settings is a separate window with 7 pane IDs (`SettingsWindow.swift:5–12`). `Work/WorkActions.swift:18–73` composes 11 navigation actions + 5 Companion modes + 2 triage actions + 9 numbered jumps. The key monitor considers 27, Go offers 15 and the palette considers 16 before enablement (`:191,269`, `WorkPalette.swift:83`). Keyboard, menu and palette overlap. URL delivery also enters via `LoopflowApp.swift:125,187`. No current DesktopActions.swift. Inspect the old registry with `git show v0.16.1:swift/LoopflowMac/DesktopActions.swift`.

**Mobile.** Count cases in `swift/LoopflowMobile/{MobilePanelDeck.swift:8–20,MobileSheetStack.swift:8–16,TerminalLink.swift:16–19}`. Three panels, two home choices, seven sheet destinations, two terminal targets. Five shared modes plus Shell appear at `swift/LoopflowiOS/TaskWorkspaceView.swift:488–552`. Three checkpoint placements share one operation — Waiting detail (`MobileReadyView.swift:108–125`), no-stream fallback and Session Chat (`TaskWorkspaceView.swift:454–470,584–590`). URL handoff and creation enter via `LoopflowiOSApp.swift:34–55` and `MobileNewTaskView.swift:167`. The shared PendingCommand enum has 11 cases (`swift/Loopflow/Services/PendingChanges.swift:8–22`), covering optimistic changes across both clients.

**Storage.** Compare `git ls-tree -r --name-only REV rust/loopflow-storage/src/migrations` and `git show REV:rust/loopflow-storage/SCHEMA.md | grep -c '^- '`. These counts describe the migration directory and generated inventory. The 22 additions have no breaks or expand annotations. See `migration_catalog.rs:94–112` and `migration_runner.rs:1045–1098`. History has its own user_version and upgrade (`history.rs:502–552`).

## Verified drift

* `release/unreleased/single-writer-runs.md:4–5` promises `lf task reply`. `flow-cli-cutover.md:22–23` treats `lf work reply` as hidden. `lf/mod.rs:2099–2100` skips Reply. The root alias task cannot restore it. Use `lf ready` then the displayed command, or `lf run STEP_ID --generation N` with Work routing where needed (`docs/lf-reference.md:149–151`). The reference's 13 flags at lines 26–51 agree with help.
* `docs/surfaces.md:1069–1075` describes the in-repository inventory. Outside Git or with --all, `commands/work.rs:235–241,336–366` selects the saved tree. Distinguish both from the API shape `contract/work.rs:12–15`.
* `docs/server.md:58–61,270–280` overstates the retry guarantee. Desktop times out retries at 60 seconds (`LiveWorkTransport.swift:281–294`), Mobile caps delay only (`PendingChanges.swift:150–165`). The generic answer follows the write (`server/answers.rs:119–143`). The atomic attendance receipt is a stronger, specific guarantee.
* `docs/server.md:210,426–431` calls generation optional. The value can be null, the key must exist (`contract/run.rs:195–200`, schema Write/run.answer.required). Swift supplies it. The example at lines 437–445 is correct.
* `docs/dev/cutover-writers.md:126,157` explicitly anticipates #2192. HEAD starts recovery and sync at `server/service.rs:392–397`. The runbook describes a prerequisite still absent here.

## Omissions

Representative contracts and journeys rather than every function or gesture. No product build, installed schema regeneration, private-store inspection, tests, provider traffic, device interaction, signing, installer, service or cutover action. CI status and earlier rehearsals are identified separately in the review. Open branches and their screenshots are outside the frozen tree.
