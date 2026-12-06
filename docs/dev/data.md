# Data & Persistence

## State vs history split

- `loopflow.db` holds state needed to act now; `history.db` holds append-heavy logs read later, on its own write lock. Deleting `history.db` never breaks running Graphs or Session lists; history write failure degrades to a recording gap.
- The [schema rewrite inventory](schema-inventory.md) maps tables in both stores
  to their target writers and records what must survive each cutover.

## Admission & seam boundaries

- Agent admission requires a writable store and publishes reservation before spawn; file publication and SQLite commit are separate crash boundaries.
- Unpublished reservation is not a launch; absent receipt does not prove no provider started.
- No cross-system transactions across SQLite, filesystem, Git, Linear, GitHub, and providers: use the smallest proving boundary and record uncertainty at each seam.
- Query plans and write-lock discipline are enforced by `store::query_plans::` and `assert_no_empty_writes` tests.
