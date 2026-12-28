# Unified harness/model wire format requires protocol revision 48

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 48 requires an exact match; older clients
receive `incompatible` at handshake.

`TranscriptSession` (`session.transcript`) and `SessionSwitchResult`
(`session.restart`) replace `harness` and `model` with a required-nullable
`agent: HarnessModel | null` (`{ harness, model, harness_label, label }`), and
`HarnessModelOption` in `harness.catalog` removes `label` in favor of `id`.

Desktop Chat, Mobile **Agents** working tiles, `lf machine state` and
`lf work show` use one agent name (`{Harness} · {model}`, or `{Harness}`
without an explicit model). Picker rows and compact Chat buttons show the
model ID used in confirmations and receipts.
