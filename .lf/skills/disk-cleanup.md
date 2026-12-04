Run `scripts/disk-cleanup.sh` and wait for exit (30-minute budget; a skipped run means another cleanup holds the lock). Never install or enable a launchd schedule implicitly.

Inspect `~/Library/Logs/loopflow-disk-cleanup.json` (and `~/.lf/logs/disk.log`), verify `dry_run` and timestamps before attributing a receipt to this run, and distinguish measured free-space change (affected by APFS sharing and other processes) from allocated bytes removed. Report remaining shortfall separately from failures.
