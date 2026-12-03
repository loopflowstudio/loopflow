# Scratch rollout notes

- The resolver rejects symlink components so the ignore file and transferred
  bytes refer to the same checkout subtree.
- An existing untracked ignore file keeps its rules and gets a final `*`
  rule. An existing tracked ignore file can supply that rule itself.
- The build needed `LOOPFLOW_MIGRATION_ORDER` in this shallow worktree.
  `target/checkout-migration-order.txt` holds the 49 slugs in first-parent
  order at base `03907e4313`, with the 29 packaged slugs as its prefix.
  Recheck coverage if sync changes the base.
