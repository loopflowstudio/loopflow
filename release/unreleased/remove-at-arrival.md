# Replace `--at-arrival` with `--generation`

Older checkpoint handoffs fail with an unknown-flag error. Run
`lf work show <WORK>` or `lf ready` and copy the command for the checkpoint
you reviewed. Inside its Task checkout you can omit `<WORK>`.

```console
$ lf run API-12 --generation 1 --reason "Keep the retry budget at 3"
Answered continue.
```

Any next step runs in the background. Replaying an answered generation
prints `Already answered <value>.` and leaves later visits waiting.

`--generation` cannot be combined with `--from` or `-b`. You can still jump
with `lf run <WORK> --from <STEP>` or run in batch with `lf -b run <WORK>`.
Neither command checks which visit you reviewed.
