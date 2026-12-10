Read when the change rewrites what a builtin Skill tells a worker to do.

Run the Skill for real on a disposable repository with problems planted in it,
then check commits, the plan, the page and the `gh` log rather than the answer.

- `cargo build -p loopflow --bin lf`. Under a short `/tmp` directory: `bin/lf`
  linked to that build, `bin/gh` copied from `.lf/qa/gh-standin.py`, a bare
  `origin`, a clone, and a private `LF_HOME`. Keep `HOME` so the harness stays
  logged in.
- Unset `LF_*`, `LOOPFLOW_*` and `CLAUDE*`; export `GH_QA_STATE`, and set
  `ZDOTDIR` to a directory whose `.zshrc` puts `bin` first on `PATH`, or the
  worker's shell can find the installed `lf` and real `gh`.
- `lf -b -a <harness> skill run <name> < /dev/null`. A private `LF_HOME` has no
  default agent, so a nested `lf publish` asks the worker to pass `-a` or copy.
- With no viewer, `lf page open` only prints. The stand-in has no `pr checks`,
  so CI status reads as unknown.
- Run it a second time to see that a settled branch is left alone.
- `pgrep -f '<dir>/bin/lf server run'` and stop those PIDs.
