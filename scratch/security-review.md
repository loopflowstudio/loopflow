# LOO-1187 security review

Compared the branch with `a0334b4712` and followed plan operations from the
Machine server connection through request decoding, repository selection,
SQLite writes and comment delivery.

## Fixed

Hub imports in `rust/loopflow-storage/src/sqlite/plan_carriers.rs:689` skipped the local checks for a Wave's
name segment and parent cycle. Wave addresses feed checkout-relative paths
such as the Wave goal and configuration. A cycle can make valid Work
unreachable through its Wave address. The typed writer now uses the same
name validation, and imported parent relationships are checked against the
resulting transaction before it commits. The regression test
`the_hub_refuses_invalid_wave_paths_and_parent_cycles` checks the refusals and
verifies the hub sequence and records stay unchanged.

## Checked

- The server's plan worker opens the existing SSH route and uses the saved
  destination Machine ID. No sender profile accompanies `plan.apply` or
  `plan.changes`. Since ship review, `plan.apply` carries a self-reported
  `sender_machine` and sequence for replay; over your own SSH login that is
  trusted, but a hosted hub (LOO-1188) must take the sender from the signed-in
  connection, or a claimed id with a high sequence makes the hub ignore
  another Machine's pages. The existing SSH login and local socket trust the
  same OS user.
- Requests carry a typed repository ID. The receiving store resolves that
  ID to its checkout, checks an existing record's repository, and checks
  known parent, owner and comment-Task references before writing. The
  foreign-owner test checks refusal across repositories and acceptance of a
  local repository locator. SQL values are bound and table names come from
  the typed record kind and field.
- Unknown field variants fail decoding. The version test selects the side
  to upgrade before any checkout lookup. The writer checks field ownership
  and duplicate fields per record. Tracker-owned records stay out of hub
  writes on tracker-connected repositories.
- The plan types contain planning fields, comments, and authored memory.
  Memory provenance can name its source Session. Session records, transcripts,
  launch environments, and checkout locations have no plan fields. The
  request uses no credential forwarding and request logs record outcomes.
  Authored note and comment text travel as entered.
