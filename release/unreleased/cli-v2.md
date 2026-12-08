Let running Flows reach a checkpoint before upgrading, then continue them with
`lf run <WORK>`. The upgraded CLI rebuilds step commands from the captured Flow.
If an open conversation has a native Flow recipe that still calls root
`--skill-input` or `--output-schema`, reload the recipe before starting another
step.

Upgrade both ends of an SSH route together. Replace root
`lf --machine <machine> …` with `lf on <machine> …`, and put
`--repo <name-or-path>` after the Machine when selecting its checkout.
Locally, use `--cwd <path>` to work in another checkout. Replace the root
`--task` and `--wave` flags with `--work`, `--wt` with `--ws`, and
`--chrome` with `--browser`. Use `--explain` to inspect selection
without launching. Set invocation preferences through `LF_SETTINGS` if a
launch needs to override saved preferences.
