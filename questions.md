# Open questions (8b004d)

- `memory.ls` requires `work_id` (assumed). Across-repository listing stays
  CLI-only since no served client uses it. Reversible: make it `Option<WorkId>`
  if Desktop wants a repository-wide view for the repository Work. Today the
  repository Work's sheet shows root notes only, while its empty-state copy
  ("No notes in this repository.") was written for the null case.
- `repository` plus `work_id` on `memory.ls`/`memory.add` is redundant (the Work
  names its repository). Kept for symmetry with #2394 writes, page grants, and
  peer routing; the server refuses mismatches with `invalid`. Open question: should
  the Work ID alone be enough once the rest of `memory.*` follows?
- `Read::argv` for `memory.ls` assumes `lf --work <id> memory ls` resolves from
  any cwd. If it doesn't, the equivalence test runs from the checkout.
