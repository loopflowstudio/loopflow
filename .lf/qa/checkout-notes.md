Read when the change touches `.lf/scratch/`, the `/.lf/scratch/` exclude rule or how notes travel with a Task.

# Checkout notes

The rule lives in the clone's shared `info/exclude`, not in the checkout:
read `$(git rev-parse --git-common-dir)/info/exclude`. A Task checkout's
`.git` is a file pointing at the clone, so `.git/info/exclude` there does not
exist. `git check-ignore -v .lf/scratch/<note>` names the file and line that
ignores it.

Make the repository track an ordinary `scratch/catalog.md`, then in the Task
checkout write notes, edit that file, add `scratch/new.md` and
`sub/scratch/new.md`, and run raw `git add -A`. Only the project files stage;
`git status --ignored` lists the notes as `!!`.

To see a clone lf has never touched gain the rule, `git clone` the origin
fresh, write `.lf/scratch/<name>.page.html` and run `lf page build` on it.
Plain `git worktree add` from a clone that has the rule inherits it.

`lf task grep` searches literal text, not a pattern. For the move round trip,
use the stand-in `ssh` in `machine-moves.md`; give the stand-in `claude` an
`auth` answer and set `default_agent: claude` in the committed
`.lf/config.yaml`. macOS has no `timeout` command.

## Remote backup (`refs/lf/scratch/<branch>`)

Check backup refs with `git ls-remote origin 'refs/lf/scratch/*'` and
`git for-each-ref refs/lf/scratch/`. `git branch -r` and `git config --get-all
remote.origin.fetch` stay untouched.

Against a bare `origin`, enable backup with
`lf set scratch.backup true`, write `.lf/scratch/plan.md`,
push with `lf commit` (or `lf sync` / `lf publish`), and verify that
`git diff main...<branch>` and `git status --porcelain` omit `.lf/scratch/`.
Remove the local checkout with `git worktree remove --force <path>` and its
local branch with `git branch -D <branch>`. Clear the cached backup with
`git update-ref -d refs/lf/scratch/<branch>` so placement reads origin.
Re-place with `lf wt create <name>` or `lf task checkout <ID>` to confirm
`plan.md` returns. Edit the restored note and rerun placement to confirm
the edit stays in the checkout.

Install a `pre-receive` hook in the bare `origin` that rejects
`refs/lf/scratch/*` to confirm the branch push still exits 0 and advances the
branch while `$LF_HOME/logs/lf.log` records one warning. Retiring the checkout
with `lf wt delete` or Task cleanup deletes the remote ref even if the branch
head is already gone. A merged, still-open Task keeps its ref until retirement.

`lf wt create <name>` names the branch from Git `user.name`
(`qa/feat-off`), so a second clone standing in for another Machine needs the
same `user.name` to place the same branch. `lf wt create` fetches
`origin main` first and fails when origin is unreachable, notes or not.
`lf task abandon` deletes branches and refs only for a Task with a PR; a
PR-less Task keeps its checkout, branch and scratch ref (`lf wt delete`
removes them). Write settings nested (`scratch: {backup: true}`): a dotted
YAML key is skipped as unknown.
