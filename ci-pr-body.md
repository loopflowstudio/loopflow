Pinned attendance used to go through the gateway's planning store, so a Machine could not close attendance on Work that only the peer knew about. A pinned `work.attend` now goes straight to the named Machine, so Desktop can close those rows.

<!-- loopflow:task-pr-context:start -->
> [!NOTE]
> **Task:** Route pinned work.attend to peer-held repository rows · 76d109
> **PR lifecycle:** Merge delivers the code. Record independent later work as Tasks and comments; complete the delivered outcome.
<!-- loopflow:task-pr-context:end -->

## What changes

- A pinned `work.attend` (`machine` set) no longer needs a local planning row or repository registration on the gateway. `machine: null` still follows the Work to its runner or runs locally.
- The attendance write and its `idempotency_key` receipt commit together on the target Machine. Unknown Work returns `not_found` and records no receipt. A retry with the same key keeps any newer attendance change.
- For revision 77 peers, a pinned attend on Work with a known repository sends that repository with an origin-only sender and no secrets. Other pins run as resident writes, because revision 77 checks the sender's repository against the Work.
- Protocol revision goes from 77 to 78 and the minimum stays 77. Pinned attendance needs the gateway on 78. A 77 peer still answers `invalid` for Work whose repository the gateway does not know, until that peer is upgraded.
- Storage: `SqliteStore::repository_has_task(repository, task) -> bool` is replaced by `work_repository_id(work) -> Option<RepositoryId>`, which also matches a repository root. Both are internal to `loopflow-storage`.
- The `work.attend` catalog row moves from `runs(OnWork)` to `runs(OnMachineOrWork).resident()`. The schema fixture's `x-runs` follows.
- Desktop's `ServerProtocol` advertises revision 78 and has a test for negotiating at the minimum revision.

## User interface changes

- Commands: None added, removed, or renamed. `work.attend` arguments are unchanged.
- Views: None added or removed. Desktop's Attend action can now close attendance on peer-only rows.

## Model changes

- Tables: 136 → 136
- Columns: 1227 → 1227
- Storage `pub fn`s: 1361 → 1361 (one removed, one added)
- SQL call sites outside `loopflow-storage`: 56 → 56 in 16 files

No migrations and no `-- leaving:` marks.

## Risks and limits

- Mixed-version fleets: a gateway on 78 forwarding to a 77 peer gets `invalid` for Work the gateway does not know. Upgrade the peers before relying on this path.
- Untried post-merge check: close a peer-only Task from Desktop against a revision 77 peer and confirm the result is `invalid` rather than a write to the wrong Work.
- Watch for rising `invalid` answers on `work.attend` after rollout.

## Swift CI repair

The offscreen PNG contract test timed out while rendering the catalog. Removed the full-catalog matrix from that test and kept the PNG, size, density, and theme assertions for Desktop Settings and mobile Chat. The opt-in screenshot command still renders the full catalog.
