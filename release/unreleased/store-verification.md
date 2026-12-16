For a coordinated store upgrade, stop older writers and take a paired
backup of `loopflow.db` and `history.db` on each Machine. Follow the
[cutover verification procedure](https://github.com/loopflowstudio/loopflow/blob/main/docs/dev/cutover-verification.md)
to promote the reviewed candidate with `--hold`. Older builds ignore the
hold. Keep Loopflow Desktop closed until verification passes on both
Machines. Run `lf server resume` on each to start recovery, tracker
delivery and Hub sync.
