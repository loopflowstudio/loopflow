# Loopflow View Ontology

UI architecture for **Loopflow Desktop** (macOS 26) and **Loopflow Mobile** (iOS 18).

The design assigns every surface to one of five roles. Place, Pane, Mode, Layer and Signal describe what a surface owns. The Desktop Work window uses `WindowScaffold` with an identity-preserving flat canvas (`WorkCanvasHost`) pairing Conversation panes with **Companion** and an on-demand **Shell** dock (`⌘J`). Loopflow Mobile uses `MobileDeckView` to host **Work**, **Chat**, and **Companion** on one shared vocabulary.

## A scoped Work window with two low-disk Machines

```text
 Sidebar               WindowHeader
 ● ● ●  ◧ ‹ All repos  ‹ ›  Delivery  Wire server                   ● 1  ⚠ 2
 ────────────────────  ┌──────────────────────────────┐  ┌─────────────────────────────┐
 [S] Studio         ⌄  │ Wire server ▾  Chat | TUI  ⋯ │  │ Brief  [± ▤ ⟳ ◫]  Attend ▤ ⤢│
 Search            ⌘K  │                              │  │                             │
 All Work           M  │                              │  │                             │
 Waiting 1  Att.       │                              │  │                             │
 ▾ Delivery            │                              │  │                             │
   ● Wire server       └──────────────────────────────┘  └─────────────────────────────┘
```

Each Work window pairs a **scope** (`All repositories`, a single `Repository`, or any parent `Work` with open children) with its active **Place** (`ViewAddress.Place.work` above). Its **Panes** show one primary Session at rest beside **Companion** (additional Sessions switch in place or split horizontally via `"Open beside"`). Switching **Mode** in Session or Companion keeps the current history entry. Clicking `● 1` opens `WaitingPopover` with one-row `CheckpointCard(.pointer)` entries across the fleet; clicking the warning icon + count opens `MachineHealthPopover` with each Machine's name, verbatim sentence, observation time, and **Retry**. Pressing `⌘J` docks a full-width **Shell** beneath the canvas; pressing `⌘K` (or holding `⌃Tab`) opens `PaletteShell`. The sidebar's `ScopeHeader` and top-row panes share their top edge in both healthy and degraded windows.

## 1. The five typed kinds and fixed frame parts

Each surface has one role.

| Kind | Definition | Contract | Instances |
|---|---|---|---|
| **Place** | Where a window or scene is. Holds a `ViewAddress.Place` (paired with `scope: WorkId?` in each Desktop visit) and joins Back/Forward history when navigable. | One active scope and Place per Work window. `lf open` or a `loopflow://` URL routes to a matching window. | **All repositories** / **All Work**, a selected Work, an unbound Workspace or Session, Mobile pairing setup |
| **Pane** | A framed region inside a Place that can hold keyboard focus. | Always framed (`stage` + `1 pt paneFocusedBorder` focused; `stageUnfocused` + `1 pt border` unfocused) with at most one `PaneHeader`. Parked offscreen panes stay mounted with `isVisible: false` so they publish no ghost stage anchors. Desktop presents panes inline; Mobile may host nested readers in a detented sheet. | Session, Companion, Shell |
| **Mode** | Local view state inside a Pane. | Switching modes keeps the history entry. Companion remembers the target per Place and shows Brief (Overview on repositories) when the saved mode is unavailable. | Session has Chat and TUI. Companion shows Overview and Review on repositories, Brief, Changes and Files on unbound Desktop Workspaces and Sessions, and all modes on other Work. |
| **Layer** | Transient surface above the Place. | Explicit draft, dirty-state, cancel, save, conflict, and return-focus semantics. `Esc` restores `previousFirstResponder` (through `GhosttyMetalView.requestFocus()` for terminals) and never silently drops unsaved input without a draft store or explicit discard. | `PaletteShell` (`⌘K` Command Palette, `⌃Tab` held MRU switcher and Shell Workspace picker), `WaitingPopover`, `MachineHealthPopover`, New Work sheet, destructive action confirmation, `NoticeView` |
| **Signal** | A statement rendered inside a declared slot of another construct. | `WindowHeader.alert` and trailing header triggers preserve header height and top-row stage anchors. Local notices occupy their own slot with an explicit content and scroll policy. | `WindowHeader.alert`, header `● N` / warning triggers, `CheckpointCard`, `InlineCallout`, `StateView`, `StatusDot` |

The Desktop frame uses `WindowHeader` for icon navigation, muted clickable ancestors beside the active Work title (`Typography.headerTitle`), the `● N` waiting trigger, and the compact warning icon + count for Machine health. A window-wide stream error replaces the title/crumb slot at the same height with a **Retry** action.

