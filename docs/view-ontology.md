# Loopflow View Ontology

Closed UI architecture for **Loopflow Desktop** (macOS 26) and **Loopflow Mobile** (iOS 18).

Every surface belongs to one of **five typed UI kinds** (`Place`, `Pane`, `Mode`, `Layer`, `Signal`) mounted inside a fixed **`WindowScaffold`** frame (on Desktop) or **`Deck`** frame (on Mobile). Making invalid combinations unspellable in `LoopflowDesign` prevents floating notice strips, duplicate headers, unframed text on `desk`, and terminal teardown on resize.

## Example: one Work window with two low-disk Machines

```text
 x=0          244  250                                                  W-6  W
 ┌─────────────┬──┬──────────────────────────────────────────────────────┬──┐ y=0
 │ ● ● ●   [+] │  │ ‹ ›  All Work / Delivery / Record one Run            │  │
 │             │  │                 1 waiting · 2 working · mini [Disk low · 2] │
 ├─────────────┤  ├────────────────────────────────┬──┬──────────────────┤  │ y=topInset
 │ Search   ⌘K │  │ Chat │ TUI  [Session ▾]     ⋯  │  │ Attend  Memory ⋯ │  │ ← ONE top line:
 │ Waiting 1 … │  ├────────────────────────────────┤  ├──────────────────┤  │   sidebarFirstControl.minY
 │ ▾ Studio    │  │                                │  │                  │  │   == topRowStage.minY
 │   ▾ Delivery│  │  Session Pane (focused stage)  │  │ Companion Pane   │  │
 │   ● Record… │  │  [CheckpointCard]              │  │ (stageUnfocused  │  │
 │             │  │  [Composer (Chat only)]        │  │  + 1pt border)   │  │
 │             │  ├────────────────────────────────┴──┴──────────────────┤  │
 │             │  │ Shell Dock (full width, on demand via ⌘J)            │  │
 └─────────────┴──┴──────────────────────────────────────────────────────┴──┘ y=H-6
```

