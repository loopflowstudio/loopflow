# One `until` for iOS tests, and no mount pause

Task ceae35 · follow-up to fd1603 (PR #2461) · Wave: flow · indivisible change, one PR, test harness only.

## Observations (HEAD 33faabda3e)

- `swift/LoopflowiOSTests/` waits four ways for the same thing:
  | Where | Spelling | Limit | On timeout |
  |---|---|---|---|
  | `SimulatorCapture.swift:45` | `Self.until(for:)` static, ~135 call sites | 5 s default | `XCTFail` at caller's line, then **returns** — the test keeps going |
  | `SessionTerminalTests.swift:444` | `until {}` instance, sync condition, ~32 sites | 5 s | throws `RegistryQueryError("The terminal fixture did not respond")`, no line |
  | `WorkFeedTests.swift:802` | `until {}` instance, ~38 sites | 10 s | `XCTFail` at the helper's own line, returns |
  | `WorkActionsTests.swift:15` | `until {}` instance, ~10 sites | 10 s | same as WorkFeed |
- Two more are the same loop written inline: `MobileWorkCreationTests.swift:213-216` (3 s) and `:336-339` (5 s). Neither fails on timeout; the next assert does.
- A fifth, different one: `SessionTerminalTests.swift:39` `wait(_:until:)` is synchronous and spins `RunLoop.main`; 9 sync tests reach it through `sent(_:)`.
- Static contexts need the helper: `static func reviewPage`, `private static func scrollReview` (`SessionChatTests.swift:554`), and a fixture type calling `SessionChatTests.until` (`:2428`). An instance-only helper cannot be the one helper.
- `withWindow` (`SimulatorCapture.swift:109`) sleeps 250 ms after `layoutIfNeeded()` and then does two unrelated jobs with that time:
  1. **Mount.** `interact` closures start with a bare `XCTUnwrap(window.firstView(...))` and rely on the pause to have mounted the view.
  2. **Keyboard.** One walk gives every `UITextField`/`UITextView` *present at 250 ms* an empty `inputView`. A field that mounts later (after navigation inside `interact`) is never stubbed. The stub's coverage is defined by a timer.
- A capture with no `interact` only runs under `LOOPFLOW_TEST_SCREENSHOTS=1`, and goes straight to `settledFrame` (600 ms of identical pixels, 4 s limit). Today that is 250 ms + 600 ms of quiet; after this change, 600 ms.
- Non-screenshot runs are where a mount race shows (an `XCTUnwrap` fails). Screenshot runs are where a late frame shows (a PNG differs).

## What to build

### 1. One helper

In `SimulatorCapture.swift`, replacing the current static:

```swift
struct UntilTimeout: Error, CustomStringConvertible { let description: String }

@MainActor extension XCTestCase {
    static func until(for limit: Duration = .seconds(10),
                      file: StaticString = #filePath, line: UInt = #line,
                      _ condition: () async -> Bool) async throws
}
```

- Polls every 10 ms on `ContinuousClock`, as now.
- On timeout: `XCTFail("Condition did not hold within \(limit)", file:line:)` at the **caller's** line, then `throw UntilTimeout`. The test stops there instead of burying the cause under follow-on `XCTUnwrap` failures. The log shows the standard `File.swift:123: error:` line first, then XCTest's `caught error` line.
- Default **10 s**. It is the larger of the two defaults in use, so no wait that passes today can newly time out. Explicit `for:` values stay (`.seconds(3)` sheet waits, `.seconds(30)` web view, `PendingChanges.awayAfter + .seconds(2)`).
- Spelling is `Self.until` everywhere. Rewrite the ~80 instance calls (`try await until {` / `self.until {`) in `SessionTerminalTests`, `WorkFeedTests`, `WorkActionsTests`; `SessionChatTests.until` at `:2428` stays as is.
- The two inline loops in `MobileWorkCreationTests` become `Self.until(for: .seconds(3)) { … }` / `Self.until { … }`.

### 2. Wait for the view you touch

```swift
static func mounted<T: UIView>(_ type: T.Type, in window: UIWindow,
                               file: StaticString = #filePath, line: UInt = #line,
                               matching: (T) -> Bool = { _ in true }) async throws -> T
```

`until` the view exists, then return it. It replaces both the pause and the existing two-line idiom (`SessionChatTests.swift:946-947`; `reviewPage` keeps its own 30 s limit and load condition).

Rule: **the first lookup in an `interact` closure, and in any helper `interact` calls first, goes through `mounted`.** Apply it by reading, not by waiting for a flake. Known sites:

- `MobileWorkCreationTests.swift:307`, `:590`
- `MachineThemeTests.swift:73`, `:99` (body), `:207`, `:235`, `:355`, plus `selectAll(in:)` and `switchTheme(_:in:)`
- `SessionChatTests.swift:27`, `:103`, `:474`, `:1470`, plus `type(_:in:)`
- `WorkActionsTests`, `InteractionInputTests`, `MachinePairingTests`: one capture each, check the first lookup
- Closures that already open with a `Self.until` on model state (`stream.isLive`, `carrier.waiting`, `feed.reading > 0`) need a second look only where the next line unwraps a view.

Later lookups in the same closure follow a state wait already and stay as bare `XCTUnwrap`.

### 3. Stub the keyboard at focus, not at mount

Delete the sleep and the one-shot walk. For the life of `withWindow`, observe `UITextField.textDidBeginEditingNotification` and `UITextView.textDidBeginEditingNotification`; when the object is in this window and has no `inputView`, set `inputView = UIView()` and `reloadInputViews()`. Remove both observers in the existing `defer`.

Coverage no longer depends on when a field mounts. It also widens: fields that mount after navigation are now stubbed too.

`withWindow` after the change: host, window, `makeKeyAndVisible`, frame, `layoutIfNeeded()`, observers, `run(window)`.

## Constraints

- Test target only. No app code, no wire shapes, no rendered UI change. `## Visual Intent` does not apply; the bar is that screenshots match base.
- No retries, no wider timeouts to hide a race, no replacement sleep. A capture that drifts gets a named wait in its `interact`.
- `settledFrame` (600 ms / 4 s) is unchanged.

## Delete — do not maintain

- `SessionTerminalTests.until` (`:444-450`), `WorkFeedTests.until` (`:802-808`), `WorkActionsTests.until` (`:15-21`).
- The inline deadline loops at `MobileWorkCreationTests.swift:213-216`, `:336-339`.
- `Task.sleep(for: .milliseconds(250))`, its comment, and the `window.forEachView { … inputView … }` walk in `withWindow`.
- Must survive: `UIView.forEachView` (capture still uses it for cursors and terminals), `safeAreaRegions = .container`, `reviewPage`'s 30 s limit, every explicit `for:` value.
- Update `.lf/qa/iphone-simulator.md`: `Self.until` throws at the caller's line; start `interact` with `Self.mounted`; the harness hides the keyboard when a field takes focus.

## Slices, riskiest first

1. **Keyboard at focus.** Swap the walk for the observers, keep the 250 ms sleep for now. Capture the focused-input tests on base and on this slice and diff. This isolates the one mechanism that is unproven: whether `reloadInputViews()` inside the begin-editing notification swaps the keyboard out before a frame is drawn, including inside nested navigation controllers. If it does not, fall back to walking the window inside `mounted` and at the top of `capturePixels`, and record why.
2. **Remove the pause, add `mounted`.** Convert the listed first lookups. Run the non-screenshot suite repeatedly.
3. **One `until`.** Throwing static, 10 s default, rewrite the instance calls, delete the three private helpers and two inline loops. Mechanical; compile is most of the proof.
4. QA doc.

## Verify

Build once, then (all headless, `LF_*` unset per AGENTS.md):

```sh
uv run python scripts/test_ios.py --action build-for-testing
# races: every test 5 times, stop at first failure
uv run python scripts/test_ios.py --action test-without-building -test-iterations 5 -run-tests-until-failure
# repeatability: full screenshot suite twice
for d in a b; do uv run python scripts/test_ios.py --action test-without-building --screenshots --output .lf/scratch/screens/$d; done
uv run python scripts/diff_screenshots.py .lf/scratch/screens/a .lf/scratch/screens/b
# no drift from base: same capture on 33faabda3e into .lf/scratch/screens/base
uv run python scripts/diff_screenshots.py .lf/scratch/screens/base .lf/scratch/screens/a --write .lf/scratch/screens/diff
```

Expected: 5 iterations pass with zero failures; `a` vs `b` reports 0 differ; base vs `a` reports 0 differ. Any base-vs-head difference is opened and explained: either a field that mounts late and now has its keyboard stubbed (keep, say so in the PR), or a frame that settled early (add a wait in that `interact`).

Also prove the helper throws: one temporary local run of `try await Self.until(for: .milliseconds(50)) { false }` followed by an `XCTFail("reached")` must report the caller's line and never reach the second failure. Do not commit it.

## Measurement

Suite wall time before and after, from the same `test-without-building` run on one booted Simulator. Each windowed test body loses 250 ms per `withWindow`; theme loops call it several times per test. Report the two totals and the `withWindow` call count, not an estimate.

## Follow-ups, not in this PR

- `SessionTerminalTests.wait(_:until:)` (sync run-loop spin, 9 sync tests). Folding it in means making those tests async. Left alone; see questions.
- `swift/LoopflowTests/` (macOS, Swift Testing) has about ten more private `wait`/`waitFor`/`eventually` helpers. Different framework, different Task.
