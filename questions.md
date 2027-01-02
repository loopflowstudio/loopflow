# 958e9a assumptions & passed-over options

Kickoff ran headless; reversible choices taken with supporting probes:

1. **No protocol revision bump (stay on 83 / min 82).** Probed `scripts/check_repo_rules.py`: `_wire_shape()` strips `"description"` annotations from `tests/fixtures/dto/server_schema.json`, so changing `TaskCompleted.pending` from `<label>: <sentence>` to bare `<sentence>` (plus its doc comment) passes repo checks without bumping `REVISION`/`MIN_REVISION` (matching #2559). Passed over: bumping to 84 + adding `release/unreleased/protocol-84-*.md`. Cost of mixed versions is cosmetic only (doubled or omitted name in a 6-second Notice).

2. **No premature title truncation in Swift.** Probed `swift/Loopflow/Services/Notice.swift`: `NoticePill` already wraps with `.lineLimit(3)` inside `NoticeLayout`, fitting ~105–120 characters on a 375 pt iPhone and far more on Desktop. Passed over: truncating the Work name before calling `waiting(naming:)`. Visual verification will inspect a long-title capture; add name-only truncation only if a realistic title clips the wait sentence.

3. **Keep per-surface naming (Desktop `displayName`, Mobile `noticeName`).** Desktop drops tracker IDs from this Notice (`LOO-12: …` becomes `<title>: …`), matching Desktop's sidebar, `Completed <displayName>`, and failure Notices. Mobile keeps `shortName ?? identifier ?? title`, matching `Completed <noticeName>` and failure Notices. Passed over: unifying Desktop and Mobile Notice naming across all Notices (out of scope).

4. **Keep `TaskCompleted.pending` as `Option<String>`.** Passed over: replacing `pending` with a `QueuedCompletion` object (would require a breaking protocol revision bump for a Notice label fix).

5. **Keep Desktop multi-select waiting-leaf behavior.** Completing multiple waiting leaves posts one Notice for the first in sidebar order (pre-existing, untouched).

6. The 375 pt Simulator capture with an 85-character title clipped the Notice at “Completes…”. For Mobile waiting Notices only, use the first 40 characters of long names with an ellipsis so the PR number stays visible beside Undo. This is a character budget based on the capture, not a guarantee for every script or text size.
