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
