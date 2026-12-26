Replace `lf session show <ID> --transcript` (and `--transcript --json`) in
scripts and habits with `lf session transcript <ID>` (and `--json`). The
retired `--transcript` flag is removed, and `lf session transcript <ID>` now
reads collected rental copies as well as local Sessions through the single
bounded `SessionTranscriptPage` contract (`--before <older>` walks earlier
pages and threads, `--more <token>` expands cut text).

Scripts that previously read `origin_machine_id` or `collected_at` from
`lf session show <ID> --transcript --json` on a collected rental Session should
read them from `lf session show <ID> --history --json`, `lf usage <ID> --json`,
or `lf session search --json`. Plain-text `lf session show <ID> --history` now
prints the newest bounded transcript page with a `--before` hint when older
turns exist. No wire protocol revision or Desktop/iPhone upgrade is required.
