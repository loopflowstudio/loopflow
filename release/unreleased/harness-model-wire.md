# Unified harness/model wire format requires protocol revision 47

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Protocol revision 47 requires an exact match; older clients
receive `incompatible` at handshake.

`TranscriptSession` (`session.transcript`) and `SessionSwitchResult`
(`session.restart`) replace `harness` and `model` with a required-nullable
`agent: HarnessModel | null` (`{ harness, model, harness_label, label }`), and
`HarnessModelOption` in `harness.catalog` removes `label` in favor of `id`.

Every surface now prints the same canonical agent name (`{Harness} · {model}`,
or `{Harness}` when using the harness default): Desktop's Harness & Model
trigger, picker rows, confirmations, and receipts; Mobile **Agents** working
tiles; and plain-text `lf machine state` and `lf work show`.
