# Desktop shell execution

New Shell creates execution on the Task's recorded Machine and checkout, in a
terminal that Machine's [holder](../transport/README.md#held-terminals) keeps.
Reconnect reuses that execution; hiding the tab, leaving the workspace and
quitting Desktop detach its view. Close ends the shell and its ordinary jobs.
Undo restores identity and history; it never restarts a command. The shell is
plain: no hooks or steers, and an `lf` typed in it is bare.

`desktop::shells` owns creation receipts, startup resources and Close policy.
The private `lf desktop shell <task> --id <shell>` viewer asks this Machine's
server for the Task's Workspace where the Task runs (`workspace.ls`), then uses
`workspace.shell.start`, `.attach` and `.close`; the server bridges the terminal
back. The held shell is named `<workspace>.<shell>`. It needs no
macOS UI and works on Linux without the app. Swift supplies Desktop's bundled
shell integration. An unreachable Machine never opens a local shell. After a
move, `--close --started-on <machine>` still ends the shell on the Machine that
started it. The viewer carries terminal bytes and Close status; it is not a GUI
action and has no Desktop action-result schema. Exact command inspection
reports a null result schema; public command listings omit the runtime.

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

Tests use the production entry through `transport_tests::desktop_shell_` and
`transport_tests::ssh_shells::`, including no-replay, same-execution recovery,
Close and job settlement. The store's
`returning_viewers_reset_retirement_and_retry_without_a_sweep` covers a returning
passive viewer and a brief return/leave before the next sweep.
See [transport](../transport/README.md#task-shells-and-completed-workspaces)
for the viewer and retirement timing contract.
