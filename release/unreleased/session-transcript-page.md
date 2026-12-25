Upgrade Loopflow Desktop, Loopflow for iPhone, and `lf` on every Machine
together, and restart any Machine server still running an older build. Machine
server protocol revision 19 nests `conversation` and `content` on transcript
pages (`SessionTranscriptPage`).

Readers of `lf session transcript --json` now receive `{"session_id": "…",
"conversation": null}` before a provider thread exists, and otherwise read
`conversation.harness` (required-nullable), `conversation.agent_session_id`,
`conversation.retention`, `conversation.window`, and `conversation.content`
(`read` with `turns`, or `facts_only` / `unreadable` with `reason` and `facts`)
in place of the former top-level `source_state` and `turns` fields. Cached
transcript tails on iPhone from older builds drop cleanly and reload from the
live stream.
