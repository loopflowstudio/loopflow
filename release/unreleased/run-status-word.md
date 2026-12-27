# Run status labels require protocol revision 46

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Older clients receive `incompatible`. The first live reading
replaces cached reports that lack the new `WorkExecution.status_word` key.

Mobile rows and Agents tiles, Desktop sidebar tooltips and VoiceOver, and
terminal tabs now say **Failed** for a failed Run or CI incident. These Runs
still match the **Stopped** filter. Idle rows show no label (`status_word: null`).