- **Place:** `Work(id)` (the window's single current destination, joined to Back/Forward history).
- **Fixed frame:** Full-height `Sidebar` on the left; `WindowHeader` running head above the canvas column at measured `metrics.topInset` with zero vertical gap beneath it.
- **Panes & Modes:** Focused `Session` pane in `Chat` mode beside an unfocused `Companion` pane (framed on `stageUnfocused` with `1 pt border`), plus an optional `Shell` dock. Location appears once in `WindowHeader` rather than repeating inside the Detail/Companion pane header.
- **Signals:** Two low-disk Machines surface as one trailing `Chip` (`Disk low · 2`) inside `WindowHeader`. Clicking the chip opens a **Layer** (popover) listing each Machine's name, verbatim sentence, and `as of` timestamp. `sidebarFirstControl.minY` stays level with `topRowStage.minY` whether zero or five Machines report warnings.

---

## 1. The five typed kinds and fixed frame parts

Every UI construct belongs to exactly one kind. Mixing kinds produces floating strips, competing answering surfaces, and broken back-navigation.

| Kind | Definition | Contract | Instances |
|---|---|---|---|
| **Place** | Where a window or scene is. Holds an address and joins Back/Forward history; one active Place per primary window. | `lf open` or a scene route can name it. Includes iPhone's unpaired setup scene before the `Deck`. | `AllWork`, `Work(WorkId)`, unbound `Workspace` / `Session`, Mobile unpaired setup |
| **Pane** | A framed region inside a Place that can hold keyboard focus. | Always framed (`stage` + `1 pt paneFocusedBorder` focused; `stageUnfocused` + `1 pt border` unfocused) with at most one `PaneHeader`. Presentation is separate from ownership (Desktop projects inline; Mobile may open a detented reader sheet for the same selection). | `Session`, `Companion`, `Shell` |
| **Mode** | Local view state inside a Pane. | Remembered per Work; switching modes updates in place and never appends to Back/Forward history. | **Session:** `Chat`, `TUI`. **Companion:** `Brief`, `Changes`, `Files`, `Run`, `Pages`. |
| **Layer** | Transient surface above the Place. | Explicit draft, dirty-state, cancel, save, conflict, and return-focus semantics. `Esc` restores prior focus and never silently drops unsaved input without a draft store or explicit discard. | `Palette` (`⌘K` / `⌃Tab`), `Popover` (`Waiting`, Machine status), `Sheet` (`NewWork`, `Bind`, `Memory`, Mobile readers), `Confirm` (destructive verb), `NoticeView` (toast) |
| **Signal** | A statement rendered inside a declared slot of another construct. | Window-level signals (`WindowHeader.alert`, header `Chip`) preserve invariant header height and top-row stage anchors so showing or hiding them shifts zero outer frame pixels. Local signals (two-line error callout, `CheckpointCard`) occupy height strictly inside their own declared slot with an explicit content/scroll policy. | `WindowHeader.alert`, header `Chip`, `PaneStatus`, `InlineCallout`, `StateView`, `CheckpointCard`, `StatusDot`, header/row counts |

**Fixed frame parts (outside the five kinds):**
- **`WindowHeader`** (Desktop) / **`MobileHeader`** (Mobile): canvas running head carrying navigation, location crumbs, live counts, Machine label, and trailing status chip — or switching its crumb slot to `.alert` at the same height on window-wide stream errors.
- **`Sidebar`** (Desktop) / **`DeckTabBar`** (Mobile): persistent Work index and panel switcher.

**Auxiliary scenes and OS panels (beside the primary Place grammar):**
Desktop also owns independent scenes and native system panels (`Settings`, `About`, `Open Source Licenses`, `Keyboard Shortcuts`, `Telemetry`, update dialogs, open-Work error panel, native open/save panels, and application menus). Each keeps its own open/close and return-focus path rather than being forced into the primary Work Place grammar.

---

## 2. Canonical vocabulary

Shared across Rust wire sentences, CLI help, Loopflow Desktop, and Loopflow Mobile:

| Concept | Canonical Label | Retired / Avoid in UI Chrome |
|---|---|---|
| Unit of intent | **Work** | ~~Task~~, ~~Issue~~, ~~Card~~ |
| Execution | **Run** | ~~Workflow~~, ~~Pipeline~~, ~~Job~~ |
| Conversation | **Session** | ~~Agent~~, ~~Thread~~ |
| Git checkout | **Workspace** | ~~Worktree~~, ~~Checkout~~ (as top-level tab/noun) |
| Host computer | **Machine** (`This Mac` for local) | ~~Host~~, ~~Node~~ |
| Run states | **Waiting · Working · Stopped · Idle** | ~~Ready~~, ~~Ready for you~~, ~~Running~~, ~~Working now~~, ~~Moving~~, ~~Not started~~, ~~Busy~~, ~~Blocked~~ |
| Sidebar inclusion | **Attend** / **Unattend** | ~~Pin~~, ~~Watch~~, ~~Follow~~, ~~Started~~ |
| Session modes | **Chat · TUI** | ~~Terminal~~ (collides with `Shell`) |
| Companion modes | **Brief · Changes · Files · Run · Pages** | ~~Page~~ (collides with Place and `lf page`), ~~Review~~ (collides with diff review) |
| On-demand workspace shell | **Shell** | ~~Console~~, ~~Terminal drawer~~ |
| Open action | **Open** | ~~Page~~ (as row button) |

Cross-platform state predicates belong in Rust on the wire so CLI, Desktop, and Mobile agree on Waiting, Working, Stopped (distinguishing failure from normal stop), Held, non-person waits, and unreachable/unknown Machines. Unknown reach is never evidence of `Idle`.

---

## 3. Desktop spatial architecture & frame laws

### Measured `WindowMetrics` (zero hardcoded OS constants)

`WindowScaffold` never hardcodes `28 pt` title bars, `76 pt` traffic-light spacers, or `12 pt` window corners:

- **`topInset`:** `max(WindowMetrics.unattached.topInset, window.frame.height - window.contentLayoutRect.height)`. Live macOS 26 merged scenes measure `32 pt` without an `NSToolbar` (`40 pt` with one); the `32 pt` unattached floor prevents borderless, fullscreen, or unattached views from collapsing the running head to zero.
- **`leadingControlsMaxX`:** Converted `maxX` of `standardWindowButton(.zoomButton)` in window coordinates when merged and visible (`69 pt` in standard macOS 26 merged scenes; `0` when hidden or unmerged). Collapsed-sidebar leading controls reserve `leadingControlsMaxX + Spacing.sm` only when the canvas column lies beneath the traffic lights.
- **`bottomTrailingCornerRadius`:** Read from `GeometryProxy.containerCornerInsets` at the scaffold root (`16 pt` without toolbar, `20 pt` with toolbar). Outer pane corners use macOS 26 / iOS 26 system concentric styling; interior seams and iOS 18 use `CornerRadius.pane` (`6 pt`).
- **`gutter`:** Design token (`6 pt`, owned once in `LoopflowDesign`), not a window measurement.
- **Environment & offscreen fixtures:** `EnvironmentValues.windowMetrics` is non-optional and defaults to `WindowMetrics.unattached` (`32 / 0 / 16`, unmerged). The Mac window root applies `.measuredWindowMetrics()` to overwrite it live on attach, resize, screen change, fullscreen transition, and style/toolbar changes. Offscreen `NSHostingView` snapshot harnesses inject `WindowMetrics.detachedFixture` (`32 / 69 / 16`, merged) and a collapsed-sidebar fixture without drawing fake traffic lights.

### Frame invariants (checked on anchors and pixels)

1. **Top-edge flush:** `sidebarFirstControl.minY == topRowStage.minY` (within `0.5 pt`) at both densities and across healthy and degraded states.
2. **Zero gap below `WindowHeader`:** `firstStage.minY - header.maxY == 0`. No floating strips exist between `WindowHeader` and the canvas.
3. **Gutter silence:** Interior straight `6 pt` gutters contain only `desk` pixels (inset 1 device pixel from clips/strokes), with `DeskSeamTicks` strictly corner-registered and `internal` to `LoopflowDesign`.
4. **Every pane always framed:** Focused panes fill with `stage` and stroke with `1 pt paneFocusedBorder` (`stageEdge`, or `borderActive` on themes like `Contrast` dark where `stage == desk`). Unfocused panes fill with `stageUnfocused` (50% mix toward `desk`) and stroke with `1 pt border`.
5. **Location is said once:** The crumb trail renders once in `WindowHeader` (left ancestors drop first via `ViewThatFits` so the nearest crumb survives); `PaneHeader` never repeats the crumb trail.

### Closed Hybrid B + A canvas grammar

```text
Canvas := single(Pane)                                     // AllWork, narrow (<840pt canvas), or zoomed (⇧⌘↩)
        | split(SessionGroup, Companion, shell: Pane?)     // Wide Work default, optional Shell dock on ⌘J
```

- **Measure-driven split:** Default Session width targets `min(62%, 720 + 2 * paneInset)` while `Companion` absorbs the remaining canvas width. Snap points sit at the measure cap and `50%`. Seam ratios persist per window so navigating between Work never jumps the divider.
- **Full-width `Shell` dock (`⌘J`):** Spawns a server shell only on first explicit open (using measured rows/columns), docks beneath the canvas so Ghostty gets usable column width, and keeps shell tabs in the Shell pane header. Hiding or zooming changes presentation; only closing a tab sends `workspace.shell.close`.
- **Responsive narrow canvas (`<840 pt` available canvas width):** Collapses cleanly to `single(focusedPane)` with a `Session | Companion` switch (and reachable narrow Shell destination), matching iPhone's single-stage flow while preserving the last wide ratio.
- **Single-window honesty:** Desktop currently runs a singleton Work window (`Window("Loopflow", id: "workspace")`). Do not promise a second Work window as a layout escape until independent windows own separate navigation, seams, focus, and server viewer rules. Arbitrary cross-checks use in-place round-trips (such as `Whole file` ↔ diff preserving hunk and line, Session switching, and narrow Shell access).

### Identity-preserving `Canvas` & terminal ownership

Branching SwiftUI layout (`if split { HStack { A; B } } else { A }`) destroys and reconstructs `NSViewRepresentable` terminals across layout changes. The multi-arrangement `Canvas` keeps **one flat `ZStack(alignment: .topLeading)`** over `ForEach(presentation.mountedPanes)` keyed by stable logical identity (`Machine + Session`, `Machine + Workspace + ShellID`, or `Place`), updating only `.frame`, `.position`, `.opacity`, `.allowsHitTesting`, and `.accessibilityHidden`.

Five concerns stay strictly separate:
1. **Layout placement** (visible frame and zoom/narrow state).
2. **Logical focus** (which pane the window treats as active).
3. **AppKit first responder** (owned by one `GhosttyMetalView.requestFocus() -> Bool` guard refusing ineligible, hidden, or detached views before calling `window.makeFirstResponder`, preventing retired viewers from dropping replacement focus onto the window).
4. **Session viewer attachment** (deliberately released on `TUI → Chat` or navigation away, with scroll/draft preserved in model state).
5. **Server PTY lifetime** (independent of temporary hides, zooms, or mode switches).

### Checkpoints & `Composer` ownership

- **One answering surface:** Checkpoints are answered in the owning Work's `Session` pane (docked above `Composer`, including Works that have no Session yet, and reachable via a jump from `TUI`).
- **Pointers everywhere else:** Global `Waiting` lists, `Brief`, and `Run` show pointers that jump to the owning answering surface rather than duplicating conflicting live answer controls.
- **`Composer` belongs to the `Session` pane:** It lives in the `Session` pane's footer slot (unmounted in `TUI`), never as an unframed desk strip below the split.

---

## 4. Signals placed by scope

A Signal renders inside the declared slot of the smallest scope that contains its cause, and nowhere else. Severity selects tone (`neutral`, `warning`, `failure`), never layout geometry.

| Cause Scope | Desktop Slot | Mobile Slot | Rules |
|---|---|---|---|
| **Window stream fault** (`workListError`, `fleetError`) | `WindowHeader.alert` (replaces **only the crumb slot**, exact same `metrics.topInset` height) | Top `safeAreaInset` bar on `Deck` | Leading navigation, trailing counts, Machine label, and trailing `Chip` stay visible. Truncated to one line with full verbatim text in a click popover; shows Retry only when the store can restart an ended observation stream. |
| **Machine notice** (disk warning/unknown, cached, unreachable) | Trailing `Chip` in `WindowHeader` → popover | Connection chip in `MobileHeader` → sheet | Counts each kind separately in fixed words (`Disk low · N`, `Disk unknown · N`, `Cached · N`, `Unreachable · N`), never merging cached with unreachable. Popover lists each affected Machine by name with its verbatim sentence (`DiskNotice.sentence` or `stateReach.freshness(observedAt:)`) and `as of` evidence. Tone matches worst supplied `DiskNotice.condition` (neutral for freshness-only). |
| **Pane read failure** (diff, file, run, or transcript read error) | Top of pane body inside stage (`InlineCallout` when prior reading is retained; `StateView` when empty) | Top of panel body / `StateView` | Never stacks unframed text above panes. |
| **Item failure** (failed Run step, tool call, unreadable file) | Leading `2 pt` failure spine + verbatim mono message on that item | Same | Distinguishes genuine failure from normal stopped-without-error. |
| **Transient event** (`Work completed · Undo`, pinned line note) | Floating bottom overlay (`NoticeView`) | Floating bottom overlay (`NoticeView`) | Auto-expires, zero layout shift, neutral text ink on Undo. |

---

## 5. Typed `ViewAddress`, history & deep links

Navigation, cross-pane jumps, and `WorkVisitLog` entries use a typed sum type rather than unconstrained nullable fields so invalid combinations cannot be constructed:

```swift
public struct ViewAddress: Hashable, Codable, Sendable {
    public let place: Place
    public let target: Target?

    public enum Place: Hashable, Codable, Sendable {
        case allWork
        case work(WorkId)
        case workspace(MachineId, WorkspaceId)
        case session(MachineId, SessionId)
    }

    public enum Target: Hashable, Codable, Sendable {
        case session(MachineId, SessionId, SessionMode)
        case file(MachineId, WorkspaceId, path: String, line: Int?, revision: String?)
        case changes(WorkId, MachineId, comparison: String, path: String?, side: DiffSide?, line: Int?)
        case run(MachineId, RunId, step: String?)
        case checkpoint(MachineId, runStepId: String, generation: Int)
        case page(WorkspaceId, path: String)
        case shell(WorkspaceId, shellId: String)
    }
}
```

- **History vs mode vs MRU:** Back/Forward (`⌘[` / `⌘]`) steps across `Place` entries with saved focus and scroll position. Switching `Mode` updates the current entry in place. Held `⌃Tab` MRU stays distinct from Back/Forward.
- **Persistence boundaries:** Modes and selections persist per Work; seam ratios, sidebar visibility, and zoom persist per window; drafts persist per target. Preference decoders retain legacy `.ready` entries so upgrades never discard saved preferences.
- **Live CLI & URL entry points:** Today `lf open` (`loopflow://<repo>/task/<ID>?path=<path>&line=<n>`) and `lf page show` are the shipped CLI entry points. Direct `ViewAddress` subcommands (`lf desktop files`, `lf desktop diff`, embedded `lf page open`) land only alongside matching CLI/URL contract and DTO tests while preserving existing browser and quiet-URL behavior.

---

## 6. Honest Protocol Rev 32 alignment

Loopflow Desktop and Loopflow Mobile build directly against Protocol Rev 32 without inventing unsupported RPCs or speculative UI promises:

| Area | Supplied by Rev 32 | Guardrail (Do Not Invent) |
|---|---|---|
| **Waiting & states** | `work.ls`, `work.show`, `machines.state` (`execution`, `primary_run`, `stops`, `addressee`, `attendance`, `reach`, `observed_at`). | Enumerate all live, unanswered, person-addressed stops keyed by `Machine + runStepId + generation`. Keep cached rows labeled and non-actionable. Unknown reach is never `Idle`. |
| **Checkpoints** | `question`, ordered `value`/`label` options, `page_path`, `addressee`, `generation`, `answer`; `run.answer` (`accepted`/`already_answered`) and `checkpoint.get` (`waiting`/`answered`/`stale`/`not_found`). | Rev 32 has no `default_option`, no expiry, and no checkpoint Undo RPC. Ship neutral ordered options (never accent index `0`) and a winner receipt; keep `steer.retract` strictly for steers. |
| **Machine health** | `DiskNotice` (`condition`, verbatim `sentence`), provider limits, `stateReach`, `observed_at`. | No structured free/total bytes or cleaner last-success timestamps. Render the supplied sentence and `as of` time verbatim. Never classify auth/protocol causes from untyped error strings. |
| **Run** | `run.show` (Flow name, ordered executed steps, execution ordinal, current step, exit/error, stop, optional Session), `run.ls`, `session.turn_diffs`. | No universal future branching step rail, per-step duration, or unbounded per-step stdout reader. Render ordered executed attempts, exit/error, and links to Session/checkpoint. |
| **Files & Changes** | Per-directory `workspace.files.ls`/`.find`/`.grep`/`.symbols`/`.watch`, `workspace.file.read`/`write` over read revision; Work diff (`base`/`head`, staged/unstaged/untracked, nullable line counts, raw patch, binary/truncated flags) and `session.turn_diffs`. | `null` line count is unknown, not `0`. Highlight locally; cache per `Machine + Workspace + path`; qualify or refuse ambiguous checkouts rather than showing another Workspace's diff. |
| **Shell, Pages, Bind, Land** | `workspace.shell.start`/`attach`/`close`; embedded HTML bridge (`TaskHTMLView`, `MobileReviewPage`). | No server shell-tab inventory (persist tab IDs client-side and reconcile attach failures). Never substitute a Machine-local `file://` URL for a remote page. Gate unsupported write paths (such as confirmed-head landing or remote session bind) until routed operations exist. |

---

## 7. Desktop ↔ Mobile parity contract

**Strictly shared across platforms:**
- Canonical nouns (`Work`, `Run`, `Session`, `Workspace`, `Machine`) and the four Run states (`Waiting`, `Working`, `Stopped`, `Idle`).
- Mode names (`Chat`, `TUI`, `Brief`, `Changes`, `Files`, `Run`, `Pages`, `Shell`) and `ViewAddress` deep links.
- Checkpoint question, neutral option ordering, exact `generation` submission, and answered receipt.
- Content typography rule (serif only for Work title in `Brief`, Atkinson + `.monospacedDigit()` for UI/counts, Spline Sans Mono for machine bytes) and tone semantics (amber Waiting, neutral hollow Working).

**Deliberately idiomatic on Loopflow Mobile:**
- **Unpaired setup:** Full address/QR pairing scene sits before the `Deck`, with manual fallback and keychain/permission recovery.
- **Spatial model:** Full-bleed stage (no inset bordered frame-inside-glass) inside a 3-panel horizontal swipe `Deck` plus pinch-out `SessionOverviewGridView`.
- **Thumb zone:** Bottom `DeckTabBar` (`Work | Chat | Companion`) with Companion's `ModeStrip` docked directly above it, keeping `Brief` addressable alongside `Shell` as its own destination.
- **Touch & accessibility:** 44 pt full-width touch buttons with **no keycap numerals**, detented `Sheet` readers preserving nested navigation stacks, swipe/long-press row actions, hardware-keyboard commands, and Dynamic Type (no Compact/Comfortable toggle).

---

## 8. File-by-file accountability ledger (78 Mac + 23 iOS = 101 files)

Every Swift source file in `swift/LoopflowMac/` and `swift/LoopflowiOS/` has an explicit kind and frame status:

- **`framed`:** composes from `LoopflowDesign` frame primitives (`WindowScaffold`, `WindowHeader`, `Pane`, `PaneHeader`).
- **`not yet`:** UI surface awaiting migration onto the `LoopflowDesign` frame and closed controls.
- **`non-view`:** state store, transport, native renderer, theme engine, or diagnostic infrastructure outside SwiftUI framing.

### `swift/LoopflowMac/` (78 files)

| File | Ontology Kind / Role | Frame Status |
|---|---|---|
| `AppTestMode.swift` | Test & launch-routing service | `non-view` |
| `AppUpdater.swift` | Auxiliary OS panel (Sparkle updater) | `non-view` |
| `ChatShellRunner.swift` | Local shell command service for Chat | `non-view` |
| `DesktopShortcutStore.swift` | Remappable shortcut store | `non-view` |
| `LoopflowApp.swift` | App scenes & menus (Work, Settings, About, Licenses, Shortcuts, Telemetry, error) | `not yet` |
| `LoopflowState.swift` | App-level state & selected repository | `non-view` |
| `MacLocalWaveAgentLauncher.swift` | Local agent launch service | `non-view` |
| `OpenSourceLicenses.swift` | Auxiliary scene (licenses text reader) | `not yet` |
| `SessionChatCompletions.swift` | Transient input completion service | `non-view` |
| `SessionChatStateStore.swift` | Per-Session Chat/TUI viewport & draft store | `non-view` |
| `SessionTranscriptStore.swift` | Shared Session transcript store | `non-view` |
| `Design/AppearanceStore.swift` | Theme & density preference store | `non-view` |
| `Design/EmptyState.swift` | Duplicate empty-state view (to merge into `StateView`) | `not yet` |
| `Design/GhosttyThemeConfiguration.swift` | Ghostty terminal palette bridge | `non-view` |
| `Design/NativeTextPalette.swift` | AppKit text palette bridge | `non-view` |
| `Design/ThemeLibrary.swift` | Theme catalog & personal-theme import/export store | `non-view` |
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
| `Views/KeyboardShortcutsView.swift` | Auxiliary scene / Settings pane (Shortcuts) | `not yet` |
| `Views/MachineConnections.swift` | Settings pane (Machines status & actions) | `not yet` |
| `Views/MobileSettings.swift` | Settings pane (Mobile pairing & QR) | `not yet` |
| `Views/ScopedSettingRow.swift` | Settings transaction row | `not yet` |
| `Views/ScopedSettings.swift` | Settings scoped editor view | `not yet` |
| `Views/SettingsSearch.swift` | Settings search bar & jump results | `not yet` |
| `Views/SettingsTargetPicker.swift` | Settings scope target picker | `not yet` |
| `Views/SettingsWindow.swift` | Auxiliary scene (`SettingsWindow`) | `not yet` |
| `Views/TaskHTMLView.swift` | Interactive review page view (`Companion: Pages`) | `not yet` |
| `Views/TelemetryDashboardView.swift` | Auxiliary scene (Telemetry diagnostics) | `not yet` |
| `Views/ThemeChooser.swift` | Settings pane (Theme chooser & import) | `not yet` |
| `Views/ThemeEditor.swift` | Layer (`Sheet` / editor for custom themes) | `not yet` |
| `Views/WorkMemoryView.swift` | Layer (`Sheet`: editable Work memory) | `not yet` |
| `Work/AttentionNotificationService.swift` | macOS notification & click-routing service | `non-view` |
| `Work/DesktopPreferencesStore.swift` | Window & Work preference persistence | `non-view` |
| `Work/DesktopSnapshotCache.swift` | Cached Work tree & Machine report disk store | `non-view` |
| `Work/LiveWorkTransport.swift` | Live `work.ls` / `machines.state` / RPC transport | `non-view` |
| `Work/MultiplexerStore.swift` | Split layout & pane focus state store | `non-view` |
| `Work/WorkActions.swift` | Per-window key monitor, window configuration & commands | `non-view` |
| `Work/WorkCheckoutBrowser.swift` | Workspace file/diff browse state store | `non-view` |
| `Work/WorkCheckoutBrowserView.swift` | Sheet (`Files` / `Changes` browser, to embed in `Companion`) | `not yet` |
| `Work/WorkCommandSlipView.swift` | Legacy waiting/working slip (to replace with Waiting popover + `CheckpointCard`) | `not yet` |
| `Work/WorkDetailView.swift` | Pane (`Detail` / `Brief` — `PaneHeader` framed, crumbs moved to `WindowHeader`) | `framed` |
| `Work/WorkDrop.swift` | Drag-and-drop payload staging helper | `non-view` |
| `Work/WorkInputLineView.swift` | Legacy bottom desk input strip (to fold into Session `Composer`) | `not yet` |
| `Work/WorkOutlinerView.swift` | Place (`AllWork` outliner & legacy notice row, hosted in `Pane`) | `not yet` |
| `Work/WorkPanes.swift` | Framed pane host & occlusion visibility adapter | `framed` |
| `Work/WorkRoutingMatrixView.swift` | Expandable `Brief` section (Skill→Agent routing & edit sheets) | `not yet` |
| `Work/WorkSessionDeckView.swift` | Pane (`Session`: `Pane` + `PaneHeader` framed, Chat/TUI deck) | `framed` |
| `Work/WorkSidebarView.swift` | Fixed frame (`Sidebar`, anchored via `.frameAnchor(.sidebarFirstControl)`) | `not yet` |
| `Work/WorkStore.swift` | Primary Work tree, Machine reports & action store | `non-view` |
| `Work/WorkTopBarView.swift` | Fixed frame (`WindowHeader` adapter, `WorkHealthSummary` chip/popover, `.alert`) + `MRUSwitcherHUD` | `framed` |
| `Work/WorkTreeProjection.swift` | Work tree, attendance, waiting/working projection | `non-view` |
| `Work/WorkVisitLog.swift` | Place Back/Forward & MRU history store | `non-view` |
| `Work/WorkWindowView.swift` | Primary frame host (`WindowScaffold`, `.measuredWindowMetrics()`) | `framed` |
| `Work/WorkspaceActionsView.swift` | `Brief` workspace action controls & confirmations | `not yet` |

### `swift/LoopflowiOS/` (23 files)

| File | Ontology Kind / Role | Frame Status |
|---|---|---|
| `GhosttySurface.swift` | Native iOS Ghostty renderer bridge | `non-view` |
| `InputApplication.swift` | Hardware keyboard `UIApplication` subclass | `non-view` |
| `InteractionFrame.swift` | Interaction frame-timing instrumentation | `non-view` |
| `InteractionInput.swift` | Interaction input-timing instrumentation | `non-view` |
| `LoopflowiOSApp.swift` | App root scene & URL routing | `not yet` |
| `MachineCodeScanner.swift` | Pairing QR scanner view & permission states | `not yet` |
| `MachineConnectionView.swift` | Place (unpaired setup & Machine pairing) | `not yet` |
| `MachineKeychain.swift` | Paired Machine credential storage | `non-view` |
| `MachineTheme.swift` | iOS `LoopflowDesign` theme bootstrap & appearance bridge | `non-view` |
| `MobileDeckView.swift` | Fixed frame (`Deck` + `DeckTabBar` + `MobileHeader`) | `not yet` |
| `MobileNewTaskView.swift` | Layer (`Sheet`: multi-stage New Work creation & saved requests) | `not yet` |
| `MobileReadyView.swift` | Place (Mobile `Waiting` home & decision cards) | `not yet` |
| `MobileRepositoryPicker.swift` | Layer (`Sheet`: repository selection) | `not yet` |
| `MobileReviewPage.swift` | Mode / Layer (interactive review page & bridge) | `not yet` |
| `MobileSheetContainerView.swift` | Layer (detented nested reader sheet stack) | `not yet` |
| `Perf.swift` | Performance signposts | `non-view` |
| `SessionChatContainerView.swift` | Mode (`Session: Chat` transcript & reply receipts) | `not yet` |
| `SessionOverviewGridView.swift` | Layer (pinch-out Session overview grid) | `not yet` |
| `SessionTerminal.swift` | Mode (`Session: TUI` UIKit/Ghostty container & takeover) | `not yet` |
| `TaskFilesTreeView.swift` | Mode (`Companion: Files` directory tree) | `not yet` |
| `TaskListView.swift` | Place (Mobile `Work` list, filters & completion sheets) | `not yet` |
| `TaskWorkspaceView.swift` | Pane (`Chat` + `Companion` modes & sheets) | `not yet` |
| `TerminalView.swift` | UIKit terminal view & software accessory bar | `non-view` |
