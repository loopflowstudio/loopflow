# Run status labels require protocol revision 46

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Older clients receive `incompatible`. The first live reading
replaces cached reports that lack the new `WorkExecution.status_word` key.

Mobile rows and Agents tiles, Desktop sidebar tooltips and VoiceOver,
terminal tabs, and `lf work ls` now say **Failed** for a failed Run or CI
incident. These Runs still match `--state stopped` and the **Stopped** filter.
Idle rows show no label. Use `--state idle` to find them and
`execution.status_word` in `--json` to distinguish failures from other stops.
