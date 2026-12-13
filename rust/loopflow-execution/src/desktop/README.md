# Desktop shell execution

New Shell creates execution on the Task's recorded Machine and checkout, in a
terminal that Machine's [holder](../transport/README.md) keeps.
Reconnect reuses that execution; hiding the tab, leaving the workspace and
quitting the client detach its view. Close ends the shell and its ordinary jobs.
Undo restores identity and history; it never restarts a command. The shell is
plain: no hooks or steers, and an `lf` typed in it is bare.

`desktop::shells` owns creation receipts, startup resources and Close policy
behind the server RPCs (`workspace.shell.start`, `workspace.shell.attach` and
`workspace.shell.close`), used by Mobile and Task retirement. Clients resolve
the Task's Workspace on the hosting Machine (`workspace.ls`) and call those
RPCs directly; the server routes to the hosting Machine and bridges the
terminal back. The held shell is named `<workspace>.<shell>`. It needs no
macOS UI and works on Linux without the app. An unreachable Machine never opens
a local shell.

Creation accepts a JSON bootstrap with a `script` and relative UTF-8 `files`.
The destination caches resources by payload digest under `shell-resources`.
After literal initial argv finishes, the script sees `LF_SHELL_RESOURCES`,
`SHELL` and terminal identity. Reattachment ignores all creation inputs.

Task cleanup owns completion, absence and Git cleanup policy. Close and Task
cleanup end a shell the same way: the server sends its held terminal a close
notice and kills what the shell left in its OS session, then records
`jobs_settled` on the receipt. Renewed Session viewing resets checkout cleanup
before the next pass.
Shell tabs add no checkout hold, and Rex shells never enter Desktop's execution
receipts.

Tests exercise `ServerOperation::WorkspaceShell{Start,Attach,Close}` directly
through `transport_tests::desktop_shell_` (including no-replay, same-execution
recovery, Close and job settlement), while `transport_tests::ssh_shells::`
covers held-terminal viewer reuse over SSH. The store's
`returning_viewers_reset_retirement_and_retry_without_a_sweep` covers a returning
passive viewer and a brief return/leave before the next sweep.
See [transport](../transport/README.md) for the holder and retirement timing
contract.
