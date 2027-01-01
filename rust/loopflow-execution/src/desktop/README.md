# Workspace shells

Desktop's private `lf server shell` relay takes the exact Workspace and Machine
IDs. Only the initial launch sends `--bootstrap`. Reopening a tab attaches to
the same terminal, including in a Workspace without Work.

Mobile resolves the Workspace on the hosting Machine with `workspace.ls`.
The local server routes `workspace.shell.start`, `workspace.shell.attach` and
`workspace.shell.close` to that Machine. Its [holder](../transport/README.md)
keeps the terminal named `<workspace>.<shell>` alive across disconnects.
An unreachable Machine never opens a local shell.

`desktop::shells` records creation once. Start retries return the original
terminal ID without replaying commands. Attach returns a ticket for a live
terminal and reports an ended shell as `not_found`.

Creation accepts a JSON bootstrap with a `script` and relative UTF-8 `files`.
The destination caches resources by payload digest under `shell-resources`.
After literal initial argv finishes, the script sees `LF_SHELL_RESOURCES`,
`SHELL` and terminal identity.

Close and Task retirement end the held terminal and its remaining jobs before
recording `jobs_settled`. A returning shell or Session viewer resets the
checkout cleanup timer. Explicit Close still ends a viewed shell. Rex manages its own shells.

`transport_tests::desktop_shell_` exercises the RPCs, including retries,
reattachment and job settlement. `transport_tests::ssh_shells::` covers
held-terminal viewer reuse over SSH.
