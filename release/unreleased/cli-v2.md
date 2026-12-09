Let running Flows reach a checkpoint before upgrading, then continue them with
`lf run <WORK>`. The upgraded CLI rebuilds step commands from the captured Flow.
If an open conversation has a native Flow recipe that still calls root
`--skill-input` or `--output-schema`, reload the recipe before starting another
step.

Upgrade both ends of an SSH route together. Run a command on a saved Machine
with the root `lf --machine <machine> …`. SSH agent forwarding is no longer a
flag: list the Machine in `forward.agent` in your personal config. There is no
root `--repo`; the destination resolves the checkout from the repository's
identity, and `--cwd <path>` names a directory there. Locally, use
`--cwd <path>` to work in another checkout. Replace the root `--task` and
`--wave` flags with `--work` and `--wt` with `--ws`. Root `--chrome` and
`--browser` are gone; Claude Chrome integration is on by default, and `chrome: false` in config turns it off. Use
`--explain` to inspect selection without launching. Set invocation preferences
through `LF_SETTINGS` if a launch needs to override saved preferences.

Find commands, Skills, Flows, and offline guides through `lf help`. Use
`lf help --docs` to list the guides and `lf help <topic> --docs` to read
a guide whose name also names a command.

Update scripts from `lf docs` to `lf help --docs` and replace `lf list`
with `lf help --all`, `lf skill ls`, or `lf flow ls` depending on what they
list. Use `lf skill run <name>` and `lf flow run <name>` for explicit launches,
and `lf flow show <name>` for inspection. Bare `lf <name>` still runs a
definition when no command claims it.
