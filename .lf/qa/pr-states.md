Read when the change touches PR publication, queued completion or what merge state does to Work.

# PR states on a private Machine

Use the wrapper from [runs-and-checkpoints.md](runs-and-checkpoints.md), with a private `HOME` and
`PATH=$QA/bin:$PATH`. Keep GitHub in the remote URL and local on disk:

```bash
git init -q --bare $QA/origin.git
git config url."$QA/origin.git".insteadOf https://github.com/qa/demo.git
git remote add origin https://github.com/qa/demo.git
```

`$QA/bin/gh` needs only `pr create` (print a PR URL), `pr view`, `pr list` (`[]`) and `api`
(`merged`, `state`, `number`, `html_url`, `head.sha`). Switch states from a file it reads.
Then `lf work create`, `lf worktree create --work <name>`, commit, `lf ws publish`.

- Open PR: `lf work complete` queues. Merged: the next `lf work complete` finishes it.
- Still publishing: make `pr create` exit 1, publish, then complete.
- Unreachable GitHub: fail `api`/`pr` but not `--version` or `auth`, or lf reports `gh` missing.
- Closing a PR marks it abandoned in the store. Use a fresh Work to test merge afterwards.
