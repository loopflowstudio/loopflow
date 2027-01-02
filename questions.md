# 958e9a assumptions & passed-over options

Kickoff ran headless; reversible choices taken with supporting probes:

1. **No protocol revision bump (stay on 83 / min 82).** Probed `scripts/check_repo_rules.py`: `_wire_shape()` strips `"description"` annotations from `tests/fixtures/dto/server_schema.json`, so changing `TaskCompleted.pending` from `<label>: <sentence>` to bare `<sentence>` (plus its doc comment) passes repo checks without bumping `REVISION`/`MIN_REVISION` (matching #2559). Passed over: bumping to 84 + adding `release/unreleased/protocol-84-*.md`. Cost of mixed versions is cosmetic only (doubled or omitted name in a 6-second Notice).

2. **Shorten long names only in Mobile waiting Notices.** The 375 pt Simulator capture with an 85-character title clipped the Notice at “Completes…”. Keeping the first 40 characters with an ellipsis leaves the PR number visible beside Undo. This budget may still clip text in other scripts or at larger text sizes. Desktop keeps its full name.

3. **Keep per-surface naming (Desktop `displayName`, Mobile `noticeName`).** Desktop drops tracker IDs from this Notice (`LOO-12: …` becomes `<title>: …`), matching Desktop's sidebar, `Completed <displayName>`, and failure Notices. Mobile keeps `shortName ?? identifier ?? title`, matching `Completed <noticeName>` and failure Notices. Passed over: unifying Desktop and Mobile Notice naming across all Notices (out of scope).

4. **Keep `TaskCompleted.pending` as `Option<String>`.** Passed over: replacing `pending` with a `QueuedCompletion` object (would require a breaking protocol revision bump for a Notice label fix).

5. **Keep Desktop multi-select waiting-leaf behavior.** Completing multiple waiting leaves posts one Notice for the first in sidebar order (pre-existing, untouched).

6. **Use the initial Desktop fixture cache for Machine IDs.** `withFixture` seeds the store from the transport snapshot before observation starts, so `withLiveFixture` can wait for those same Machines without fetching another snapshot.

7. **QA: lift the Notice's three-line cap above the default text size.** At accessibility-large the phone's waiting Notice showed only the name. Every Notice now wraps in full when text is enlarged, so a long failure can cover more of the screen for its six seconds. Passed over: a tighter name budget per text size, which would leave long refusals cut.
