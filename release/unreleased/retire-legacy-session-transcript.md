Replace the removed `lf session show <ID> --transcript` with
`lf session transcript <ID>` for local Sessions and collected rental copies.
With `--json`, the command returns one bounded `SessionTranscriptPage`.
Pass `conversation.window.older` to `--before` for earlier pages and threads.
Use `--more <token>` to expand cut text.

For a collected rental Session, scripts can still read `origin_machine_id` and
`collected_at` from `lf usage <ID> --json`. In
`lf session show <ID> --history --json`, the corresponding fields are
`session.origin` and `copied_at`.

Plain-text `lf session show <ID> --history` now prints the newest bounded
transcript page with a `--before` hint when older turns exist. No wire
protocol revision or Desktop/iPhone upgrade is required.
