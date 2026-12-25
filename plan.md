# LOO-1131 — Tap terminal links in iPhone Sessions

Indivisible change, one PR, on the `mobile` flow. About 250 lines with tests.

## What to build

Tap a link in a phone terminal (a Session or the Task's shell) and it goes to
the right place:

| Link | What the tap does |
| --- | --- |
| A file inside the Task's checkout | Opens the file sheet at the line, at once |
| `loopflow://…` | Opens that Work in the app, at once |
| `http`, `https`, `mailto` | Notice reads the destination (`github.com/loopflowstudio/loopflow/pull/2252`) with **Open link**; that button leaves the app |
| A file outside the checkout | Notice: `This file reference is outside the Workspace.` |
| Another app's scheme, malformed target | Notice with the Mac's refusal sentence |

Inside the app a tap goes straight there, because a sheet swipes away. Leaving
the app takes a second tap: terminal rows are about 17 pt tall, an OSC 8 link
hides its target behind its text, and at 46 columns a URL is rarely readable
whole. The Notice is the phone's ⌘-hover — it says where the link goes before
anything opens — and it is the existing one-line, one-action, six-second
control, so the terminal gains no chrome.

A tap that hits no link does what it does today (focuses the terminal when a
hardware keyboard is connected). Nothing a tap does reaches the Session's
program.

## Demo

Open a Task's Session on the phone after its agent published a PR. Tap the PR
URL: the Notice reads `github.com/…/pull/N`; **Open link** opens GitHub. In the
Task's shell run `printf '\e]8;;file://%s/AGENTS.md#L12\e\\guide\e]8;;\e\\\n' "$PWD"`
and tap `guide`: the file sheet opens at line 12.

## Observations

- Touch has no ⌘, so Ghostty never sees a link click and never sends
  `GHOSTTY_ACTION_OPEN_URL`. Nothing on the phone sends Ghostty pointer events
  at all: a `UIScrollView` over the surface carries the finger.
- `ghostty_surface_mouse_pos(surface, x, y, SUPER)` makes Ghostty answer
  `GHOSTTY_ACTION_MOUSE_OVER_LINK` with the target **synchronously**, for OSC 8
  and for plain URLs. Desktop's ⌘-hover relies on this
  (`GhosttyTerminalView.refreshLinkHover`; `TerminalFeedbackTests` asserts the
  target on the line after the call). Under a mouse-reporting TUI Ghostty
  answers only when Shift is also set; Desktop adds it (`pointerMods`) and sets
  `mouse-shift-capture = never` so the program never sees it.
- The phone already has every destination: `sheet.present(.file(path:line:))`,
  `openDeepLink`, `openURL`, `feed.notices`, and
  `SessionChatContainerView.relativePath(_:checkout:)`, which Chat references
  use to turn a Machine path into a checkout path.
- `TerminalHyperlink` (LoopflowMac) is a pure parser plus a Mac-only
  `File.openableURL()` (Finder, executable and launcher checks).
- `MobileTerminal.link` / `TerminalLink` in LoopflowMobile mean the phone's
  connection to a terminal, not a hyperlink.

## Mechanism

**Ask, don't click.** A tap asks Ghostty what is under the finger with the
pointer-position call and reads the answer; it never sends a button event. So
the string shown in the Notice is the string that opens — output scrolling
under the finger between the two taps cannot swap the link — and
`GHOSTTY_ACTION_OPEN_URL` stays unreachable on the phone. It is deliberately
not handled; pointer ⌘-click on iPad (follow-up) is what would introduce it.

### Data structures

`swift/Loopflow/Models/TerminalHyperlink.swift` — the enum and parser moved
unchanged and made `public` (`File` gets a public init). One addition: the
external-scheme sentence becomes a member so both apps read one copy.

`swift/LoopflowMac/Services/Ghostty/TerminalHyperlink.swift` keeps only the
Mac extension: `File.isLocal`, `OpenError`, `openableURL()`.

`swift/LoopflowMobile/HyperlinkDestination.swift`:

```swift
/// Where the phone takes a terminal link. Files are on the Task's Machine.
public enum HyperlinkDestination: Equatable {
    case file(path: String, line: Int?)   // checkout-relative
    case work(URL)
    case leave(URL, shown: String)        // shown: ASCII host + path, no scheme
    case refuse(String)

    public init(_ link: TerminalHyperlink, checkout: String?)
    public static func relativePath(_ path: String, checkout: String?) -> String?
}
```

`relativePath` moves here from `SessionChatContainerView`; Chat calls it here.
`shown` uses `URLComponents.encodedHost`, so a lookalike host reads as
punycode. A `file://host/…` link ignores `host`: the only file the phone can
open is one under the Task's checkout on the Task's Machine.

