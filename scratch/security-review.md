# LOO-1183 steer receipt

A Session rename can store escape characters and Unicode line separators.
The receipt escapes the stored title in `Role::label` before composing
`delivery.sessions[].sentence` and `delivery.sentence`. The same projection
escapes role names and fallback identifiers. The CLI prints the owner
Machine's sentence and the JSON encoder serializes that same string.

The starting-worker query looks up the saved Task, its latest open Graph step,
and the Session's current capture. The existing `scopes` check still decides
which candidates can appear. The query binds the steer and Session IDs as
parameters. The local server admits same-UID callers on its Unix socket, and
forwarded Task writes use the owner Machine's repository and sender identity.

The receipt regression uses stored LF, ESC, C1 CSI, a Unicode line separator,
and quotes in a title. The CLI probe renames a live Session with the controls
accepted by the rename command and checks the text and JSON receipts.
