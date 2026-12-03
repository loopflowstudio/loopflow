Read when the change touches `lf repo release` (run, check, notes, status, publish) or its hooks.

# Releases against a local origin

No real GitHub repository is needed: a bare origin plus a stand-in `gh` on
PATH reaches the whole `run` path (PR, auto-merge, candidate workflow, tag,
draft, publish, `--latest=false`). The stand-ins keep their GitHub state as
files in `$QA_STATE`, so a scenario is set up or inspected with `ls`/`cat`.

```bash
Q=/tmp/lf-qa-1220; mkdir -p $Q/bin
cp .lf/qa/release-gh-standin.sh $Q/bin/gh
cp .lf/qa/release-notes-standin.sh $Q/bin/lf      # writes '# v<version>' notes
cp .lf/qa/release-demo-repo.sh $Q/setup.sh; cp .lf/qa/release-lf.sh $Q/lfq
chmod +x $Q/bin/* $Q/setup.sh $Q/lfq
$Q/setup.sh                                       # v0.5.2, release/v0.5 + fix, main at v0.6.0 + 1
export QA_LF=$PWD/target/debug/lf
$Q/lfq repo release run patch --branch release/v0.5
QA_CWD=$Q/task-wt $Q/lfq repo release …          # launch from a linked checkout
```

`setup.sh` resets everything; edit `$Q` in both scripts for another path.
Hooks append to `$QA_STATE/hooks.log` with `LF_RELEASE_BRANCH` and the
commit they ran on.

Steering a scenario through the stand-in `gh`:
- `: > $QA_STATE/fail-merge-once` — `gh pr merge` fails once (an interrupted run; the next run resumes the PR).
- `: > $QA_STATE/candidate-fail` — the candidate workflow concludes `failure`. To retry, remove `candidate-fail`, `candidate-failed` and `candidate-commit`.
- `$QA_STATE/open-pr-<head with / as _>` — JSON `gh pr list --head <head>` returns, e.g. an open PR on another branch at the same version.
- `$QA_STATE/latest` — the tag GitHub calls Latest; `release-edits` logs every `gh release edit`.

The stand-in must answer the `LoopflowPrMergeRequestEvents` timeline query
(resume reads it) or the resume fails with "failed to parse PR timeline".
It ignores `-q`, so `gh pr view --json url -q .url` prints the whole PR JSON
into the run's output; that blob is the stand-in, not `lf`.
