Let running Flows reach a checkpoint before upgrading, then continue them with
`lf run <WORK>`. The upgraded CLI rebuilds step commands from the captured Flow.
If an open conversation has a native Flow recipe that still calls root
`--skill-input` or `--output-schema`, reload the recipe before starting another
step.
