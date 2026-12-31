# Open questions — ceae35

Assumptions taken headless; each is reversible.

1. **Default limit is 10 s, not 5 s.** The brief does not pick one. 10 s cannot break a wait that passes today; the cost is that a wait from the 5 s group fails 5 s later. Alternative: keep 5 s and pass `for: .seconds(10)` at the 48 WorkFeed/WorkActions sites.
2. **Timeout reports twice: `XCTFail` at the caller's line, then a thrown `UntilTimeout`.** A thrown Swift error alone loses the `file:line: error:` line XCTest and xcresult attribute. Alternative: throw only, with `File.swift:123` inside the error text (one log line, no source attribution).
3. **Static `Self.until` is the one spelling.** The brief writes `XCTestCase.until(for:_:)`; static callers (`reviewPage`, `scrollReview`, the fixture at `SessionChatTests.swift:2428`) rule out instance-only.
4. **Keyboard stub moves from "present at 250 ms" to "when a field takes focus".** This is wider than the brief's "replace exposed interact races with explicit until waits": the pause also set which fields got an empty `inputView`. Unproven until slice 1 runs; fallback is in the plan. It may change screenshots of fields that mount late — those would be reported, not hidden.
5. **`SessionTerminalTests.wait(_:until:)` stays.** The brief names four helpers and this sync run-loop one is a fifth. Unifying it means converting 9 sync terminal tests to async. Say so if it should be in this PR.
6. **`mounted` is a new helper** the brief did not ask for. It is the explicit wait the brief asks for, written once instead of as two lines at ~15 sites.

Not run in design: no Simulator build, so the race list in the plan comes from reading `interact` closures, not from an observed failure.
