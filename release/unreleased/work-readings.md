Update the CLI, Machine servers, and Desktop together. Revision 17 carries the
same Work planning fields in create, status, and list. CLI JSON readers can
use `task.title`, `task.status`, `task.ended_at` (Unix seconds), and the
top-level `lifecycle` for execution state. Desktop can still reopen its cached
revision 16 planning rows.

`lf work list` prints the tree. Use `lf work list --named` for named Work,
`lf work create --name` to name a new area, `lf work update --name` to rename
one, and `lf work abandon --children rehome` to end it and lift its open children. Use
`lf work link` for Projects and `lf --work <name> config explain graph` for
the effective Graph.
