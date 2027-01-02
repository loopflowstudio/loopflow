Read when the change touches Task checkout cleanup (`lf machine cleanup`, retirement holds) or steer delivery to a missing checkout.

# Checkout cleanup on a private Machine

Use a private `HOME` and `LF_HOME` ([served-launches.md](served-launches.md)) and a
`planning: {provider: git, personal: true}` repository.

```bash
lf work create '<case>' --json                 # keep .task.identifier
lf worktree create --work <id> --name <case>   # checkout under $LF_HOME/workspaces
lf work complete <id>                          # cleanup is due 15 minutes later
lf machine cleanup <id>                        # one pass; prints the hold
```

- A failed removal, with a dangling `.git`: put a file in a `chmod 500`
  subdirectory, then `git worktree remove --force <checkout>` (exit 255).
- A failed pass sets `retry_at`; wait it out before the next pass on that row.
- `lf work abandon` reads PRs: put [gh-standin.py](gh-standin.py) on `PATH` as `gh`.
- A missing checkout under a conversation: run bare `lf` there through
  [pty-drive.py](pty-drive.py), move the directory aside, `lf steer`, send a line.
