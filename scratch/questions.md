# Open questions (LOO-1220)

- Q5: Which repository cuts the first maintenance release? Settles whether 3a (commands from the running checkout) holds up against drift, and whether regression coverage by ancestry (N1) is needed.
- Headless choices taken from the concept reviews, each reversible before ship: flag-only (no config key), `stable` unchanged, no `repo.release` wire field; release PR head carries the branch only off the default branch (1a, not uniform 1b); exact `X.Y.Z` below the last tag refused (2a); `status` prints `Last release: <tag> on <branch>` everywhere, `main` included (3a); release config from the main checkout, not the invoking one (review 3, 1a); eight-hex branch digest in maintenance PR heads (review 3, 2a). See `scratch/plan.md` → Model.
- Version refusals fetch the branch and tags so the error names the current release. They stop before hooks, worktree creation, GitHub calls, or pushes.
- Notes preview reads committed context from the selected revision. Writing notes still updates the invoking checkout. Release progress goes to stderr so `run --json` returns one JSON value on stdout.
- The post-sync landing call accepts the release PR base. Ordinary land and submit keep their existing base selection.
