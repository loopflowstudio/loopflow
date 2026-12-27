`lf open --workspace` now opens the repository conversation, top-level Waves
and started Tasks outside Waves. Use `lf open <wave> --workspace` for a Wave
and its started Tasks, or `lf open --scope <repo>/<wave>` from any directory.

Overview tabs open on the calling Machine, including tabs for remote Tasks.
Upgrade the calling Machine first. Older callers still send the retired
`--local-workspace` request to peers and report a failure for an upgraded peer.
