# Remove `--at-arrival` in favor of `--generation`

Checkpoint replies from Task conversations now use the same
`lf run <WORK> --generation <N>` command printed by `lf ready`, `lf work show`,
and parent notices. Inside a Task checkout, `lf run --generation <N>` also
works without repeating `<WORK>`.

```console
$ lf run API-12 --generation 1 --reason "Keep the retry budget at 3"
Answered continue.
```

An accepted reply prints `Answered <value>.` Any next step runs in the
background. Check `lf work show <WORK>` for the new position. Replaying an
answered generation prints `Already answered <value>.` and leaves any later
visit waiting.

## Removed forms

- `lf run --at-arrival <ID>` is removed. Checkpoint handoff steers saved before
  upgrading still name `--at-arrival` and fail with an unknown-flag error. Run
  `lf work show <WORK>` to get the working `--generation` command.
- Fenced jump (`--at-arrival <ID> --from <STEP>`) and fenced batch
  (`lf -b run --at-arrival <ID>`) have no fenced successor (`--generation`
  conflicts with `--from` and refuses `-b`). Use unfenced
  `lf run <WORK> --from <STEP>` or `lf -b run <WORK>` when you need those.