### Key functions

```swift
// GhosttySurfaceView
/// The link Ghostty finds at a point in this view, without clicking.
func linkTarget(at point: CGPoint) -> String?
```

Sets a slot, calls `mouse_pos(-1,-1)` then `mouse_pos(x, y, SUPER)` (plus
`SHIFT` when `ghostty_surface_mouse_captured`), reads the slot that
`action_cb`'s new `GHOSTTY_ACTION_MOUSE_OVER_LINK` case filled, then
`mouse_pos(-1,-1, NONE)` so no hover underline lingers. UIKit's origin is
already top-left; no y flip.

```swift
// SessionTerminalController
var onLink: ((TerminalHyperlink) -> Void)?
@objc func tapped(_ tap: UITapGestureRecognizer)   // replaces focusTerminal as the target
```

`tapped` probes the touch point, then one row above and one below (a finger
is wider than a row; an exact hit always wins). A hit calls `onLink` and does
not focus; a miss calls `focusTerminal()`.

`SessionTerminal` and `TerminalView` pass `openLink` through.
`TaskWorkspaceView.openTerminalLink(_:)` switches on `HyperlinkDestination`:
`.file` → `sheet.present(.file(path:line:))`; `.work` → `openDeepLink`;
`.leave` → `Notice(shown, key: "terminal-link", action: .init("Open link") { openURL(url) })`;
`.refuse` → `Notice(reason, key: "terminal-link")`.

`GhosttyRuntime.configuration` gains `link-previews = true` (the probe depends
on it) and `mouse-shift-capture = never`.

## Constraints

- A probe writes nothing to `onWrite`, in or out of mouse reporting.
- A link never opens an app, a file on the phone, or anything outside the
  Task's checkout; `http(s)` and `mailto` leave only through **Open link**.
- No new control, no selection, no hover state kept in Swift.

## Visual Intent

- **Chrome budget.** Zero added. The existing `NoticeView` over the deck is
  the only surface; nothing folds or moves.
- **Hierarchy.** The terminal still dominates. The Notice floats below the
  Work header as today; its text tail-truncates so the host stays readable.
- **Surfaces and themes.** `NoticeView` / `NoticePill`, `MobileSheetStack`
  file sheet. No colour of its own; links keep the terminal's own styling.
- **Visual verification.** Simulator captures of a terminal with the
  **Open link** Notice and of the file sheet opened from a link, inspected in
  Loopflow Dark, Loopflow Light and Terracotta.

## Verify

```sh
uv run python scripts/test_ios.py -only-testing:LoopflowiOSTests/SessionTerminalTests
swift test --package-path swift --filter "TerminalHyperlinkTests|HyperlinkDestinationTests"
```

- `SessionTerminalTests` (real surface, Simulator): an OSC 8 link and a plain
  URL each return their target from `linkTarget(at:)`; an empty row returns
  nil; with `\e[?1002h\e[?1006h` set the target still returns and `written`
  stays empty; a tap on a link calls `onLink` and leaves the terminal
  unfocused with a hardware keyboard connected; a tap elsewhere focuses it.
- `HyperlinkDestinationTests` (macOS): checkout file with a line range, file
  outside the checkout, `loopflow://`, web link's `shown`, punycode host,
  external scheme, refusal.
- `TerminalHyperlinkTests` pass untouched apart from the import.

## Slices, riskiest first

1. `linkTarget(at:)` and its Simulator test. Everything rests on Ghostty's
   iOS slice answering the probe as the macOS one does; if it does not, stop
   and re-plan before touching anything else.
2. Move the parser to `Loopflow`; Mac keeps the opening extension.
3. `HyperlinkDestination` with tests; Chat adopts the moved `relativePath`.
4. Tap wiring through `SessionTerminal`, `TerminalView`, `TaskWorkspaceView`.
5. Simulator captures against Visual Intent.

## Delete — do not maintain

- `SessionChatContainerView.relativePath` (moves; no second copy).
- The parser half of the Mac `TerminalHyperlink.swift` (moves; no typealias
  or re-export left behind).
- `focusTerminal` as a gesture target; it stays a plain method the tap calls.

`File.openableURL()` and its tests must survive on the Mac unchanged.

## Follow-ups (not in this PR)

- Relative paths and a `path:line` suffix in the shared parser. Agents print
  `swift/Foo.swift:42` far more than `file://` links; today the parser refuses
  a relative target and keeps `:42` in the path on both apps. Measure what
  Ghostty at this pin reports for such text first.
- iPad pointer and ⌘-click, which brings `GHOSTTY_ACTION_OPEN_URL`.
- Copy link (the Notice holds one action).
- VoiceOver: the terminal is one element, so links need a rotor or custom
  actions.
