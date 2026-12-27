### Sync Work follow-ups and PR merge times

Upgrade the Hub, spokes, Loopflow Desktop, Loopflow Mobile, the CLI, and
connected Machine servers together to plan protocol v6 and server protocol
revision 41 (`x-revision: 41`, `x-min-revision: 41`). Older clients and peers
receive `incompatible` until upgraded.

- Follow-up and revert links (`follows`) now sync on Work records through the
  Hub so `lf work review` and Desktop **Companion → Review** show them on every
  synced Machine.
- `PublishedPullRequest` now carries a required-nullable `merged_at` timestamp
  (Unix seconds when `phase` is `merged`, otherwise `null`). Clients decoding
  `work.review` or planning rows must decode `merged_at`. Open and completed
  landings sort newest merge first across every Machine (falling back to
  completion time for completed Work without a synced merge time).
- Upgrading the store backfills `merged_at` onto merged PR summaries, queues
  existing local `work_follow_ups` links for sync, and converts any
  unacknowledged v5 `pull_request` upload in place (`"merged_at": null`,
  keeping its upload sequence) so offline spokes upgrade without blocking.
