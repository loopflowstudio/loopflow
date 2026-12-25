Update Loopflow Desktop, Loopflow Mobile, the CLI, and Machine servers together
to protocol revision 36. Rebuild existing review pages with `lf page build`.

`config.scope` now reports `editable` for each file. Keep shared defaults in
`.lf/config.yaml` under Git review. Personal edits and moves from a Wave to
repository settings stay in `.lf/config.local.yaml`. If an earlier build
interrupted a move between files, review both declarations manually. Loopflow
leaves them in place and no longer resumes the move.
