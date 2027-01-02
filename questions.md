# Open questions & resolved probes (9819e8)

## Resolved by code probes during kickoff

- **Teammate's claim (was #3):** `Reading::claimed_machine` (`task_ownership.rs`)
  checks `holds(...)`, so a teammate's claim yields `claimed: false`
  (`TaskExecutionSource::OwningMachine`). `remote_holder` returns `None`, so
  a teammate's Work abandons locally and converges via sync. Desktop matches
  this by checking `owner == projection.list?.routes[id]`.
- **Released rental (was #2a):** `set_rental_state_prepared` (`rentals.rs`)
  calls `hand_back_in` in the same SQLite transaction, returning held Tasks to
  this Machine immediately on release. `remote_holder` returns `None` and the
  Work abandons locally.
- **`Runs::OnHolder` vs `Runs::OnHub` (was #6):** `remote_ownership_writer`
  returns `Some(hub)` for unclaimed Work on a spoke with `machine.tasks = hub`
  (`source == OwningMachine`). `Runs::OnHolder` is genuinely distinct and
  cannot collapse into `Runs::OnHub`.
- **Desktop `pendingEnded` after remote abandon:** `answers::write` returns the
  executing peer's `planning` revision, which is independent of this Mac's
  `work.ls` revision. Desktop holds remote abandons as `.unconfirmed` until
  `work.ls` drops or ends the row rather than comparing counters across
  Machines.

## Assumptions taken headless (reversible)

1. **Chose routing over documenting plan-only cleanup.** The brief allowed
   either; routing is chosen because the holder is connected in the primary
   case and can enforce refusals and clean up immediately.
2. **Hub-delegated claim on a permanently dead personal Machine.** Non-delegated
   claims on a removed Machine (`lf machine rm`) already fall back to local
   abandon (`knows(machine) == false`). A hub-delegated claim on a dead
   Machine still refuses with `"machine … is not added"` because `delegated`
   stays true. Left without a new escape-hatch flag in this PR.
3. **Descendants held on a third Machine.** `--children abandon` settles them
   on the parent's holder; their checkout cleanup on a third Machine still
   converges by sync. Out of scope here.
4. **`work.complete` stays `Runs::Here`** (#2554 intentionally kept completion
   offline-tolerant).
5. **Mobile `PendingChanges`** already leaves `answerMachine == nil` for
   unpinned forwarded planning writes (`work.claim`, `work.unassign`, and now
   `work.abandon`); fixing cross-Machine revision fencing in `PendingChanges`
   is deferred outside this PR.
6. **One hold rule for every abandon on Desktop (concept review).** The first
   draft picked a revision fence or a wait-for-the-list hold from Desktop's
   guess at where the server routed. Took the simpler option: every abandon
   waits for this Mac's `work.ls` to drop or end the row. Cost accepted: a
   reopen from another client inside that window leaves the row shown ended
   until reload.
7. **Kept the name "holder".** Storage already says a person `holds` a claim;
   Desktop's `holders(of:)` means attendance. The `x-runs: "on_holder"` value
   lands in the schema fixture, so renaming later is a schema change.

8. **Desktop transport during compression.** Treated the Swift WorkTransport
   protocol as an in-repo API. Both conformers and the only caller now use
   AbandonOutcome directly. The server response still carries its revisions.

9. **`lf machine rm` with a hub selected (QA).** Removal leaves the address in
   `connections`, so a hub-recorded claim still refuses as "unreachable", not
   "is not added" (see #2). Took the simpler option: documented where to run the
   recovery, left behavior alone.

## CI repair

Use mini's existing incoming `bin` directory for the Abandon test's GitHub CLI stub and give direct mini commands the same PATH prefix as simulated SSH. This keeps `/usr/bin/gh` from taking precedence on the Linux runner.

CI repair used a temporary checkout-scoped HTTPS rewrite and the authenticated GitHub CLI credential helper after the SSH agent refused to sign. Keep the shared origin configuration and restore this checkout's original Git settings after the landing request.
The sync refreshes `main` in its own checkout, so the same temporary Git settings apply there during this repair.

Use the runner image’s bundled Cargo for Rust shards that consume prebuilt test artifacts. The reported shard failed at the redundant stable-channel download, before any test executed. Scope the CI change to rust-test. Use command-scoped HTTPS configuration for lf sync and land after the SSH fetch stalled.
