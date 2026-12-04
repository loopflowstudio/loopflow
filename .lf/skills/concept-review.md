---
extends: builtin
---
## Keeping the page current

**Rewrite the whole page when answers or code change.** Don't append quotes onto
an older draft or patch one section: replace every superseded table row,
preview, proposal and answered question so the page matches current `HEAD` and
shows only what is still open. Say plainly what has already been built and
committed versus what still waits for a decision.

**Write each question so it can be answered without the code.** Say what a
person would see or do under each option, in product words, and why it
matters. If a question is answered "explain" or "i dont understand", it was
written for whoever wrote the code: rewrite it before asking anything else.

## Scope

Check that cases like old records, nesting or two Machines holding the same
record occur in practice before asking someone to decide them.

Group CLI verbs by what lf manages. Cover the ordinary actions within that
group. For example, publish the worktree with `lf wt publish` and read PR
reviews directly with `gh`.
