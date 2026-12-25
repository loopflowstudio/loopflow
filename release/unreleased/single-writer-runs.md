Update Loopflow Desktop, Loopflow Mobile, the CLI, and connected Machine
servers together to protocol revision 36; older clients receive `incompatible`.

A Graph still running under the previous `lf` when you upgrade finishes the
step it is on, but steps it starts afterwards are not recorded. Let running
Graphs reach a checkpoint (or stop them) before upgrading, then continue them
with `lf run <WORK>`.

Work parked at a breakpoint carries over. `lf task reply` and `lf work reply`
are removed; run `lf ready` and use the `lf run` command it prints:

- Locally: `lf run <label> --generation <N>` (or `lf run <step_id> --generation <N>`
  when more than one local checkpoint shares that generation).
- On another Machine: `lf run <run_id>@<N>`. If legacy history has more than
  one checkpoint at that generation on a peer, `lf run` refuses and prints
  `lf run <STEP_ID> --generation <N> --work <WORK>`; pass `--work <WORK>`
  whenever addressing a remote step ID directly from `lf run show`.

Upgrade every Machine that copies Session inputs from another. Until both ends
run this release, a captured input copied between them can appear twice.
