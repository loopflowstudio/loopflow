# dd771e — Mobile offers Take over on first open

Indivisible change, one PR: server refusal on `session.attach`, CLI/Desktop
fallthrough, Mobile `TerminalLink` arm, docs, and protocol revision 84 move
together.

## Outcome & demo

**Outcome.** Opening a Session whose provider runs unshared in someone's
terminal (`lf -i`) from Loopflow Mobile lands directly on `"This Session is
running in another terminal."` with **Take over…** (never showing `"The Session
is saved, but not running."` / **Start it**). Confirming sends one
`session.open` (`take_over: true`) and opens the shared terminal. Saved
Sessions with no live client still show `"The Session is saved, but not
running."` / **Start it**.

**Manual demo.** Run `lf -i` on a Machine. Open that Session on Loopflow Mobile
(**Use terminal here**). First screen: `"This Session is running in another
terminal."` with **Take over…** (no **Start it** at any point). Confirm; the
terminal on the Machine exits and the phone goes live.

## Implementation

Passes 1–3 completed together in `82c8168a45` — read-only attach refusal, CLI/Desktop fallthrough, direct Mobile offer on first open and reconnect, protocol 83, fixtures and docs.

After sync `603457a897` took revision 84 because main uses 83 for work.abandon, `5fa140f58a` aligned both server guides. Static checks matched Rust, Swift, schema, fixtures and upgrade note. Earlier Simulator and test evidence covers the pre-sync build.

## Verification

- 13 Rust checks passed, including both real PTY paths, the launcher-only peer, storeless attach and wire fixtures. Use `--test transport_tests unshared_pty_requires_take_over` and `--test integration machine_commands::remote_pane_waits_for_take_over_and_reports_a_failed_stop`. The original plan named a helper and a module instead of the test and Cargo target. `target/debug/lf server describe --json` matched the committed schema byte for byte.
- Both iOS `SessionTerminalTests/testTakeOver…` tests passed. Inspected six PNGs in `.lf/scratch/screenshots/ios/`. Light, Dark and Terracotta show the direct offer and the confirmation warning. The Simulator popover dismisses by tapping outside and the test verified the system Cancel action.
- 20 headless Swift protocol and design checks passed. Repository rules, rustfmt on changed files and git diff checks passed. The physical phone demo remains for review.

## Deferred findings

For `ship-review`; none blocks this outcome.

- **Unknown liveness reads as "is running".** A launcher admitted without a
  provider PID (`ProcessIdentityEvidence::Unknown`) gets `"This Session is
  running in another terminal."` on attach, as it already does on
  `session.open`. Taking over a client that is in fact gone is harmless and
  confirmation-gated, so the two operations stay on one rule here. A separate
  sentence for "may still be running" would be its own outcome, touching
  `take_over_required`, `opening` and both clients.
- **Running headless Session on the phone.** `session.attach` keeps
  `not_found {session}` for a running `lf -b` or Graph worker, so a phone that
  opened one would read "saved, but not running" until **Start it** is refused
  by `run_refusal`. No path to that from Mobile was found during review; note
  only.
- **Two readings of one rule on the wire.** `SessionRecord.action` already
  carries `"Take over"` from `resume_intent` on listings; the terminal now
  gets the same verdict fresh from attach. They can disagree only by
  staleness. No change wanted.
- **Non-take-over CLI makes two round trips.** `routed_terminal` falls through
  to `session.open` on the attach conflict even without `--take-over`, and
  open refuses with the same error. Kept: open under the launch lock is the
  single admission path.

- **The refusal sentence names a command a phone cannot run.**
  `take_over_required` says `lf resume --take-over`. Mobile shows `summary`
  and `cost`, never the sentence, so nobody sees it there today. Note only.

- **Two unreleased notes disagree about old clients.**
  `release/unreleased/route-work-abandon.md` says revision 83 stays
  compatible with 82; this change's note says 84 needs an exact match. In one
  release the second wins. Reword the first at release time; note only.

Built concept review at `b8e4ce6d6a`: no review targets. Attach and open
share `resume_intent` and one refusal; the early-return `attach_here` keeps
every arm of the old match (held wins over pending, pending before "terminal
has ended", store read only for a bare Session attach). No tests rerun in
that pass.
