# One `until` for iOS tests, and no mount pause

Task `ceae35` · follow-up to `fd1603` (PR #2461) · Wave: `flow` · test harness only, one PR.

## Outcome & demo

`swift/LoopflowiOSTests/` has one throwing `XCTestCase.until(for:_:)` helper (10 s default, caller-line `XCTFail` + `throw UntilTimeout`), `SimulatorCapture.withWindow` drops its 250 ms mount sleep and upfront view walk, keyboard chrome is suppressed at focus time via text-editing notifications, and `interact` closures wait explicitly for the views and state they touch.

**First end-to-end demo check** (headless, after Pass 1, against a booted disposable Simulator):

```sh
SIM=$(uv run python scripts/test_ios.py --action prepare-simulator)
uv run python scripts/test_ios.py --action build-for-testing
uv run python scripts/test_ios.py --action test-without-building --simulator "$SIM" \
  -test-iterations 5 -run-tests-until-failure \
  -only-testing:LoopflowiOSTests/MachineThemeTests \
  -only-testing:LoopflowiOSTests/SessionChatTests/testReviewLinkDownHidesBannerAndRestoresPeerAway \
  -only-testing:LoopflowiOSTests/SessionChatTests/testWorkScopesAcrossThemes \
  -only-testing:LoopflowiOSTests/SessionChatTests/testModelFilterTakesKeyboardFocus
xcrun simctl shutdown "$SIM" && xcrun simctl delete "$SIM"
```

Expected: 5/5 iterations pass with zero failures and no 250 ms mount sleep in `SimulatorCapture.swift`.

## Probe facts (HEAD `33faabda3e`, iOS 26.2 Simulator)

Ran two targeted Simulator probes on `33faabda3e` before finalizing the plan:

1. **Keyboard at focus produces byte-identical screenshots (`0 of 14 differ`).** Removing `Task.sleep(for: .milliseconds(250))` and the upfront `window.forEachView { inputView = UIView() }` walk, and installing `UITextField.textDidBeginEditingNotification` / `UITextView.textDidBeginEditingNotification` observers before `window.makeKeyAndVisible()`, passed all 5 focused-input tests (`testFollowUpSelectionOnMobileStage`, `testWorkSearchSelectionFollowsTheMachineTheme`, `testComposerSelectionFollowsTheMachineTheme`, `testModelFilterTakesKeyboardFocus`, `testReplyFieldDisablesAutocorrectionAndAutocapitalization`) with `0 of 14 differ` against base `33faabda3e`. No fallback walk is needed.
2. **Zero-pause full non-screenshot run (174 tests, no `mounted` yet) exposed the exact two hidden dependencies on the 250 ms pause:**
   - **Mount race:** `SessionChatTests.testReviewLinkDownHidesBannerAndRestoresPeerAway` (`:474`) failed `XCTUnwrap(window.firstView(UIScrollView.self) ...)` because the scroll view had not mounted yet.
   - **Lifecycle `.task` race:** `SessionChatTests.testWorkScopesAcrossThemes` (`:1389`) mounted `MobileDeckView` with `phase: .inactive` and immediately called `await feed.start()`. While `feed.start()` suspended on `Task.detached` (`WorkListView.swift:178`), SwiftUI ran `MobileDeckView`'s `.task(id: scenePhase == .active) { feed.stop() }` (`MobileDeckView.swift:158-159`), bumping `feed.generation` and aborting `feed.start()`. Because `until` did not throw, that single timeout cascaded into 5 failure lines (`1389`, `1401`, `1389`, `1389`, `1391`).
   The pause therefore did three jobs: views mounted, fields existed for the keyboard walk, and SwiftUI's first `.task` had already run. `mounted` and the focus observers replace the first two. The third has no observable signal, so it is replaced by a rule rather than a wait: the test and the mounted view never both drive `feed` at an unordered moment. Four other deck tests (`SessionChatTests.swift:1163`, `:1291`, `:1340`, `:1464`) already mount `.active` and let the view start the feed; `:1388` joins them.
3. **Call-site audit corrections vs initial draft:**
   - `InteractionInputTests.swift` calls `InteractionFrame.capture(window:)` (production API), not `SimulatorCapture`. Neither `MachinePairingTests.swift` nor `WorkActionsTests.swift` passes an `interact` closure to `capture`.
   - `MachineThemeTests.selectAll(in:)` runs against views containing either a `UITextView` or a `UITextField` (never both), so it must wait for `UIView.self` matching `$0 is UITextView || $0 is UITextField` rather than waiting on `UITextView` first.
   - `MachineThemeTests.switchTheme(_:in:)` only reads `window.rootViewController` (set synchronously in `withWindow`) and needs no `mounted` wait.
   - `SessionChatTests.testLinkBeforeWorkListRestoresAncestorsAndBackUpdatesScope` (`:1438`) deliberately uses `phase: .inactive` to assert `XCTAssertFalse(feed.loaded)` after the deep link opens; its `Self.until { root.deck.resting == .chat }` awaits the `work.link` RPC, letting SwiftUI's initial `.task` run first.

## Noun inventory

No SQLite tables, wire DTOs, or migration-only pieces. Every affected symbol in `swift/LoopflowiOSTests/`:

| Noun | Location | Fate | Role / replacement |
|---|---|---|---|
| `XCTestCase.until(for:file:line:_:)` | `SimulatorCapture.swift:45` | **survives** | Canonical async condition waiter: 10 s default, 10 ms poll on `ContinuousClock`, `XCTFail` at caller line + `throw UntilTimeout`. The three private helpers disagreed (5 s throw of a borrowed `RegistryQueryError` with no line; two 10 s `XCTFail`-and-continue); this is the one behavior. |
| `UntilTimeout` | `SimulatorCapture.swift` (new) | **survives** | Empty `struct UntilTimeout: Error {}` thrown after `XCTFail` so a timed-out wait stops the test; no fields, since the message is already on the `XCTFail`. |
| `XCTestCase.mounted(_:in:for:file:line:matching:)` | `SimulatorCapture.swift` (new) | **survives** | Thin wrapper over `until` + `UIView.firstView` returning a non-optional `T: UIView` (`in root: UIView` accepts both `UIWindow` and subtrees like `navigation.view`). Replaces the 250 ms mount pause and ~15 repeated two-line wait-then-unwrap patterns including `reviewPage`'s body. |
| `SessionTerminalTests.until(_:)` | `SessionTerminalTests.swift:444` | **deleted** | Replaced by `Self.until` (32 call sites). |
| `WorkFeedTests.until(_:)` | `WorkFeedTests.swift:802` | **deleted** | Replaced by `Self.until` (38 call sites). |
| `WorkActionsTests.until(_:)` | `WorkActionsTests.swift:15` | **deleted** | Replaced by `Self.until` (10 call sites). |
| Inline deadline loops | `MobileWorkCreationTests.swift:214-216`, `:336-339` | **deleted** | Replaced by `Self.until(for: .seconds(3))` and `Self.until`. |
| `withWindow` 250 ms `Task.sleep` | `SimulatorCapture.swift:126` | **deleted** | Replaced by explicit `Self.mounted` / `Self.until` waits at caller sites. |
| `withWindow` upfront `inputView` walk | `SimulatorCapture.swift:127-130` | **deleted** | Replaced by `UITextField` / `UITextView` `textDidBeginEditingNotification` observers registered before `makeKeyAndVisible()` and removed in `defer`. |
| `XCTestCase.reviewPage(in:)` | `SimulatorCapture.swift:56` | **collapsed** | Body collapses to a one-line `mounted(WKWebView.self, in: window, for: .seconds(30)) { $0.url != nil && !$0.isLoading }`; keeps its 30 s cold-WebContent limit. |
| `UIView.firstView(_:matching:)` | `SimulatorCapture.swift:34` | **survives** | Underlying view-tree query used by `mounted`, `overlayWebPage`, and post-wait assertions. |
| `UIView.forEachView(_:)` | `SimulatorCapture.swift:29` | **survives** | Still used in `capturePixels` to freeze text cursors and Ghostty terminal cursors. |
| Keyboard stub (`inputView = UIView()`) | `SimulatorCapture.swift:127-130` | **survives, moves** | Deleting it outright was not probed; the `safeAreaRegions` comment says the real keyboard's safe area reaches nested navigation controllers, and whether a software keyboard shows depends on Simulator hardware-keyboard state. Moves from one walk at 250 ms to focus time, which also covers fields that mount later than the walk ever saw. |
| `SessionTerminalTests.wait(_:until:)` | `SessionTerminalTests.swift:39` | **survives** (out of scope) | Synchronous `RunLoop.main` spin for 9 sync Ghostty tests (`sent(_:)`, `assertProbeSentNothing()`). |

## Source of truth & affected surfaces

**Canonical API (`swift/LoopflowiOSTests/SimulatorCapture.swift`):**

```swift
struct UntilTimeout: Error {}

@MainActor
extension XCTestCase {
    static func until(for limit: Duration = .seconds(10),
                      file: StaticString = #filePath, line: UInt = #line,
                      _ condition: () async -> Bool) async throws {
        let deadline = ContinuousClock.now + limit
        while await !condition() {
            guard ContinuousClock.now < deadline else {
                XCTFail("Condition did not hold within \(limit)", file: file, line: line)
                throw UntilTimeout()
            }
            try await Task.sleep(for: .milliseconds(10))
        }
    }

    static func mounted<T: UIView>(_ type: T.Type, in root: UIView,
                                   for limit: Duration = .seconds(10),
                                   file: StaticString = #filePath, line: UInt = #line,
                                   matching: (T) -> Bool = { _ in true }) async throws -> T {
        var found: T?
        try await until(for: limit, file: file, line: line) {
            found = root.firstView(type, matching: matching)
            return found != nil
        }
        return try XCTUnwrap(found, file: file, line: line)
    }
}
```

- **Timeout/error semantics:** On expiry, `until` records `XCTFail` at the caller's exact `file:line:` (preserving `File.swift:123: error:` attribution in `xcodebuild` and `.xcresult`) and immediately throws `UntilTimeout` so the test stops there. XCTest records the thrown error as well, so one timeout is exactly two failure records: the caller-line `XCTFail` carrying the message, then `failed: caught error: "UntilTimeout()"` at the `throw` line in `SimulatorCapture.swift` (checked with a scratch `swift test` package: `Executed 1 test, with 2 failures (1 unexpected)`, the statement after the wait never ran). `UntilTimeout` therefore carries no fields; the message lives once, on the `XCTFail`.
- **Spelling:** `Self.until` and `Self.mounted` everywhere inside `XCTestCase` subclasses (works in both instance and static methods; `SessionChatTests.until` inside `SessionChatTests.Fixture` at `:2428` stays as is). Every explicit `for:` limit stays (`.seconds(3)` sheet/reconnect waits, `.seconds(30)` `reviewPage`, `PendingChanges.awayAfter + .seconds(2)`).
- **Focus-time keyboard suppression in `withWindow`:** Register `NotificationCenter.default` observers for `UITextField.textDidBeginEditingNotification` and `UITextView.textDidBeginEditingNotification` **before** `window.makeKeyAndVisible()`. When `note.object as? UIView` has `view.window === window` and `inputView == nil`, assign `inputView = UIView()` and call `reloadInputViews()`. Remove both observers in `withWindow`'s existing `defer`. Keep `controller.safeAreaRegions = .container` and `settledFrame` (600 ms / 4 s) unchanged.

**Affected consumers:**

1. `swift/LoopflowiOSTests/SimulatorCapture.swift` — `UntilTimeout`, throwing `until`, `mounted`, collapsed `reviewPage`, focus observers, delete 250 ms sleep and walk.
2. `swift/LoopflowiOSTests/SessionChatTests.swift` —
   - First-lookup `mounted` sites: `:27` (`UITextField`), `:48` (`type(_:in:)` -> `async throws`, `UITextField`), `:103` (`UIScrollView` with `contentSize.height > bounds.height`), `:474` (`UIScrollView` with `!($0 is UITextView) && $0.bounds.height > 0`), `:1191` (`UINavigationBar`), `:1396` (`UINavigationBar`), `:1445` (`UINavigationBar`), `:1470` (`UICollectionView` with `!$0.indexPathsForVisibleItems.isEmpty`).
   - Collapse existing wait-then-unwrap pairs to `Self.mounted`: `:639-643` (`WKWebView` with `bounds.height > 0`), `:946-947` (`UITextField`), `:1198-1199` (`UINavigationBar` matching `arrivedAtRoot`), `:1250` (`UICollectionView` in `navigation.view`).
   - Fix `:1384-1389` (`testWorkScopesAcrossThemes`): use `root.scene(theme)` (default `phase: .active`) and drop the redundant `await feed.start()` so `MobileDeckView`'s own `.task(id: scenePhase == .active)` starts `feed` cleanly without racing `feed.stop()`.
   - Rewrite static `until` at `:556` to `Self.until` for uniform spelling.
3. `swift/LoopflowiOSTests/MachineThemeTests.swift` —
   - `selectAll(in:)` (`:50-60`): `let input = try await Self.mounted(UIView.self, in: window) { $0 is UITextView || $0 is UITextField }`, then branch on `UITextView` vs `UITextField`.
   - First-lookup `mounted` sites: `:73` (`UITextField`), `:108-113` (`field(_:)` / `editor(_:)` -> `async throws` using `Self.mounted`), `:207` (`UITextField`), `:235` (`UITextField`), `:355` (`ChatComposerInputIOS.Editor`).
4. `swift/LoopflowiOSTests/MobileWorkCreationTests.swift` —
   - First-lookup `mounted` sites: `:307` (`UITextField`), `:590` (`UITextView` with `$0.isEditable`).
   - Replace inline deadline loops at `:214-216` (`Self.until(for: .seconds(3))`) and `:336-339` (`Self.until`).
5. `swift/LoopflowiOSTests/SessionTerminalTests.swift` —
   - Delete `private func until(_:)` (`:444-450`); rewrite 32 `until` / `self.until` calls to `Self.until`.
   - Collapse `:336-340` (`replyField`) to `Self.mounted(UITextView.self, in: window) { $0.isEditable }`.
   - Use `Self.mounted(GhosttySurfaceView.self, in: window)` at `:206` and `:257`.
6. `swift/LoopflowiOSTests/WorkFeedTests.swift` —
   - Delete `private func until(_:)` (`:802-808`); rewrite 38 `until` calls to `Self.until`.
7. `swift/LoopflowiOSTests/WorkActionsTests.swift` —
   - Delete `private func until(_:)` (`:15-21`); rewrite 10 `until` calls to `Self.until`.
8. `.lf/qa/iphone-simulator.md` —
   - Update the `interact` guidance: `Self.until` throws at the caller's line (10 s default); start `interact` view lookups with `Self.mounted`; the harness suppresses the keyboard when a field takes focus; `interact` starts at no particular point in the view's lifecycle, so a test never calls `feed.start()` on a feed whose mounted `MobileDeckView` is `.active` (the view starts it) and under `phase: .inactive` waits on something the view did before starting the feed itself.

## Boundaries & security

- **Timing & determinism bounds:** Poll interval stays 10 ms on `ContinuousClock`; default `until` / `mounted` timeout is 10 s (never tighter than existing 5 s / 10 s defaults); `settledFrame` stays 600 ms unchanged / 4 s max; `reviewPage` stays 30 s. No replacement sleeps, no retries, and no widened timeouts to mask races.
- **Visual Intent:** Not applicable — test harness only, zero production UI or `swift/LoopflowDesign/` changes. The visual bar is `0 differ` vs base `33faabda3e` across the full screenshot suite (any base-vs-head diff must be inspected and either fixed with a missing wait or explained if a late-mounted field now has its keyboard stubbed).
- **Security and privacy:** `lf security-review` not needed. No production code, auth, secrets, credential forwarding, telemetry, outbound data, or untrusted input paths change.

## What goes

**Deleted in this PR:**
- `SessionTerminalTests.until` (`SessionTerminalTests.swift:444-450`)
- `WorkFeedTests.until` (`WorkFeedTests.swift:802-808`)
- `WorkActionsTests.until` (`WorkActionsTests.swift:15-21`)
- Inline deadline loops in `MobileWorkCreationTests.swift:214-216` and `:336-339`
- `Task.sleep(for: .milliseconds(250))`, its comment, and the upfront `window.forEachView { ... inputView ... }` walk in `SimulatorCapture.swift:125-130`
- Local `laidOutBrowser()` (`SessionChatTests.swift:639-643`) and `replyField()` (`SessionTerminalTests.swift:336-340`) two-line wrappers

**Explicit exclusions (not in this PR):**
- `SessionTerminalTests.wait(_:until:)` (`:39-43`, sync `RunLoop.main` spin for 9 synchronous Ghostty tests).
- `swift/LoopflowTests/` (macOS Swift Testing suite; separate framework and Task).

## Passes

### Pass 1 — Core harness, pause removal, `mounted`, and race fixes

1. Edit `SimulatorCapture.swift`: add `UntilTimeout`, make `XCTestCase.until` throw with 10 s default, add `XCTestCase.mounted(_:in:for:file:line:matching:)`, collapse `reviewPage`, install focus-time keyboard observers before `makeKeyAndVisible()`, remove the 250 ms sleep and upfront `inputView` walk.
2. Convert all first-lookup `interact` sites in `SessionChatTests.swift`, `MachineThemeTests.swift`, `MobileWorkCreationTests.swift`, and `SessionTerminalTests.swift` to `Self.mounted`; fix `testWorkScopesAcrossThemes` (`root.scene(theme)` without redundant `await feed.start()`).
3. Run the **Outcome & demo** check (5 iterations of affected tests) and verify throwing behavior locally with a temporary uncommitted `try await Self.until(for: .milliseconds(50)) { false }` + `XCTFail("reached")` check (confirm exactly two failure lines — the caller's line with the message, then `caught error: "UntilTimeout()"` — and that `"reached"` never executes, then revert the temp test).

### Pass 2 — Unify remaining `until` sites, verify QA doc, and full verification

1. Rewrite all private `until` calls in `SessionTerminalTests.swift`, `WorkFeedTests.swift`, and `WorkActionsTests.swift` and the two inline loops in `MobileWorkCreationTests.swift` to `Self.until`; delete the three private helpers and two inline loops.
2. Verify `.lf/qa/iphone-simulator.md` (written in `write-docs`) still matches the built `Self.until` / `Self.mounted` signatures and behavior.
3. Run full headless verification on one disposable Simulator (deleting it when done):
   - **Races:** `uv run python scripts/test_ios.py --action test-without-building --simulator "$SIM" -test-iterations 5 -run-tests-until-failure` (expect 5/5 clean passes across all 174 tests).
   - **Repeatability:** capture full `--screenshots` twice into `.lf/scratch/screens/{a,b}` and run `uv run python scripts/diff_screenshots.py .lf/scratch/screens/a .lf/scratch/screens/b` (expect `0 differ`).
   - **No drift from base:** capture full `--screenshots` on base `33faabda3e` into `.lf/scratch/screens/base` (or clean worktree/stash) and diff against `a` with `--write .lf/scratch/screens/diff` (expect `0 differ`; inspect and explain or fix any diff).
   - **Measurement:** record single-run non-screenshot wall time before (`33faabda3e`) vs after on the same booted Simulator, plus the observed `withWindow` invocation count.

## Review targets

For the built review; each is checkable at `HEAD` without judgment.

1. `rg -n 'func until|milliseconds\(250\)|inputView = UIView\(\)' swift/LoopflowiOSTests` shows one `func until` (in `SimulatorCapture.swift`), no 250 ms sleep, and the stub only inside the two focus observers. `SessionTerminalTests.wait(_:until:)` is the one other waiter.
2. `rg -n 'ContinuousClock.now \+' swift/LoopflowiOSTests` matches only `until` and `settledFrame`.
3. No `XCTUnwrap(…firstView(…))` is the first statement to read the view tree in an `interact` closure; lookups after an earlier wait in the same closure may stay.
4. A timed-out wait prints the caller's `file:line` once and stops the test (two failure records, nothing after).
5. Full non-screenshot run passes 5/5 iterations; full `--screenshots` is `0 differ` run-to-run and against base `33faabda3e`, or each differing name is explained by a field that mounted after the old 250 ms walk.
6. `swift/LoopflowiOS/` is untouched.

## Deferred findings

For `ship-review`; none blocks this PR.

- **`mounted` is `until` returning a value.** A generic `until<T>(_: () async -> T?) -> T` would remove the noun and also serve non-view waits (`feed.ready.readyTarget(for:)`, `feed.notices.event`). Not taken: a closure of type `Bool?` would silently bind to it and return on `false`, and `mounted(T.self, in:)` reads shorter at ~25 sites. Its `matching:` predicates do wait on state (`!isLoading`, `contentSize.height > bounds.height`), so the name undersells it.
- **Production `.task(id: scenePhase == .active)` calls `feed.stop()` on an inactive first mount** (`MobileDeckView.swift:158-159`), stopping a feed nothing in that view started. Harmless on a phone, where nothing else starts the feed in that window; it is what made the test race. Separate outcome, production code, small.
- **`SessionChatTests.swift:1438` is ordered by an RPC round trip, not by a signal.** `until { root.deck.resting == .chat }` outlasts the first `.task`, so its later `await feed.start()` is safe in practice. If it ever flakes, this is the first place to look.
- **`SessionTerminalTests.wait(_:until:)`** stays a second, synchronous waiter with its own 5 s limit. Making the 9 Ghostty tests `async` would remove it. Separate outcome, about 9 test signatures.
- **Deleting the keyboard stub** instead of moving it was not probed (one screenshot run with no `inputView` assignment at all would settle it).

## Docs edited

- `.lf/qa/iphone-simulator.md` — documented immediate `interact` launch (no mount pause), `Self.mounted` / `Self.until` (10 s default, caller-line failure + `UntilTimeout`), the `MobileDeckView` `.active` / `.inactive` `feed.start()` lifecycle rule, and focus-time software keyboard suppression.

