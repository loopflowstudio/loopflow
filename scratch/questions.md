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

Ship-review chose `wt` as the command owner, kept B–F, and moved the skill cleanup and local landing removal into this Task. See `ship-review-direction.md`.

- The publication skill is named `review-and-publish` because its extra work is reviewing the diff and syncing before calling `lf publish`. Saved Graphs retain the prompt and step IDs they captured.
- `pr-land` and `pr-submit` leave the builtins. Both invoked the corresponding command after generic review guidance. Review requests are covered in `docs/ops.md`.
- At the start of this pass, the Machine store had 599 captured skill steps named `pr-publish`. No captured steps named either removed skill or used `land --local`.
- When syncing LOO-1229 at `569d56bdfc`, keep this Task's plan, questions, and
  tour. Take its configured scratch documentation in `docs/config.md`; its
  remaining rollout work stays with LOO-1229.
- Captured prompt migration treats `lf pr open` as publication except for the
  recorded instruction to open the review page, which uses `gh pr view --web`.
  It also replaces `lf pr submit` and the short `lf arm` in captured gate text.

Open outside this pass:

- `lf sync <Task ID> --plan` fails: `git rev-list --count LOO-1229..HEAD: unknown revision`. The plan path treats a Task ID as a git revision; the non-plan path resolves it.

From the concept review at `aecb5e880d` (for ship-review):

7. **Should running Tasks follow the installed lf's builtin prompts?** Today a Task keeps last week's copy of every builtin skill; that is why 48 open Tasks hold `lf pr publish`. This pass rewrites the prose by migration (1b). Alternative 1a: capture builtins by name and keep copies only of repository or customized skills — revisits the fixed-Graph constraint; filed as a separate Task if chosen.
8. **Keep `lf submit`?** No stored Graph has run it, but it is the only way to record that a person merges (the board's "your move"); the review recommends keeping it. Alternative: fold it into `lf publish` in a separate Task.

- Keep `--worktree` and `-w` on delivery commands for callers passing a name or path. Resolve the checkout once before preparation so conflict recovery runs there too.
