# Update clients and servers together for protocol 79

Update the CLI, Loopflow Desktop, Loopflow Mobile and all connected Machine
servers together. The handshake requires revision 79 on both sides.
No SQLite migration or manual cleanup is required.

Every `WorkExecution` now includes `completion`. In `TaskSnapshot` and
`TaskRuntimeSnapshot` it replaces `completion_pending`. Read
`runtime.completion` in `lf work status <ID> --json`. The value is `null`
or an object with `status` (`waiting` or `failed`), `word` and `sentence`.

At Run end, the queued sentence replaces the end message. Named Work uses
its path name. Run status stays unchanged. Loopflow Desktop keeps the
completion visible in the sidebar, **All Work** and **Brief** after the
Notice expires.
