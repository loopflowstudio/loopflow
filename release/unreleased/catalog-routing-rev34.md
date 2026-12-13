Update Loopflow Desktop, Loopflow Mobile, the CLI, and Machine servers together.
Protocol revision 34 requires an exact match. Earlier clients receive
`incompatible`. Desktop can replay saved creations from revisions 32 and 33.

SSH peers now send `repository` on `peer_read` and `peer_subscribe`. Only
writes use `peer_request` with `sender`. Run controls, auto mode, and ownership
changes open a fresh SSH connection to check reachability before sending.

If you consume `lf server describe --json`, handle two new `x-runs` values,
`on_machine_or_work` and `on_steer_target`. Session draft and reading handoff
operations now use `on_pinned_work`.
