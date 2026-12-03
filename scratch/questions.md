# LOO-1225: choices to confirm at ship-review

Public command names — hard to reverse once docs and other repositories' Graphs follow them. Taken headless on the concept review's recommendation; see `## Choices made for review` in `plan.md`.

1. **No `pr` group** — `lf publish`, `lf submit`, `lf land` are the only spellings; `lf pr …` is unknown. Alternative: keep `lf pr` with three verbs.
2. **Bare `lf land` delivers** (watch, ci-fix, merge); `lf land --no-wait` arms and returns; `--wait-and-fix` is removed and builtin Graphs say `cmd: land`. Alternative: bare arms and returns, `--wait-and-fix` waits — but nothing observes a bare landing once reconcile goes.
3. **No `--draft`.** Alternative: `lf publish --draft`.
4. **Remove `pr.publish` / `pr.submit` / `pr.land` too** (nothing sends them; removals only, `REVISION` 12, `MIN_REVISION` 10). Alternatives: keep under `pr.*`, or rename to match the CLI.
6. **Rewrite stored `land --wait-and-fix` Graph steps in this Task's migration** (41 open Tasks here). Alternatives: hidden no-op `--wait-and-fix`; or leave them to fail at landing.
5. **Delete `lf pr reconcile`**; `lf task complete` reads GitHub fresh.

Reversible, taken without asking:

- Delete the Graph runner's non-waiting-land handoff (`graph.rs`, `pending_landing_at`) instead of keeping a `Waiting` outcome nothing resumes.
- Refresh GitHub on completion after publication has started. An unpublished working row stays local, and a recorded publishing intent without a GitHub number uses the existing branch lookup.

- Keep the retired `pr` group from resolving as a prefix of commands such as
  `prune`. Other command abbreviations keep the same lookup.
- Rewrite only captured `land` arguments and their saved positions, including
  inside XOR paths. Other commands can use `--wait-and-fix` as literal text.

- Rename the unmerged migration to cover the identity cache and captured
  landing steps. The Machine store applies only merged migrations.
- Keep the delivery branch's ready `lf publish` and the scratch branch's
  draft-only CI deferral. Use `gh pr ready --undo` to defer the matrix.
  Older branches with committed notes need `lf scratch clear` before
  `lf publish` to pass the legacy scratch check.

Open, from the review at `1cdeda325d` (not decided here):

- Delivery skill names: `pr-publish`/`pr-submit`/`pr-land` keep the retired prefix. Recommended: decide names and whether `pr-land`/`pr-submit` survive in one Task after LOO-1229. Alternatives: rename now (another stored-Graph rewrite for `pr-publish`), or leave them.
- `lf land --local`: keep if used; otherwise file its removal.