`WorkSidebarView` puts `ScopeHeader` above the [sidebar index](surfaces.md#loopflow-desktop).
At **All repositories**, the header shows selection for the root table. The index lists
visible repositories (`RepositoryRow`) and one level of branches beneath them
(`WorkSummaryRow`). A branch is an open Work with open children, regardless
of tracker kind. Inside a repository or branch, **All Work** sits above one
recursive outline (`WorkRow`). Any branch can expand inline or become the
window scope. The footer holds Settings and, at the root, the set-aside summary.

Loopflow Mobile keeps full-bleed panel switching, bottom `DeckTabBar` (`Work · Chat · Companion`), thumb-zone Companion `ModeStrip`, and connection status in `MobileDeckView`.

**Auxiliary scenes and OS panels (beside the primary Place grammar):**
Desktop also owns independent scenes and native system panels (Repositories, Settings, About, Open Source Licenses, Keyboard Shortcuts, update dialogs, the open-Work error panel, native open/save panels, and application menus). Each keeps its own open, close and return-focus path.

---

## 2. Canonical vocabulary

Four top-level nouns organize Desktop and Mobile chrome: **Repositories**,
**Work**, **Agents**, and **Review**. Use **Run** and **Session** in code, CLI
commands, and wire contracts. Desktop and Mobile can say **Workflow** for a Run
and **Conversation** or **Thread** for a Session when those words read naturally.
For example, an empty pane can say “No conversation yet.”

| Concept | Canonical Label | Retired / Avoid in UI Chrome |
|---|---|---|
| Top-level codebase | **Repositories** (`Repository`) | ~~Place~~ (collides with `ViewAddress.Place`) |
| Unit of intent | **Work** | ~~Task~~, ~~Issue~~, ~~Card~~, ~~Wave~~ / ~~Area~~ / ~~Initiative~~ (as Desktop row classes; kept only where CLI or trackers name them) |
| Work activity | **Agents** (Desktop drawer, Mobile grid) | ~~Crew~~, ~~Session Overview~~ |
| Execution | **Run** | ~~Pipeline~~, ~~Job~~ |
| Conversation | **Session** | ~~Agent~~ for a single transcript |
| Git checkout | **Workspace** | ~~Worktree~~, ~~Checkout~~ (as top-level tab/noun) |
| Host computer | **Machine** (`This Mac` for local) | ~~Host~~, ~~Node~~ |
| Run states | **Waiting · Working · Stopped · Idle** | ~~Ready~~, ~~Ready for you~~, ~~Running~~, ~~Working now~~, ~~Moving~~, ~~Not started~~, ~~Busy~~, ~~Blocked~~ |
| Entry Place | **All repositories** (at root) / **All Work** (inside a scope) | ~~Portfolio~~, ~~Ready~~ |
| Checkpoint routing / Attendance | **Attend** / **Unattend** | ~~Pin~~, ~~Watch~~, ~~Follow~~, ~~Started~~ |
| Session modes | **Chat · TUI** | ~~Terminal~~ (collides with Shell) |
| Companion modes | **Brief · Changes · Files · Workflow · Review** plus **Shell** on Mobile | ~~Pages~~ (replaced by unified Review), ~~Page~~ (collides with Place and `lf page`) |
| On-demand workspace shell | **Shell** | ~~Console~~, ~~Terminal drawer~~ |
| Open action | **Open** | ~~Page~~ (as row button) |

Each row or tile in **Agents** represents one Work ID. Runs and Sessions
belong to that Work. In Settings and Skill routing, **Agents** lists
the harness and model choices for a Skill. **Review** opens compiled `lf page`
output and landed Work on both Desktop and Mobile.

Desktop keeps `Portfolio` only in internal type names for the root Work view.
Machine-local checkout selection uses the `repositories` configuration key and
`repositories.get` / `repositories.set`, labeled **Repository selection** in
Settings.

Rust reports the Run state and display word together on `WorkExecution`.
Desktop, Mobile, terminal titles, and `lf work ls` use `status_word` for
Run labels and omit the label when it is `null`.
[Machine routing](server.md#machine-routing) covers holds, non-person waits,
failures, and unreachable Machines.

---

## 3. Desktop spatial architecture & frame laws

### Measured `WindowMetrics` (zero hardcoded OS constants)

`WindowScaffold` never hardcodes `28 pt` title bars, `76 pt` traffic-light spacers, or `12 pt` window corners:

- **`topInset`** takes the measured title bar height (`window.frame.height - window.contentLayoutRect.height`) with a floor of `WindowMetrics.unattached.topInset` (32 pt). In full screen it stays at 32 pt even when the menu bar appears.
- **`leadingControlsMaxX`** uses the window-coordinate right edge of the visible zoom button in a merged title bar (69 pt on standard macOS 26 windows). It is zero in full screen, when hidden or when unmerged. Collapsed-sidebar controls reserve `leadingControlsMaxX + Spacing.sm` only beneath the traffic lights.
- **`bottomTrailingCornerRadius`:** Read from `GeometryProxy.containerCornerInsets` at the scaffold root (`16 pt` without toolbar, `20 pt` with toolbar). Outer pane corners use macOS 26 / iOS 26 system concentric styling; interior seams and iOS 18 use `CornerRadius.pane` (`6 pt`).
- **`gutter`:** Design token (`6 pt`, owned once in `LoopflowDesign`), not a window measurement.
- **Environment & offscreen fixtures:** `EnvironmentValues.windowMetrics` is non-optional and defaults to `WindowMetrics.unattached` (`32 / 0 / 16`, unmerged). The Mac window root applies `.measuredWindowMetrics()` to overwrite it live on attach, resize, screen change, fullscreen transition, and style/toolbar changes. Offscreen `NSHostingView` snapshot harnesses inject `OffscreenSnapshot.windowMetrics` (`32 / 69 / 16`, merged) and a collapsed-sidebar fixture without drawing fake traffic lights.

### Frame invariants (checked on anchors and pixels)

1. **Top-edge flush:** `sidebarFirstControl.minY == topRowStage.minY` (within `0.5 pt`, owned by `ScopeHeader`) at every scope and density and across healthy and degraded states.
2. **Zero gap below `WindowHeader`:** `firstStage.minY - header.maxY == 0`. No floating strips exist between `WindowHeader` and the canvas.
3. **Gutter silence:** The `6 pt` gutters show only `desk`, including the ends of the seams. Pixel tests sample one device pixel inside the gutter edges.
4. **Every pane always framed:** Focused panes fill with `stage` and stroke with `1 pt paneFocusedBorder` (`stageEdge`, or `borderActive` on themes like `Contrast` dark where `stage == desk`). Unfocused panes fill with `stageUnfocused` (50% mix toward `desk`) and stroke with `1 pt border`.
5. **Location is said once:** The crumb trail renders once in `WindowHeader` (left ancestors drop first via `ViewThatFits` so the nearest crumb survives); `PaneHeader` never repeats the crumb trail. With the sidebar visible in a scoped window, `WindowHeader` omits the scope and every ancestor above it; collapsing the sidebar restores full crumbs (including the scope crumb on **All Work**).

### Closed Hybrid B + A canvas grammar

`CanvasLayout` computes pane frames for the Work window:

```text
Canvas := single(Pane)                                     // All repositories / All Work, narrow (<840pt canvas), or zoomed (⇧⌘↩)
        | split(SessionGroup, Companion, shell: Pane?)     // Wide Work default, optional Shell dock on ⌘J
```

- **Measure-driven split:** Default Session width targets `min(62%, 720 + 2 * columnInset)` while `Companion` absorbs the remaining canvas width. Snap points sit at the measure cap and `50%`. Seam ratios persist per window so navigating between Work never jumps the divider.
- **Full-width `Shell` dock (`⌘J`):** Spawns a server shell only on first explicit open (using measured rows/columns), docks beneath the canvas so Ghostty gets usable column width, and keeps shell tabs in the Shell pane header. Hiding or zooming changes presentation; only closing a tab sends `workspace.shell.close` (and closing the last tab removes the dock).
- **Responsive narrow canvas (`<840 pt` available canvas width):** Collapses cleanly to `single(focusedPane)` with a `Conversation | Companion` switcher (plus `Shell` when a Shell dock is open) in the visible pane's header, matching Mobile's single-stage flow while preserving the last wide ratio.
- **Independent Work windows** use `WindowGroup(id: "workspace", for: WorkWindowID.self)`.
  One `WorkStore` observes Work and Fleet and owns attendance, checkpoint replies,
  Run reads, Shell tab IDs and window routing. Each `WorkWindow` owns its visits,
  sidebar, split ratios, composers and notices. Its `WorkSessionDeckStore` and
  `GhosttySurfacePool` give it independent terminal viewers.

### Identity-preserving canvas & terminal ownership

Branching SwiftUI layout (`if split { HStack { A; B } } else { A }`) destroys and reconstructs `NSViewRepresentable` terminals across layout changes. `WorkCanvasHost` keeps **one flat `ZStack(alignment: .topLeading)`** over `ForEach(mountedPanes, id: \.self)` keyed by stable logical identity (`Machine + Session`, `Machine + Workspace + shell ID`, or `Place`). Layout transitions across `<840 pt`, zoom (`⇧⌘↩`), `"Open beside"`, and the `⌘J` Shell dock update `.frame`, `.position`, `.opacity`, `.allowsHitTesting`, `.accessibilityHidden`, and `Pane(isVisible:)` without unmounting live terminals.

Five concerns have separate owners.

1. **Layout placement** (visible frame and zoom/narrow state).
2. **Logical focus** (which pane the window treats as active).
3. **AppKit first responder** (owned by one `GhosttyMetalView.requestFocus() -> Bool` guard refusing ineligible, hidden, or detached views before calling `window.makeFirstResponder`, preventing retired viewers from dropping replacement focus onto the window).
4. **Session viewer attachment** (deliberately released on `TUI → Chat` or navigation away, with scroll/draft preserved in model state).
5. **Server PTY lifetime** (independent of temporary hides, zooms, or mode switches).

### Checkpoints & composer ownership

Desktop keeps checkpoint replies in `WorkStore`. Mobile uses `CheckpointReply` in Chat and Waiting.

- `CheckpointCard(.interactive)` docks directly above the scoped `Composer` in the owning Work's Session pane with a clean top hairline and zero left stripe. A Work with zero Sessions and an active checkpoint mounts that same framed Session pane beside `Brief`.
- `CheckpointCard(.pointer)` renders the compact one-row jump affordance in `WaitingPopover`, `Brief`, `Workflow`, and the TUI footer (clicking switches TUI → Chat and focuses the answering card).
- In TUI, `QueuedNotesLine` sits above `CheckpointCard(.pointer)` and `AgentsDrawer`. A terminal prompt disables **Insert**. Save and paste failures appear at the top of the pane.
- The scoped `Composer` (`72–76 pt` resting height) mounts in the Session pane's footer while Chat is visible, unmounts under TUI (moving the model switcher into the Session header/menu), and is dedicated to steering (for an Area with children and zero Sessions, it docks in the `Brief` pane footer for subtree Steer).
- `AgentsDrawer` docks below the active Session’s composer or TUI. Each open descendant contributes at most one row, using its most urgent live report (Waiting, failed Stopped, Working, then other Stopped). Idle and cached reports contribute no rows.

---

## 4. Signals placed by scope

A Signal renders in the slot of the smallest scope that contains its cause. Severity selects tone (`neutral`, `warning`, `failure`). The table describes the slot rules, including the planned `MobileHeader`.

| Cause Scope | Desktop Slot | Mobile Slot | Rules |
|---|---|---|---|
| **Window stream fault** (`workListError`, `fleetError`) | `WindowHeader.alert` (replaces **only the title/crumb slot**, exact same `metrics.topInset` height) | Connection status line in the top `safeAreaInset` of `MobileDeckView` | Desktop keeps navigation, `● N`, and Machine health visible. The message fits one line, opens in full in a popover, and offers **Retry** to restart fleet and work-list observation. |
| **Machine notice** (disk warning/unknown, cached, unreachable) | Trailing warning icon + count in `WindowHeader` → `MachineHealthPopover` | Planned connection chip in `MobileHeader` → sheet | Tone is `.warning` for disk warning or unreachable Machines and `.neutral` for cached or disk unknown. Popover lists each affected Machine by name with its verbatim sentence (`DiskNotice.sentence` or reachability freshness), `as of` timestamp, and **Retry** (`store.retryFleet()`). Never merges cached with unreachable. |
| **Pane read failure** (diff, file, run, or transcript read error) | Top of pane body inside stage (`InlineCallout` when prior reading is retained, `StateView` when empty) | Top of panel body / `StateView` | Three-part error anatomy (sentence + optional selectable verbatim mono machine error + optional action), zero left stripe, kept inside the pane. |
| **Queued Review notes** | Count in `ReviewList`, `QueuedNotesLine` below descendant pages and Chat cards for pages owned by another Work (**Open**) and in the TUI footer (**Insert**), `MetaText` above the Steer input | Count in `ReviewList` and `QueuedNotesLine` below own (**Chat**) and descendant (**Open**) pages | Hide empty counts and footers. Page counts cover one page. **Open** goes to its Work. **Chat** closes any raw terminal. **Insert** and **Steer** use the whole Work queue. Steer shows the count even when no live Session can receive it. `ReviewComments` keeps pending and sent notes per Work across Desktop windows or within a Mobile pairing. |
| **Item failure** (failed Run step, tool call, unreadable file) | Failure-tone ink + verbatim mono message on that item (no edge bar) | Same | Distinguishes genuine failure from normal stopped-without-error. |
| **Transient event** (`Work completed · Undo`) | Floating bottom overlay (`NoticeView`) | `NoticeView` floats at the bottom of the Work list and Waiting detail sheet, below the header on Work panels and their sheets. | Auto-expires, zero layout shift, neutral text ink on Undo. |

---

## 5. History & deep links

`ViewAddress` pairs a Desktop Place (**All repositories** / **All Work**, Work, Workspace, or Session) with
an optional Companion target. A file target identifies its Machine and
Workspace. A review target addresses either a compiled page (`machine`,
`workspace`, `path`, and optional `fragment`) or a landed Work (`work`).
A turn comparison keeps the Session’s Machine, Session ID, and both snapshot revisions.
Each `WorkVisit` pairs that Place with a scope. An open Work keeps its existing
window scope when its last child ends. If the scope itself ends or disappears,
resolve to the nearest eligible Work on the Place's path or **All repositories**,
leaving history intact.

- `WorkStore.route` keeps the origin window when it contains the destination.
  Otherwise it checks `scopePath(for:)` from the destination Work itself
  out to **All repositories** (`nil`), breaking ties in key order.
  With no match, the origin or last active window widens to the nearest
  common scope.
- The **All repositories** crumb opens the root table in the same window.
  `M` opens the table at the current scope. In the sidebar, `→` enters a scope
  at the root and expands a branch or steps into it elsewhere. **⌘↓** scopes
  to the focused repository or branch. The window key monitor handles **⌘↑**
  to go up one scope and yields both **⌘↑** and `M` to editors, terminals
  and web views.
- A scope change records a visit, keeping the Place if it fits or opening
  **All repositories** / **All Work**. Back, Forward and **⌃Tab** restore scope,
  Place, focus, scroll position and table cursor within the window. Reselecting
  a Place keeps focus. Pane modes and the root index's **Repositories │ All
  records** choice update in place.
- Preferences store `[WorkWindowState]` in key order and shared Shell tab IDs.
  Each window saves visits, expanded branches, filters, sidebar visibility,
  **Agents** drawer expansion (`agentsExpanded`), root view mode, split ratios
  and zoom. Closing a window removes its state unless it was the last window.
  Quit freezes the list before AppKit closes windows. Restoration never starts
  a shell. Legacy `allWork`, `ready`, `page`, and `pages` entries still decode,
  and flat single-window preferences upgrade into a one-window list.
- `lf open`, `loopflow://<repo>/task/<ID>?path=<path>&line=<n>`, `--repo`,
  macOS notification clicks, and Repositories window actions route through
  `WorkStore.route(_:from: nil)`, opening checkout files in Companion when the
  link identifies a single Workspace.

---

## 6. Server protocol

Loopflow Desktop and Loopflow Mobile share the same server operations.

| Area | Server response | Guardrail (Do Not Invent) |
|---|---|---|
| **Waiting & states** | `work.ls`, `work.show`, `machines.state` (`FleetState { machines, set_aside }`; `WorkExecution.status`: `waiting \| working \| stopped \| idle`, `failed: bool`, `status_word: string \| null`, `completion: QueuedCompletion \| null`, `primary_run`, `stops`, `addressee`, `attendance`, `reach`, `observed_at`; `lf ready` filters `status: ["waiting"]`). | Enumerate all live, unanswered, person-addressed stops, blocked landings, and failed queued completions (`WorkExecution.failedCompletion`, where `status == .waiting && completion.status == .failed`) in one `WorkTreeProjection.waiting` list keyed by `(machine, runStepId, generation)`, `(machine, workspace)`, or `(machine, work)`. Keep cached rows labeled and non-actionable. Unknown reach is never `Idle`. Failed is `stopped` with `failed: true`, separate from Waiting and normal Stopped. Non-failed queued completion (`Completes on merge`, `Ready to complete`) stays separate from Run state and Waiting counts; failed completion with no active or stopped primary Run sets `status: waiting` (`failed: false`, `status_word: "Waiting"`). Collapsed parents never inherit a child's `completion` label. |
| **Set-aside repositories** | `FleetState.set_aside` (`known { repositories }` \| `unknown { sentence }`) alongside `MachineState.repositories` (`repository_id`, `path`, `standing`: `current \| earlier_id \| not_selected \| checkout_missing \| temporary`, `launchable`, `found_at`, verbatim `sentence`). | Rust folds `set_aside` from every Machine's standings, execution, and planning ancestry (`unknown` whenever any Machine is `unreachable`). Desktop Repositories/sidebar/⌘K/Chat `#`, Mobile Work lists, and `lf work ls --all` consume that conclusion without recomputing it. Desktop adds only its local pending-Attend lift and renders each reporting Machine's `sentence` verbatim in **All records**. |
| **Repositories & usage** | `usage.repositories` (`hours_24`, `days_7`, `days_30`, `unattributed`, `machines`, `sync_error`), `harness.catalog`, `repo.tracker`. | Use repository rows from **All repositories → Repositories** (`WorkTreeProjection.portfolioRows`). Shared `WorkStore.repositoryUsage` feeds both the Repositories window and `RepositoryRow` sparklines; unmetered buckets (`metered_turns == 0`, `null` tokens) draw no bar, and `RepositoryRow` leaves the sparkline empty while loading, failed, or all-zero. |
| **Checkout membership** | `repositories.get`, `repositories.set` (required `machine`, null for local, and `change`). | Send `add` for displayed local checkouts before `manual`. Offer **Remove from this Mac** only for live local `explicitly_added` checkouts in manual mode. When the fleet conclusion is known, preview removal using the remaining current checkouts and reported subtree execution. Keep peer responses out of the local repositories cache. |
| **Missing checkouts** | `MachineState.repositories` (`launchable`, `found_at`, verbatim `sentence`), `checkout_missing` refusal (`data.repository_id`, `data.machine_id`), `repositories.set` with `relocate` or `remove`. | Show one row per reporting Machine in **Setup → Checkouts**, this Mac first. Offer **Show in Finder** only for local checkouts with a live `launchable` report. Show the bare path for live, launchable `current` rows and the server `sentence` otherwise. For set-aside repositories, group only `checkout_missing` by Machine in the footer. **Fix or remove** reveals four rows at a time. Offer **Reconnect** (`relocate`) for each path in `found_at`. Exclude local matches from untracked folders. Exclude forgotten (`not_selected`) and deleted temporary (`temporary`) checkouts. Disable **Reconnect**, **Locate…**, and **Remove** on cached rows. For existing Tasks, show refusals inline on [Desktop](surfaces.md#fix-or-remove-a-missing-checkout) and [Mobile](surfaces.md#loopflow-mobile). A live `launchable` registration hides the warning. Match only by the refusal’s Machine and repository IDs. Without a Machine ID, show the refusal and **Dismiss**. **Reconnect** requires a live match and clears all refusals for that pair. **Dismiss** clears one Task. Mobile waits for a fresh Task reading after link loss. Mobile’s **New Work** picker and destination card read paired-Machine registrations from the Task list’s fleet reading and offer **Reconnect** only for live matches on the paired Machine. Submit or retry in a separate tap. |
| **Checkpoints** | `question`, ordered `value`/`label` options, `page_path`, `addressee`, `generation`, `answer`; `run.answer` (`accepted`/`already_answered`) and `checkpoint.get` (`waiting`/`answered`/`stale`/`not_found`). | The protocol has no `default_option`, no expiry, and no checkpoint Undo RPC. Ship neutral ordered options (never accent index `0`) and a winner receipt; keep `steer.retract` strictly for steers. |
| **Machine health** | `DiskNotice` (`condition`, verbatim `sentence`), provider limits, `stateReach`, `observed_at`. | No structured free/total bytes or cleaner last-success timestamps. Render the supplied sentence and `as of` time verbatim. Never classify auth/protocol causes from untyped error strings. |
| **Run** | `run.show` (Flow name, ordered executed steps, execution ordinal, current step, exit/error, stop, optional Session), `run.ls`, `session.turn_diffs`. | No universal future branching step rail, per-step duration, or unbounded per-step stdout reader. Render ordered executed attempts, exit/error, and links to Session/checkpoint. |
| **Files & Changes** | Per-directory `workspace.files.ls`/`.find`/`.grep`/`.symbols`/`.watch`, `workspace.file.read`/`save` over read revision, and `workspace.changes`/`workspace.diff` (`base`/`head`, staged/unstaged/untracked, nullable line counts, raw patch, binary/truncated flags) on any live Workspace (bound or unbound), plus `session.turn_diffs`, `session.turn_changes`, `session.turn_patch` (`path` null or file path, returning `SessionTurnPatch`), and `session.turn_file` (`side` `"before"` or `"after"`, returning `WorkspaceFileSnapshot`). | `null` line count is unknown, not `0`. Highlight locally and cache files per `Machine + Workspace + path`. Address Workspace diffs by `WorkspaceAddress` and choose explicitly when several checkouts are live. Chat cards and pinned turns use the Session and capture pair. Pinned **Whole file** needs no live Workspace. |
| **Shell, Review, Bind, Land** | `work.review` (live and retained pages, synced landings and follow-ups), `work.review.page` (retained HTML), `work.review.pr` (PR body and merge commit), `work.create` with `follows`, `work.proof` by Machine, `workspace.shell.start`/`attach`/`close`. | `ReviewContents` combines pages and local PR details from live Machines using one Machine’s synced landing order. It includes pages named by live unanswered checkpoints, even outside the scratch walk. `ReviewList` shows each page once by title or filename and marks only pages named by live `WorkExecution.waitingStops(on:)` entries as Waiting. **Open merged** requires explicit **Complete**. Opening a row never marks it read. Opening `LandedDetail` fetches a missing PR summary on demand. The list never calls GitHub. Retained pages open without a JS bridge. Remote pages never use local file URLs. Persist Shell tab IDs client-side and reconcile attach failures. Gate confirmed-head landing and remote Session bind until routed operations exist. |

---

## 7. Desktop ↔ Mobile parity contract

**Strictly shared across platforms:**
- Canonical nouns (`Repositories`, `Work`, `Agents`, `Review`, plus `Run`, `Session`, `Workspace`, `Machine`), the four Run states (`Waiting`, `Working`, `Stopped`, `Idle`), and one shared `WorkStatusFilter` (`all | waiting | working | stopped | idle | done`) filtering strictly by Run state.
- `WorkScopes.canScope` admits open repositories and open Work with open children. **Agents** includes live Waiting, Working and Stopped Work, even without a Session.
- Mode vocabulary (`Chat`, `TUI`, `Brief`, `Changes`, `Files`, `Workflow`, `Review`, and `Shell`).
- Checkpoint question, neutral option ordering, exact `generation` submission, and answered receipt (with `44 pt` neutral touch buttons and zero numeral keycaps on Mobile).
- [Typography](../DESIGN.md#mac-type-ramp) and tone. Reserve `Old Standard TT` for full-canvas editorial views and Desktop Repository titles (`PlaceTitle`). Use Atkinson semibold `headerTitle` in `WindowHeader`, a quiet `MetaLine` in the docked `Brief`, Atkinson with `.monospacedDigit()` for counts and Spline Sans Mono for machine bytes. Waiting is amber and Working is a hollow neutral mark.

### Mobile interaction & frame

After pairing, `MobileDeckView` opens on **Waiting** beside **Work**. Its
`NavigationStack` follows the ancestors of one saved scope (`@AppStorage("scope")`).
Opening Work sets that scope to `nearestScope`, so a leaf shows its siblings
and a parent shows its children.

- **Browse.** `MobileWorkTree` lists visible repositories at the root and direct
  open children elsewhere, in `work.ls` order. Parent rows show a semibold title,
  the strongest live status in the subtree (including failure), the open
  descendant count and a chevron. Tap the row to step in or the scope title to
  open the parent.
- **Filter or search.** `WorkFeed` lists matching descendants. All results open
  directly, without counts or chevrons.
- **Agents.** `AgentsGrid` starts folded to one `AgentsHeading` at every level.
  Tap the heading to show live descendants in place, most pressing first,
  including live repositories at the root. Changing scope or opening Work folds
  the grid. The switcher opens it at the root and centers the selected tile
  or shows `AgentsHeading` if there’s no tile. Hide **Agents** during search
  or when empty. Status filters keep it visible.

Inside Work, `DeckTabBar` switches full-bleed panels (`Work · Chat · Companion`)
with a neutral selection underline. The scrollable Companion `ModeStrip` sits
above the tabs, narrowing to `Overview · Review` (no **Shell**) on repositories.
**Shell** follows the live terminal on bound Work and stays out of saved
reading modes. **Review** (`MobileReviewView`) hosts the shared `ReviewList`
and `LandedDetail` with in-panel back navigation (`‹ All N` / `Back to landed
Work`). Nested readers use `MobileSheetContainerView`.

On link loss or a failed read, each feed shows its last data until it gets
a reading on the current link. `WorkFeed.tree` uses the same cached tree as
an offline launch. Live row status, **Agents**, Run controls, **Review**, and
**Reconnect** wait for the tree to refresh. The last Run identity keeps
**Brief** and **Workflow** open. **Waiting** shows the last report from
`MobileReadyFeed.reports` with an **as of** time. Checkpoint replies require
a live Machine report. Other failed reads show dated cached content or a
`StateView` with recovery actions.
See [Loopflow Mobile](surfaces.md#loopflow-mobile) for gestures and shortcuts.

Desktop and Mobile share `WorkflowHistory` for paging and inspecting earlier
Runs. Each app supplies the current Run and its own checkpoint navigation.

---

## 8. File-by-file accountability ledger

Every Swift source file in `swift/LoopflowMac/` and `swift/LoopflowiOS/` has an explicit kind and frame status:

- **`framed`:** composes from `LoopflowDesign` frame primitives (`WindowScaffold`, `WindowHeader`, `Pane`, `PaneHeader`, `SettingRow`, `RepositoryRow`, `WorkSummaryRow`, `WorkRow`, `AgentsDrawer`, `DataTable`, `Composer`, `CheckpointCard`, `InlineCallout`, `StateView`).
- **`not yet`:** UI surface awaiting migration onto the `LoopflowDesign` frame and closed controls.
- **`non-view`:** state store, transport, native renderer, theme engine, or diagnostic infrastructure outside SwiftUI framing.

### `swift/LoopflowMac/`

| File | Ontology Kind / Role | Frame Status |
|---|---|---|
| `AppTestMode.swift` | Test & launch-routing service | `non-view` |
| `AppUpdater.swift` | Auxiliary OS panel (Sparkle updater) | `non-view` |
| `ChatShellRunner.swift` | Local shell command service for Chat | `non-view` |
| `DesktopShortcutStore.swift` | Remappable shortcut store | `non-view` |
| `LoopflowApp.swift` | App scenes (`WindowGroup` for independent Work windows, Repositories, Settings, About, Licenses, Shortcuts, error) & menus | `not yet` |
| `MacLocalWaveAgentLauncher.swift` | Local agent launch service | `non-view` |
| `OpenSourceLicenses.swift` | Auxiliary scene (licenses text reader) | `not yet` |
| `SessionChatCompletions.swift` | Transient input completion service | `non-view` |
| `SessionChatStateStore.swift` | Per-Session Chat/TUI viewport & draft store | `non-view` |
| `SessionTranscriptStore.swift` | Shared Session transcript store and process-wide Review queues | `non-view` |
| `Design/AppearanceStore.swift` | Theme & density preference store | `non-view` |
| `Design/GhosttyThemeConfiguration.swift` | Ghostty terminal palette bridge | `non-view` |
| `Design/NativeTextPalette.swift` | AppKit text palette bridge | `non-view` |
| `Design/ThemeLibrary.swift` | Theme catalog & personal-theme import/export store | `non-view` |
| `Repositories/RepositoriesStore.swift` | Repository membership, Run actions and seat order (reads shared usage from `WorkStore`) | `non-view` |
| `Repositories/RepositoriesWindowView.swift` | Auxiliary scene (`Repositories` window on `WindowScaffold`, `WindowHeader`, `StudioLayout`, `Pane`) | `framed` |
| `Repositories/RepositoryGraph.swift` | Token totals, time scales, mirrored usage graph and month brush | `framed` |
| `Repositories/RepositorySettings.swift` | Repository Work overrides and tracker status | `non-view` |
| `Repositories/RepositorySetup.swift` | Checkout, settings and membership controls | `framed` |
| `Repositories/RepositoryWaiting.swift` | Waiting and stopped Work, inline checkpoint replies and Run actions | `framed` |
| `Services/ConfigurationScope.swift` | Settings scope resolution service | `non-view` |
| `Services/DesktopLog.swift` | Diagnostic logging service | `non-view` |
| `Services/DesktopPaths.swift` | Local Desktop path resolver | `non-view` |
| `Services/DesktopVitals.swift` | Vitals instrumentation service | `non-view` |
| `Services/ExitSignals.swift` | Process exit-signal handler | `non-view` |
| `Services/InteractionFrame.swift` | Interaction frame-timing instrumentation | `non-view` |
| `Services/InteractionInput.swift` | Interaction input-timing instrumentation | `non-view` |
| `Services/LaunchJournal.swift` | Launch diagnostics journal | `non-view` |
| `Services/Perf.swift` | Performance signposts | `non-view` |
| `Services/ProcessEnvironment.swift` | Local launch environment service | `non-view` |
| `Services/RegistryQueryLocal.swift` | Local Machine/registry query service | `non-view` |
| `Services/ResponseVisibility.swift` | Session response visibility tracker | `non-view` |
| `Services/ScopedSettingsModel.swift` | Scoped settings transaction model | `non-view` |
| `Services/ServerClient.swift` | Local server socket client | `non-view` |
| `Services/ServerConnection.swift` | Relay connection lifecycle manager | `non-view` |
| `Services/SettingsProjects.swift` | Settings repository/area index | `non-view` |
| `Services/SettingsUndo.swift` | Native Undo manager for Settings edits | `non-view` |
| `Services/SnapshotService.swift` | On-demand window snapshot service | `non-view` |
| `Services/WaveOrigin.swift` | Scoped setting origin resolver | `non-view` |
| `Services/Ghostty/GhosttyKeyEvent.swift` | Native keyboard event translation | `non-view` |
| `Services/Ghostty/GhosttyManager.swift` | Ghostty runtime & `TerminalIdentity` owner | `non-view` |
| `Services/Ghostty/GhosttyTerminalView.swift` | Native Metal terminal view, pool & `requestFocus()` guard | `non-view` |
| `Services/Ghostty/ProgramStatusCallback.swift` | Terminal OSC program-status callback | `non-view` |
| `Services/Ghostty/ProgramStatusObservation.swift` | Terminal program-status observer | `non-view` |
| `Services/Ghostty/TerminalHyperlink.swift` | Terminal link preview & open helper | `non-view` |
| `Services/Ghostty/TerminalSearchBar.swift` | Transient Find bar inside terminal pane | `not yet` |
| `Views/KeyboardShortcutsView.swift` | Auxiliary scene / Settings pane (Shortcuts) | `framed` |
| `Views/MachineConnections.swift` | Settings pane (Machines status & actions) | `framed` |
| `Views/MachineFileAccess.swift` | Settings pane (file access on this Mac) | `framed` |
| `Views/MobileSettings.swift` | Settings pane (Mobile pairing & QR) | `framed` |
| `Views/ScopedSettingRow.swift` | Settings transaction row (`SettingRow`) | `framed` |
| `Views/ScopedSettings.swift` | Settings scoped editor view | `framed` |
| `Views/SettingsSearch.swift` | Settings search bar & jump results | `framed` |
| `Views/SettingsTargetPicker.swift` | Settings scope target picker | `not yet` |
| `Views/SettingsWindow.swift` | Auxiliary scene (`SettingsWindow`, `desk` sidebar + framed `stage` `Pane`) | `framed` |
| `Views/TaskHTMLView.swift` | Interactive review page view | `not yet` |
| `Views/ThemeChooser.swift` | Settings pane (Theme chooser & import) | `framed` |
| `Views/ThemeEditor.swift` | Layer (sheet for editing custom themes) | `framed` |
| `Views/WorkMemoryView.swift` | Layer (sheet for editing Work memory) | `not yet` |
| `Work/AttentionNotificationService.swift` | macOS notification & click-routing service | `non-view` |
| `Work/DesktopPreferencesStore.swift` | Per-window state list & shared shell-tab persistence | `non-view` |
| `Work/DesktopSnapshotCache.swift` | Cached Work tree & Machine report disk store | `non-view` |
| `Work/LiveWorkTransport.swift` | Live `work.ls` / `machines.state` / RPC transport | `non-view` |
| `Work/WorkActions.swift` | Per-window key monitor, window configuration, commands & shared row actions | `non-view` |
| `Work/WorkCanvasHost.swift` | Stable pane mounts and split dividers for a Work | `framed` |
| `Work/WorkChangesView.swift` | Companion comparison, hunk navigation and review notes | `framed` |
| `Work/WorkCheckpointDock.swift` | Checkpoint reply and zero-Session Conversation pane | `framed` |
| `Work/WorkCompanionStore.swift` | Per-Place Companion targets and checkout resolution | `non-view` |
| `Work/WorkAgentsDrawer.swift` | Collapsible active-agents drawer docked beneath active Work Session panes (`AgentsDrawer`, `AgentRow`) | `framed` |
| `Work/WorkDetailView.swift` | Companion `PaneHeader`, `ModeStrip` and Brief | `framed` |
| `Work/WorkDrop.swift` | Drag-and-drop payload staging helper | `non-view` |
| `Work/WorkFilesView.swift` | Paged Workspace tree, search and source reader | `framed` |
| `Work/WorkOutlinerTable.swift` | Native All repositories / All Work table renderer | `non-view` |
| `Work/WorkOutlinerView.swift` | Place (**All repositories** / **All Work** outliner on `SegmentedSwitch`, `FilterChip`, `InputField`, `InlineCallout`, and `NSTableView`) | `framed` |
| `Work/WorkPalette.swift` | Command search and held recent visits in `PaletteShell` | `framed` |
| `Work/WorkPanes.swift` | Retained Session pair and window occlusion adapter | `not yet` |
| `Work/WorkReview.swift` | Supply fleet and checkpoint data to `ReviewContents` | `non-view` |
| `Work/WorkReviewView.swift` | Subtree review pages, open merged inline completion, landed Work detail, and follow-up/revert actions | `framed` |
| `Work/WorkRoutingMatrixView.swift` | Expandable Brief section for Skill-to-Agent routing and editing | `not yet` |
| `Work/WorkSessionComposerView.swift` | Scoped Session/Area steer composer on `LoopflowDesign.Composer` | `framed` |
| `Work/WorkSessionDeckView.swift` | Single-primary Session Chat/TUI deck with `Pane`, `PaneHeader`, and `CheckpointCard` | `framed` |
| `Work/WorkShellDock.swift` | Workspace shell tabs and their mounted Ghostty views | `framed` |
| `Work/WorkSidebarView.swift` | `ScopeHeader` (anchored via `.frameAnchor(.sidebarFirstControl)`), quiet parent back link, root index on `RepositoryRow` and `WorkSummaryRow`, and recursive scoped outline on `WorkRow`, `RowChrome`/`RowLabel`, and `InputField.trigger` | `framed` |
| `Work/WorkStore.swift` | App-wide Work tree, Machine reports, shared `repositoryUsage`, `CheckpointReply`, shared shell tabs & open-window routing store | `non-view` |
| `Work/WorkTopBarView.swift` | Fixed frame (`WindowHeader` adapter with scope-aware crumb folding, `WaitingPopover`, `MachineHealthPopover`, `.alert`) | `framed` |
| `Work/WorkTreeProjection.swift` | Desktop sidebar rows, set-aside records, attendance, and Waiting and Working counts. Desktop and Mobile share tree order, scope navigation, branch rollups, and live Agent lists through `Loopflow/Models/WorkScopes.swift`. | `non-view` |
| `Work/WorkVisitLog.swift` | Per-window scope + Place Back/Forward & MRU history store | `non-view` |
| `Work/WorkWindow.swift` | Per-window scope, history, sidebar state, split ratios, terminal deck, composers & notices | `non-view` |
| `Work/WorkWindowView.swift` | Primary frame host (`WindowScaffold`, `.measuredWindowMetrics()`) | `framed` |
| `Work/WorkWorkflowView.swift` | Executed steps, checkpoint links and Run history | `framed` |
| `Work/WorkspaceActionsView.swift` | Brief workspace action controls and confirmations | `not yet` |

### `swift/LoopflowiOS/`

| File | Ontology Kind / Role | Frame Status |
|---|---|---|
| `AgentsGrid.swift` | Collapsible live **Agents** summary row and tile grid in the Work list (`AgentsHeading`, `BorderedSurface`) | `framed` |
| `GhosttySurface.swift` | Native iOS Ghostty renderer bridge | `non-view` |
| `InputApplication.swift` | Hardware keyboard `UIApplication` subclass | `non-view` |
| `InteractionFrame.swift` | Interaction frame-timing instrumentation | `non-view` |
| `InteractionInput.swift` | Interaction input-timing instrumentation | `non-view` |
| `LoopflowiOSApp.swift` | App root scene & URL routing | `not yet` |
| `MachineCodeScanner.swift` | Pairing QR scanner view & permission states | `not yet` |
| `MachineConnectionView.swift` | Place (unpaired setup & Machine pairing) | `not yet` |
| `MachineKeychain.swift` | Paired Machine credential storage | `non-view` |
| `MachineTheme.swift` | iOS `LoopflowDesign` theme bootstrap & appearance bridge | `non-view` |
| `MobileDeckView.swift` | Swipeable panel host with DeckTabBar, ModeStrip, saved scope, and connection status | `framed` |
| `MobileNewWorkView.swift` | Layer (sheet for New Work creation) | `not yet` |
| `MobileReadyView.swift` | Place (Mobile waiting list and decision cards) | `not yet` |
| `MobileRepositoryPicker.swift` | Layer (sheet for repository selection) | `not yet` |
| `MobileReviewPage.swift` | Mode / Layer (interactive review page & optional bridge; read-only when retained) | `not yet` |
| `MobileReviewView.swift` | Mode (shared `ReviewList`, `LandedDetail`, and `MobileReviewPage` host) | `framed` |
| `MobileSheetContainerView.swift` | Layer (detented nested reader sheet stack) | `not yet` |
| `MobileWorkflowView.swift` | Mode (executed steps and earlier workflows) | `framed` |
| `Perf.swift` | Performance signposts | `non-view` |
| `SessionChatContainerView.swift` | Mode (Session Chat transcript and reply receipts) | `not yet` |
| `SessionTerminal.swift` | Mode (Session TUI container and takeover) | `not yet` |
| `TerminalView.swift` | UIKit terminal view & software accessory bar | `non-view` |
| `WorkFilesTreeView.swift` | Mode (Workspace directory tree) | `not yet` |
| `WorkListView.swift` | Place (Mobile scoped Work list, embedded Agents grid, pending creations, filters and completion sheets) | `not yet` |
| `WorkPanelsView.swift` | Chat and Companion panels with nested readers | `framed` |
