# Prune incident

- Treat “get `lf wt prune --all` working again safely” as restoring the command, not deleting all eligible live Loopflow checkouts. Run the live command with `--dry-run` and exercise actual deletion in an isolated repository. Leave the installed CLI and live database in place.

- Treat the 5whys follow-up as diagnosis and a repair design. Test recovery only on disposable SQLite copies and leave production changes to the follow-up.

- Treat the launch-plan request as an execution decision. This checkout has no attached Task and no request to publish or start managed work, so keep the verified prune diff here and write handoff briefs in `plan.md` without filing or launching them.
