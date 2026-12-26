# LOO-1131 — Tap terminal links in iPhone Sessions

Indivisible change, one PR, on the `mobile` flow. About 250 lines with tests.

## Outcome & demo

Tap a link in an iPhone terminal (a raw Session or the Task's shell) and it goes to the right place. A touch still sends nothing to the running program — the invariant `SessionTerminalController` already states:

| Link | What the tap does |
| --- | --- |
| File inside the Task's checkout, with a line | Opens `MobileSheetStack.Page.file(path:line:)` at the line immediately |
| File inside the Task's checkout, no line | Opens `MobileSheetStack.Page.fileReference(path:)`, the page a Chat file reference opens (a changed file shows its diff) |
| Any link while the program tracks every mouse move (DEC mode 1003) | Not probed; the tap behaves as it does today |
| `loopflow://…` | Opens that Work in the app via `openDeepLink` immediately |
| `http`, `https`, `mailto` | Posts a `Notice` naming the destination (e.g. `github.com/loopflowstudio/loopflow/pull/2252`) with **Open link**; that second tap calls `openURL` |
| File outside the checkout (or no checkout) | Posts `Notice`: `This file reference is outside the Workspace.` |
| External app scheme or malformed target | Posts `Notice` with the shared `TerminalHyperlink` refusal sentence |

In-app destinations open on the first tap because a sheet swipes away. Leaving the app takes a second tap: terminal rows are ~16 pt tall, OSC 8 hides its target behind display text, and 46 columns rarely fit a full URL. The existing `NoticeView` acts as the phone's ⌘-hover — naming where the link goes before leaving the app, adding zero terminal chrome.

A tap that misses any link keeps today's behavior (focuses the terminal only when a hardware keyboard is connected).

### Demo

Open a Task's Session on iPhone after its agent published a PR. Tap the PR URL: the `Notice` reads `github.com/…/pull/N` with **Open link**, and **Open link** opens GitHub. In the Task's shell run `printf '\e]8;;file://%s/AGENTS.md#L12\e\\guide\e]8;;\e\\\n' "$PWD"` and tap `guide`: the file sheet opens `AGENTS.md` at line 12.

### Headless acceptance checks

```sh
uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/SessionTerminalTests
swift test --package-path swift --filter "TerminalHyperlinkTests|HyperlinkDestinationTests"
uv run python scripts/check_swift_multiplatform_boundaries.py
```

Plus Simulator PNG captures of the terminal with the **Open link** `Notice` and the opened file sheet across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`, exported via `xcrun xcresulttool export attachments` and inspected directly before publish.

## Verified probe findings (GhosttyKit `a60e9e2-lf8`, iOS Simulator)

Ran a live `SessionTerminalTests` probe against the pinned iOS Simulator slice (`GhosttyKit-a60e9e2-lf8`) and checked `libghostty.a`:

- `link-previews = true` and `mouse-shift-capture = never` load in `GhosttyRuntime.load` with **0 config diagnostics**.
- `ghostty_surface_mouse_pos` multiplies `(x, y)` by the surface's `(scale_x, scale_y)` internally and ignores stationary moves within `1.0 px`. Passing **UIKit points** (top-left origin, no y flip) with a `(-1, -1)` leave before `(x, y)` matches exact rows.
- `ghostty_surface_mouse_pos(surface, x, y, GHOSTTY_MODS_SUPER)` invokes `GHOSTTY_ACTION_MOUSE_OVER_LINK` **synchronously** during the call for OSC 8 links, plain URLs (including wrapped multi-row URLs), bare absolute paths (`/tmp/abs.txt`), and bare relative paths (`swift/Foo.swift:42`). `GHOSTTY_MODS_CTRL` and `GHOSTTY_MODS_NONE` both return `nil`.
- Under mouse reporting (`\e[?1002h\e[?1006h`), `ghostty_surface_mouse_captured(surface)` is `true`; adding `GHOSTTY_MODS_SHIFT` returns both OSC 8 and plain URL targets while `onWrite` receives **0 bytes**.
- **Not covered by that probe: any-motion tracking (`\e[?1003h`).** Mode 1002 drops a move with no button held, so 0 bytes there says nothing about 1003. Ghostty's `Surface.cursorPosCallback` (read at upstream `0149fd7`, not the `a60e9e2` pin) exempts Shift from mouse reporting only while a button is held, "so that movement reports are not affected": a buttonless `mouse_pos` inside the viewport reaches `mouseReport(null, .motion, …)`, and `.any` sends it. The `(-1, -1)` leaves stay silent (outside the viewport, no button). `io_write_cb` also reaches `onWrite` through `DispatchQueue.main.async`, so reading `written.isEmpty` right after the call proves nothing.

## Noun inventory

| Noun | Disposition | Role / reason |
| --- | --- | --- |
| `TerminalHyperlink` (`LoopflowMac` → `Loopflow`) | **survives** (moved, `public`) | Sole parser classifying raw Ghostty targets (`.defaultApp`, `.work`, `.file`, `.externalScheme`, `.refused`) plus the shared external-scheme refusal sentence. |
| `TerminalHyperlink.File` (`Loopflow` + Mac ext) | **survives** (split across `Loopflow` / `LoopflowMac`) | Value payload `(path, host, lines)` in `Loopflow`; Mac-only `isLocal(hostName:)`, `OpenError`, and `openableURL()` remain in `LoopflowMac`. |
| `HyperlinkDestination` (`LoopflowMobile`, new) | **survives** | Pure mobile routing enum mapping `(TerminalHyperlink, checkout: String?)` to `.file(path:line:)`, `.work(URL)`, `.leave(URL)`, or `.refuse(String)`; testable on macOS without Simulator. |
| `shown` payload on `.leave` | **collapsed** → computed `HyperlinkDestination.shown(_ url:)` | The name the Notice shows is derived from the URL it opens; as a stored payload the two could disagree. |
| `SessionChatContainerView.relativePath` (`LoopflowiOS`) | **collapsed** → `HyperlinkDestination.relativePath(_:checkout:)` | Single checkout-confinement path resolver shared by Chat references and terminal links; no second copy. |
| `GhosttySurfaceView.linkTarget(at:)` (`LoopflowiOS`, new) | **survives** | Synchronous Ghostty hover probe (`mouse_pos` + `GHOSTTY_ACTION_MOUSE_OVER_LINK` slot); returns the raw link string at a UIKit point without clicking. |
| `GHOSTTY_ACTION_OPEN_URL` handler on iOS (brief) | **deleted** (deliberately omitted) | Touch asks Ghostty what is under the finger instead of sending clicks; leaving `OPEN_URL` unhandled guarantees nothing leaves the app outside `HyperlinkDestination`. |
| `SessionTerminalController.tapped(_:)` + `onLink` (`LoopflowiOS`) | **survives** | Gesture target probing `tap.location(in: terminal)` (then ±1 row); dispatches hits to `onLink` and misses to `focusTerminal()`. |
| `SessionTerminalController.focusTerminal` as `@objc` gesture target | **collapsed** → plain method | Called by `tapped(_:)` on link miss and directly by existing focus tests. |
| `TerminalLink` / `MobileTerminal.link` (`LoopflowMobile`) | **survives** (unchanged) | Names the phone's byte stream to a terminal, not a hyperlink; new link callbacks use `onLink` / `openLink` to stay distinct. |
| `Notice` / `NoticeView` / `MobileSheetStack` | **survives** (reused unchanged) | Existing floating notice pill and file sheet; zero new UI chrome types. |

## Source of truth & affected surfaces

- **Canonical parser:** `swift/Loopflow/Models/TerminalHyperlink.swift` (`Foundation` only, multiplatform-clean).
  - Adds `public static func externalSchemeMessage(for url: URL) -> String` returning `"Terminal links cannot start apps. Open it yourself: \(url.absoluteString)"`. `refusal` stays unchanged (returns `nil` for `.externalScheme` so Mac hover behavior is unaffected).
- **Mac consumer:**
  - `swift/LoopflowMac/Services/Ghostty/TerminalHyperlink.swift` keeps only `extension TerminalHyperlink.File` (`isLocal`, `OpenError`, `openableURL()`).
  - `swift/LoopflowMac/Work/WorkSessionDeckView.swift` (`WorkStore.openTerminalLink`) reads `TerminalHyperlink.externalSchemeMessage(for: url)` instead of duplicating the literal string.
  - `swift/LoopflowMac/Services/Ghostty/GhosttyManager.swift`, `GhosttyTerminalView.swift`, and `WorkShellDock.swift` continue consuming `TerminalHyperlink` via `import Loopflow` unchanged.
- **Mobile router:** `swift/LoopflowMobile/HyperlinkDestination.swift` (`Foundation` + `Loopflow` only).
  ```swift
  /// Where the phone takes a terminal link. Files are on the Task's Machine.
  public enum HyperlinkDestination: Equatable, Sendable {
      case file(path: String, line: Int?)   // checkout-relative
      case work(URL)
      case leave(URL)
      case refuse(String)

      public init(_ link: TerminalHyperlink, checkout: String?)
      public static func relativePath(_ path: String, checkout: String?) -> String?
      /// What the Notice names before leaving: ASCII host[:port] + non-root path, or the mailto path.
      public static func shown(_ url: URL) -> String
  }
  ```
  - `shown(_:)` formatting:
    - Uses `URLComponents(url: url, resolvingAgainstBaseURL: false)`.
    - For `http`/`https`: `encodedHost` (punycodes IDN lookalikes) + `port.map { ":\($0)" } ?? ""` + (`path == "/"` ? `""` : `path`).
    - For `mailto`: `path` (e.g. `team@example.com`, since `encodedHost` is `nil`).
    - Fallback if empty: `url.absoluteString`.
  - `.file(file)`: ignores `file.host` (files on iPhone always refer to the Task's checkout on the Task's Machine). Maps `file.path` via `Self.relativePath(file.path, checkout: checkout)`:
    - Match → `.file(path: relative, line: file.lines?.lowerBound)`.
    - Miss or `checkout == nil` → `.refuse("This file reference is outside the Workspace.")`.
  - `.work(url)` → `.work(url)`.
  - `.externalScheme(url)` → `.refuse(TerminalHyperlink.externalSchemeMessage(for: url))`.
  - `.refused(reason)` → `.refuse(reason)`.
- **iOS consumers:**
  - `swift/LoopflowiOS/GhosttySurface.swift`:
    - `GhosttyRuntime.configuration`: adds `link-previews = true` and `mouse-shift-capture = never`.
    - `GhosttyRuntime.makeApp` `action_cb`: handles `GHOSTTY_ACTION_MOUSE_OVER_LINK` into a transient `String?` slot on `GhosttySurfaceView`, with Mac's `copyLinkTarget` rule: zero length is Ghostty clearing the hover (`nil`, a miss); invalid UTF-8 is `""` (a refused link).
    - `GhosttySurfaceView.linkTarget(at point: CGPoint) -> String?`: returns `nil` without touching the mouse when `ghostty_surface_mode(surface, 1003, false)` (the program would receive the move); otherwise sets/clears slot, builds `mods = GHOSTTY_MODS_SUPER` (`| GHOSTTY_MODS_SHIFT` when `ghostty_surface_mouse_captured(surface)`), calls `mouse_pos(-1, -1, mods)`, `mouse_pos(point.x, point.y, mods)`, reads slot, then calls `mouse_pos(-1, -1, GHOSTTY_MODS_NONE)` so no hover underline lingers.
  - `swift/LoopflowiOS/SessionTerminal.swift`:
    - `SessionTerminal` takes `let openLink: (TerminalHyperlink) -> Void` and sets `controller.onLink = openLink` in both `makeUIViewController` and `updateUIViewController`.
    - `SessionTerminalController`: replaces `#selector(focusTerminal)` on `scroller`'s `UITapGestureRecognizer` with `#selector(tapped(_:))`.
    - `tapped(_ tap: UITapGestureRecognizer)`: guards `!fingerScrolling`; computes `point = tap.location(in: terminal)` (**in `terminal`'s stationary viewport, never `scroller`'s offset-shifted bounds**). Probes `[point.y, point.y - row, point.y + row]` (clamped/filtered to `0..<terminal.bounds.height`, skipping ±row when `row <= 0`). On first non-nil target, calls `onLink?(TerminalHyperlink(target: target))` and returns without focusing. On miss, calls `focusTerminal()`.
  - `swift/LoopflowiOS/TerminalView.swift`: takes `let openLink: (TerminalHyperlink) -> Void` and passes it to `SessionTerminal`.
  - `swift/LoopflowiOS/TaskWorkspaceView.swift`:
    - Adds `@Environment(\.openURL) private var openURL`.
    - Passes `openLink: openTerminalLink` to both `TerminalView` call sites (Session terminal in `chatPanel` and Task shell in `companion`).
    - `openTerminalLink(_ link: TerminalHyperlink)` switches on `HyperlinkDestination(link, checkout: workspace?.worktree)`:
      - `.file(let path, let line)` → `sheet.present(line == nil ? .fileReference(path: path) : .file(path: path, line: line))` (note: `MobileDeckView`'s existing `.onChange(of: sheet.top != nil)` closes the raw terminal when the sheet presents, cleanly releasing grid takeover).
      - `.work(let url)` → `openDeepLink(url)`.
      - `.leave(let url)` → `feed.notices.post(Notice(HyperlinkDestination.shown(url), key: "terminal-link", action: .init("Open link") { openURL(url) }))`.
      - `.refuse(let reason)` → `feed.notices.post(Notice(reason, key: "terminal-link"))`.
  - `swift/LoopflowiOS/SessionChatContainerView.swift`: calls `HyperlinkDestination.relativePath(path, checkout: checkout)` and deletes its local `relativePath`.
- **Absent / error states:**
  - Surface not yet created or already closed → `linkTarget(at:)` returns `nil` (falls through to `focusTerminal()`).
  - Non-UTF-8 link bytes from Ghostty → mapped to `""` → `TerminalHyperlink` refuses `"Invalid terminal link."` (never silently ignored as miss).
  - Task has no checkout (`workspace?.worktree == nil`) → file links refuse `"This file reference is outside the Workspace."`; web/Work links still work.
  - File missing on Machine after sheet opens → `TaskFileView` renders its existing `StateView(file.state.title)` or `"Couldn’t load"` with **Try again**.
  - `loopflow://` target unreadable/missing → `MobileDeckView.openDeepLink` posts its existing `"work-link"` `Notice`.

## Visual Intent

- **Chrome budget.** Zero chrome added to the terminal, header, or reply bar. The existing `NoticeView` overlay on `MobileDeckView` (below the Work header, clear of the reply field and `DeckTabBar`) is the sole new surface during link interaction. Check horizontal edge clearance on long URLs in Simulator captures; add `.padding(.horizontal, Spacing.md)` to `MobileDeckView`'s `NoticeView` overlay if the pill touches the viewport edge.
- **Hierarchy.** The terminal still dominates in a one-second squint. The floating `NoticePill` keeps `Typography.text` with single-line tail truncation (`notice.text`) and `.layoutPriority(1)` on the `.quiet` **Open link** button so the host prefix and action stay legible together.
- **Surfaces and themes.** Reuses `NoticeView` / `NoticePill` and `MobileSheetStack` (`TaskFileView`) verbatim with zero new colors, fonts, or custom controls. Terminal links keep Ghostty's own styling; `DesignRatchetTests` counts stay unchanged.
- **Visual verification.** Add a Simulator capture test (in `SessionTerminalTests` or `SessionChatTests`) rendering a phone terminal with the **Open link** `Notice` posted for a long PR URL and the opened `TaskFileView` sheet at a highlighted line across `Loopflow Dark`, `Loopflow Light`, and `Terracotta`; inspect every exported PNG directly before publishing.

## Boundaries & security

- **Untrusted input:** Terminal bytes from agents or shells are untrusted.
  - **No input injection:** `linkTarget(at:)` never calls `ghostty_surface_mouse_button` and `GHOSTTY_ACTION_OPEN_URL` is unhandled on iOS. Under button-tracking TUIs (modes 1000/1002), `SUPER | SHIFT` with `mouse-shift-capture = never` emits 0 bytes to `onWrite`; under any-motion tracking (1003) the probe does not run.
  - **No silent app launch / phishing:** `TerminalHyperlink` rejects control/bidi/line-separator characters (raw and decoded), backslashes, and credentials in web URLs. External app schemes are always refused. `http`/`https`/`mailto` always require a second tap on **Open link** after displaying punycoded `encodedHost` + port + path, and the `Notice` action captures the parsed `URL` by value so scrolling terminal output cannot swap the link between taps.
  - **Checkout confinement:** File links never access local iPhone storage and never escape `workspace?.worktree` (`relativePath` rejects `..`, `~/`, and paths outside the checkout prefix).
- **Security review:** Untrusted terminal output feeds `openURL` and remote file reads; run `lf security-review` on the branch diff before shipping.
- **Latency / scale:** `linkTarget(at:)` runs synchronously in at most 3 `mouse_pos` probes per tap (microseconds, main thread, zero I/O).

## What goes

- `SessionChatContainerView.relativePath(_:checkout:)` — deleted; Chat calls `HyperlinkDestination.relativePath(_:checkout:)`.
- Parser half of `swift/LoopflowMac/Services/Ghostty/TerminalHyperlink.swift` — moved to `swift/Loopflow/Models/TerminalHyperlink.swift` with no Mac typealias or re-export.
- `@objc` attribute on `SessionTerminalController.focusTerminal()` — replaced by `@objc func tapped(_:)`.
- `File.openableURL()` and `TerminalHyperlinkTests` stay on macOS unchanged.

### Exclusions (follow-ups, not in this PR)

- **Relative paths and `path:line` suffixes in `TerminalHyperlink`.** Our probe confirmed Ghostty at `a60e9e2-lf8` reports bare `swift/Foo.swift:42` as a plain link; `TerminalHyperlink` currently refuses relative targets (and treats `AGENTS.md:12` as an external scheme) on both Desktop and Mobile. Changing shared parser rules belongs in its own cross-platform Task.
- **iPad pointer / ⌘-click** (would introduce `GHOSTTY_ACTION_OPEN_URL` on iOS).
- **Copy link action** (`Notice` supports one action).
- **VoiceOver link rotor / custom actions** (the terminal is currently one accessibility element).

## Passes

1. **Ghostty iOS link probe + Simulator unit tests** (`GhosttySurface.swift`, `SessionTerminalTests.swift`)
   - Add `link-previews = true` and `mouse-shift-capture = never` to `GhosttyRuntime.configuration`.
   - Handle `GHOSTTY_ACTION_MOUSE_OVER_LINK` in `GhosttyRuntime.makeApp` and add `GhosttySurfaceView.linkTarget(at:)`.
   - Test on real Simulator surface: OSC 8 link, plain URL, wrapped URL, empty row (`nil`), mouse capture (`\e[?1002h\e[?1006h`) returning the target, any-motion (`\e[?1003h\e[?1006h`) returning `nil`, and scrolled viewport hit accuracy.
   - Every "sends nothing" assertion uses a positive control: after the probe, `press` one key, `wait` for its bytes, and assert `written` is exactly that key's bytes. Run the 1003 case once with the mode guard removed to see the move report arrive; if nothing arrives at the `a60e9e2` pin, delete the guard and its row in the outcome table.
2. **Move `TerminalHyperlink` to `Loopflow` + add `HyperlinkDestination` with tests** (`swift/Loopflow/Models/TerminalHyperlink.swift`, `swift/LoopflowMac/Services/Ghostty/TerminalHyperlink.swift`, `swift/LoopflowMac/Work/WorkSessionDeckView.swift`, `swift/LoopflowMobile/HyperlinkDestination.swift`, `swift/LoopflowiOS/SessionChatContainerView.swift`, `swift/LoopflowTests/HyperlinkDestinationTests.swift`)
   - Move parser to `Loopflow` (`public`), add `externalSchemeMessage(for:)`, keep Mac `File` extension in `LoopflowMac`.
   - Implement `HyperlinkDestination` + `relativePath(_:checkout:)` in `LoopflowMobile`; switch Chat to call it and delete `SessionChatContainerView.relativePath`.
   - Verify `swift test --package-path swift --filter "TerminalHyperlinkTests|HyperlinkDestinationTests"` and `scripts/check_swift_multiplatform_boundaries.py`.
3. **Wire touch tap & workspace routing + Simulator tap tests** (`SessionTerminal.swift`, `TerminalView.swift`, `TaskWorkspaceView.swift`, `MobileDeckView.swift` if notice padding needed, `SessionTerminalTests.swift`)
   - Replace `focusTerminal` gesture selector with `tapped(_:)` using `tap.location(in: terminal)` and ±1 row slop; pass `openLink` through `SessionTerminal` and `TerminalView` to both `TaskWorkspaceView` terminals (`chatPanel` and `.shell`).
   - Implement `TaskWorkspaceView.openTerminalLink(_:)`.
   - Test in `SessionTerminalTests`: tap on link invokes `onLink` and does not focus terminal with hardware keyboard connected; tap on non-link focuses terminal; tap while scrolled hits the scrolled row; `TaskWorkspaceView` routing posts `Notice` / presents file sheet.
4. **Visual verification across themes**
   - Capture Simulator screenshots of the terminal with a long URL **Open link** `Notice` and the opened file sheet at a highlighted line in `Loopflow Dark`, `Loopflow Light`, and `Terracotta`; inspect all PNGs directly and verify `NoticePill` inset/truncation and `DesignRatchetTests`.

## Deferred findings

For `ship-review`; none blocks this PR.

- **A side-effect-free link query would delete the hover probe.** `linkTarget(at:)` asks by moving a pretend mouse: Super to arm link detection, Shift to slip past capture, two leaves, a slot filled by a callback, and a mode 1003 exception. A `ghostty_surface_link_at(x, y)` patch in `swift/GhosttyKitPatches` would return the target with no mouse state and make links tappable in any-motion TUIs. Separate outcome: one patch plus a republished xcframework (`lf9`).
- **Chat opens agent-written links on one tap, any scheme.** `SessionChatView`'s `OpenURLAction` hands every URL that is not `loopflow:` or `loopflow-ref:` to `openURL`, including `[text](url)` with a hidden target and app schemes the terminal refuses. One Task screen then has two leave-the-app rules. Routing Chat's URLs through `TerminalHyperlink` + `HyperlinkDestination` would make it one; separate outcome, it changes Chat on Desktop too.
- **Chat drops the line of a file reference** (`case .file(let path, _)` in `SessionChatContainerView.openReference`); the terminal keeps it. Small follow-up once `fileReference` can carry a line.
- **`relativePath` lives on the link router but Chat calls it.** Its domain owner is the checkout (`Workspace.worktree`). Left on `HyperlinkDestination` because both callers hold a `String?` checkout; move it if a third caller appears.
- Note: `file://other-host/<checkout path>` opens the Task's file because the phone ignores `File.host`. The phone has no hostname for the Task's Machine to compare with.

## Docs edited

- `docs/surfaces.md` (under **Loopflow Mobile**: added **Tap links in a terminal** and noted in **Use the raw terminal** that opening a file sheet closes the terminal link; remember to remove the DEC mode 1003 exception if pass 1 deletes that guard).
