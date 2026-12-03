# LOO-1187 security review

Compared the branch with `a0334b4712`. Followed plan operations through request
decoding, repository selection and SQLite. The Pass 11 review also traced hub
tracker commands, provider credential loading, rental start and give-back, and
live attachment through the SSH jump.

## Pass 11b fixes

- **Daytona's lease reaches ordinary Machine output.** The provider bridge
  embeds its SSH access token in the URI username
  (`rust/loopflow-execution/src/rental/sandbox.py:183`). The hub saves that URI
  as `Machine.route` (`rust/loopflow/src/lf/commands/rental.rs:684`).
  `lf machine list` prints that route and its JSON flattens the same Machine
  (`rust/loopflow/src/lf/commands/machine.rs:361`, `:504`, `:522`).
  Failures on raw rental routes can also quote the URI or SSH stderr
  (`rust/loopflow-execution/src/machine/ssh.rs:188`). The spoke's ProxyJump
  alias and the redacted login probe protect those specific calls. Give the
  hub-side rental a credential-free alias as well and keep the
  token-bearing endpoint in private connection configuration. Extend
  `a_rental_requested_on_the_laptop_is_created_and_recorded_on_the_hub` to
  check that its stand-in lease never appears in Machine listings or connection
  failures.
- **Plan reads and writes also accept the owner-authenticated mobile carrier.**
  `rust/loopflow/src/server/remote.rs:354` starts a session without local
  authority, and `rust/loopflow/src/server/service.rs:2495` accepts
  `plan.apply`, `plan.changes` and `plan.tracker` on it. This is an
  authenticated path. It differs from the SSH access described in the server
  reference and from the local-authority checks on `plan.watch`,
  `plan.replica`, checkout and rental operations. If the same SSH/local
  authority is intended here, enforce it for those three operations and add
  their refusal to the existing mobile carrier tests.

The hub now records a credential-free Daytona alias. The lease and host pins
live in its private SSH configuration. The rental fixture checks text and JSON
Machine listings and failed SSH probes. The mobile carrier fixture verifies
that all three plan operations refuse the connection before reading the store.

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
- Tracker commands quote the command's arguments, check the destination's
  Machine ID, resolve the repository by the shared ID, and use the hub's
  resident settings. The spoke caches tracker readings and needs no tracker
  credential. Rental preparation skips Linear and Asana sign-in.
- Rental mutations run on the named hub, refuse a network-only carrier, and
  use a null request ID so a lease creation is not replayed as a saved request.
  Recovery uses the same hub-side credentials. The bridge reads environment
  inputs or captures Doppler stdout with stderr discarded. It injects the
  selected cloud credentials into the local SDK child. The create payload
  carries hardware, deadlines, the public key and the guardian, with no
  account key. Modal also retains its resident SDK profile fallback.
- The hub verifies the rental's Machine ID and its installed CLI digest.
  Spoke attachment pins host keys read from the hub and writes the alias and
  pins under an owner-only directory. Strict host-key checks apply to the
  jump and destination. Rental alias connections cannot reuse a direct SSH
  master. Pass 8d exercised a real loopback jump and a changed-key refusal.
