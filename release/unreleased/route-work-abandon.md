### Abandon runs on the Machine holding your claim

`lf abandon`, `lf work abandon`, and `work.abandon` now check for live work
and attempt checkout, branch, and PR cleanup on the Machine holding your
claim. If you have no claim, Abandon still runs locally.

If that Machine is unreachable, Abandon no longer cancels the plan locally.
The server returns `unavailable` and neither Machine writes anything. Bring
the Machine online and retry. If a personal Machine is gone for good, run
`lf machine rm <machine>` and retry on your hub (or here if you use none). If
the dead Machine was the hub, run `lf machine hub --clear` first.

Protocol revision 83 stays compatible with revision 82 clients and peers; no
database migration is required.
