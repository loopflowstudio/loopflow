# Plan: Split `TerminalHyperlink.defaultApp` into `.web` and `.mail`

## Outcome & demo

`TerminalHyperlink` represents web links (`.web(URL)`) and mail links (`.mail(URL)`) as distinct cases instead of merging them under `.defaultApp(URL)`. Consumers no longer re-derive the distinction via a host check in `TerminalHyperlink.webURL` or a `mailto` scheme check in `MobileLinks.destination`. Runtime behavior on Desktop and iPhone is unchanged.

**Headless acceptance check:**
```bash
scripts/test_desktop.sh --filter "TerminalHyperlinkTests|SessionLinksTests|SessionChatViewTests|WorkReviewTests" && \
  uv run python scripts/check_swift_multiplatform_boundaries.py
```
Plus compile-checking `TerminalFeedbackTests` (included in `scripts/test_desktop.sh`'s `swift build --build-tests`) and verifying `rg -n "\.defaultApp\(" swift/` returns zero matches.

## Noun inventory

| Noun | Disposition | Reason / target |
|---|---|---|
| `TerminalHyperlink.defaultApp(URL)` | `deleted` | Merged two schemes that callers immediately had to pull back apart. |
| `TerminalHyperlink.web(URL)` | `survives` | Carries a validated `http`/`https` URL (non-empty host, no embedded credentials). |
| `TerminalHyperlink.mail(URL)` | `survives` | Carries a validated `mailto` URL (no host, non-empty recipient path). |
| `TerminalHyperlink.webURL` | `survives` (simplified) | Trivial case projection (`if case .web(let url) = self { return url }; return nil`), parallel to `TerminalHyperlink.refusal`. Its host check (`url.host`, `!host.isEmpty`) and workaround doc comment are deleted. Passed over: deleting `webURL` entirely, which would replace single-line optional bindings across four view/presentation call sites (`ChatToolPresentation`, `LandedDetail`, `WorkDetailView`, `TaskWorkspaceView`) with `if case .web` branches. |
| `MobileLinks.destination(_:)` | `collapsed` | Replaced by `MobileLinks.webDestination(_:)` (host/port/path formatting with ASCII punycode host) for `.web`, and direct `URLComponents(url: url, resolvingAgainstBaseURL: false)?.path ?? url.absoluteString` for `.mail`, with a shared private `confirmLeave(_:named:)` helper posting the `"Open link"` notice. Deletes the `parts.scheme?.lowercased() == "mailto"` check. |

Migration-only pieces: none. No storage, wire DTO, or serialized format stores `TerminalHyperlink` cases.

## Source of truth & affected surfaces

- **Canonical type:** `TerminalHyperlink` in `swift/Loopflow/Models/TerminalHyperlink.swift` (`urlLink(_:)` constructs `.web(url)` for `http`/`https` and `.mail(url)` for `mailto`).
- **Consumers updated:**
  - `swift/Loopflow/Models/TerminalHyperlink.swift` — split enum case; emit `.web(url)` and `.mail(url)` in `urlLink(_:)`; simplify `webURL` to match `.web` only (no host check). `init(pullRequest:beside:)` keeps reading `.webURL` and needs no edit.
  - `swift/LoopflowMobile/SessionLinks.swift` — handle `.web(let url)` and `.mail(let url)` separately in `MobileLinks.open(_:)` via a shared `confirmLeave(_:named:)` notice helper; replace `destination(_:)` with `webDestination(_:)` (dropping the `mailto` scheme check).
  - `swift/LoopflowMac/Work/WorkWindow.swift` — match `case (.web(let url), _), (.mail(let url), _):` in `openLink(_:files:)`, preserving `NSWorkspace.shared.open(url)` and the `"No app could open the link."` refusal notice.
- **Consumers unchanged (keep using `.webURL`):**
  - `swift/Loopflow/Views/Chat/ChatToolPresentation.swift` (`reference(trackerPrefixes:)`)
  - `swift/Loopflow/Views/LandedDetail.swift` (`header`)
  - `swift/LoopflowMac/Work/WorkDetailView.swift` (Workspace PR link)
  - `swift/LoopflowiOS/TaskWorkspaceView.swift` (`Open PR #N` menu item)
- **Sibling surfaces checked:** `swift/LoopflowiOS/` has no direct switches on `TerminalHyperlink` (all iOS terminal, Chat, Review, Landed, and Ready links route through `MobileLinks` or `.webURL`). `docs/surfaces.md` already describes `https://…`, `http://…`, and `mailto:…` behavior accurately with no reference to `.defaultApp`.
- **Absent / error states:** Unchanged. Invalid web URLs return `.refused("Invalid web link.")`, invalid mail URLs return `.refused("Invalid mail link.")`, invalid PR references return `.refused("No pull request link is available for #\(number).")`, and `webURL` returns `nil` for `.mail` and all other non-`.web` cases.

## Boundaries & security

- No change to validation rules, trust boundaries, auth, secrets, or outbound data.
- `http`/`https` links still reject embedded credentials and empty hosts; `mailto` links still reject hosts and empty paths; iOS still keeps internationalized hosts in ASCII (`encodedHost`) and requires explicit `"Open link"` confirmation before leaving the app (except direct Chat `#42` GitHub PR links).
- `lf security-review` is not needed.

## What goes

- `TerminalHyperlink.defaultApp(URL)` enum case in `swift/Loopflow/Models/TerminalHyperlink.swift`.
- The `url.host` / `!host.isEmpty` check and workaround doc comment in `TerminalHyperlink.webURL`.
- The `parts.scheme?.lowercased() == "mailto"` check and combined `MobileLinks.destination(_:)` in `swift/LoopflowMobile/SessionLinks.swift`.
- `.defaultApp(...)` expectations in tests, replaced in place with `.web(...)` / `.mail(...)`:
  - `swift/LoopflowTests/TerminalHyperlinkTests.swift`
  - `swift/LoopflowTests/TerminalFeedbackTests.swift`
  - `swift/LoopflowTests/SessionChatViewTests.swift`
  - `swift/LoopflowTests/WorkReviewTests.swift`
- **Exclusions:** No UI layout or styling changes (`## Visual Intent` not applicable). No changes to `docs/surfaces.md` or iOS view code.

## Passes

### Pass 1: Split `.defaultApp` into `.web` and `.mail`, delete both checks, and update tests

1. Update `swift/Loopflow/Models/TerminalHyperlink.swift`:
   - Replace `case defaultApp(URL)` with `case web(URL)` and `case mail(URL)`.
   - Return `.web(url)` for `http`/`https` and `.mail(url)` for `mailto` in `urlLink(_:)`.
   - Simplify `webURL` to `if case .web(let url) = self { return url }; return nil` and remove its stale comment.
2. Update `swift/LoopflowMobile/SessionLinks.swift`:
   - Replace `case .defaultApp(let url):` with `.web(let url)` and `.mail(let url)` calling a shared `confirmLeave(_:named:)` helper.
   - Replace `destination(_:)` with `webDestination(_:)` (removing the `mailto` scheme check) and format `.mail` directly via `URLComponents(url: url, resolvingAgainstBaseURL: false)?.path ?? url.absoluteString`.
3. Update `swift/LoopflowMac/Work/WorkWindow.swift`:
   - Match `case (.web(let url), _), (.mail(let url), _):` in `openLink(_:files:)`.
4. Update `.defaultApp(` expectations in `TerminalHyperlinkTests.swift`, `TerminalFeedbackTests.swift`, `SessionChatViewTests.swift`, and `WorkReviewTests.swift` to `.web(` / `.mail(`.
   - Rename `mailOpensInTheDefaultAppButHasNoWebURL` in `TerminalHyperlinkTests.swift` (for example `mailLinksAreNotWebLinks`) and expect `.mail(url)`; the "default app" noun leaves test names with the case.
5. Run the headless acceptance check (`scripts/test_desktop.sh --filter "TerminalHyperlinkTests|SessionLinksTests|SessionChatViewTests|WorkReviewTests"` and `uv run python scripts/check_swift_multiplatform_boundaries.py`), and verify `rg -n "\.defaultApp\(" swift/` is empty.

## Deferred findings

Plan review (concept-review, before code): the split matches the domain and no finding blocks it. For `ship-review`:

- **Note, separate outcome (small):** the iPhone "Open link" Notice names a mail link by its recipient path only, so `mailto:team@example.com?cc=…&body=…` shows `team@example.com` and hides the rest. Existing behavior, pinned by `SessionLinksTests.confirmationNamesTheDestinationAndKeepsTheFullURL`; the mail app still shows the draft before anything sends. After the split this is a one-line change in the `.mail` arm if it is ever wanted.
- **Note, no action:** `.web(URL)` and `.mail(URL)` are public cases, so a caller can build one around an unvalidated URL (tests do). `webDestination` keeps its `absoluteString` fallback for that reason. Making the payload a validated type would be more machinery than six readers justify.
- **Passed over:** formatting the mail destination with `url.path(percentEncoded: false)` instead of `URLComponents`. It returns the same text on macOS 26, but the package also targets iOS 18 and no test runs there; `URLComponents.path` is the behavior already shipped.
