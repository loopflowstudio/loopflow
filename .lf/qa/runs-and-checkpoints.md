Read when the change touches Run admission, checkpoints and replies, `machine.state`, `ready.list` or ephemeral Flows.

# Runs and checkpoints on a private Machine

Use the private Machine and git-planning repository from [graph-breakpoints.md](graph-breakpoints.md).
Clear inherited `LF_*`/`CLAUDE_CODE*` in a wrapper so every command lands on the private Home:

```bash
cat > $QA/lf <<EOF
#!/bin/zsh
exec env \$(env | grep -E '^(LF_|CLAUDE_CODE|CLAUDECODE)' | cut -d= -f1 | sed 's/^/-u /') LF_HOME=$QA/home $PWD/target/debug/lf "\$@"
EOF
chmod +x $QA/lf
```

With a private `HOME` too, give it a `.gitconfig` with `user.email`, or claiming a
Work is refused. Keep repository Flows in `.lf/flows/`: a `.lf/graphs/` directory,
even an empty one, takes its place.

An ephemeral Flow of command steps needs no Graph file and no provider:

```bash
$QA/lf work admit <work> --request-id r1 --flow "$(printf -- '- cmd: help work\n- checkpoint: review\n- cmd: help flow\n')"
$QA/lf ready          # prints the `lf run <work> --generation N` command for each checkpoint
$QA/lf run show <run_id>
```

- A Run that reaches its end completes its Work; admit the next Flow on a fresh Task.
- `lf attend` / `unattend` set the Machine-local attended state.
- `--subscribe` ends when stdin closes. Hold it open from a FIFO: `mkfifo $QA/in; sleep 600 > $QA/in &`, then `$QA/lf ready --json --subscribe < $QA/in`.
- `lf run RUN_ID@N` works with the server stopped; a reply launches the next step, so never answer a checkpoint on a copy of the live store.
- The live-store copy ([server.md](server.md)) is where `machine.state` volume shows: ~1,150 Works on an 860 MB store. Read it, never write it.
- A blocking command step needs no provider: `- cmd: work wait <work> --until submitted`. `kill -9` the `lf run` Graph process and that step, then read `lf run show`; start the private server to watch recovery end the attempt and resume. `sqlite3 -readonly` on `run_attempts` shows the one row per process.

For a returning-user check across builds, copy the installed `lf` and the branch
`lf` into separate directories, each still named `lf` (a step refuses another
name), each first on its wrapper's `PATH`. Admit without `-b` on the old one so
the Run parks, then answer it with the new one. A `claude` stand-in on `PATH` that
records stdin, prints `system/init` and `result` lines and drains stdin shows the
exact Skill prompt each step received. The old binary starts its own server; stop
it by PID.
