# Shared Run status word requires protocol revision 46

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together to protocol revision 46 (`x-revision: 46`,
`x-min-revision: 46`; clients on revision 45 or earlier receive `incompatible`).

`WorkExecution` adds required-nullable `status_word` (`string | null`; omitting
the key fails decoding) so every surface renders the same Run status word
authored in Rust:

```bash
lf machine state --json \
  | jq '.machines[] | select(.reading.kind != "unreachable") | .reading.value.works[] | {work_id, status, failed, status_word}'
# {"work_id":"task_…","status":"stopped","failed":true,"status_word":"Failed"}
# {"work_id":"task_…","status":"idle","failed":false,"status_word":null}
```

| `status`, `failed` | `status_word` |
|---|---|
| `waiting`, `false` | `"Waiting"` |
| `working`, `false` | `"Working"` |
| `stopped`, `false` | `"Stopped"` |
| `stopped`, `true` | `"Failed"` |
| `idle`, `false` | `null` |

- Mobile Task rows and **Agents** tiles now label failed Runs and CI incidents
  as **Failed** (instead of **Stopped**) and omit a status word while **Idle**.
- Desktop sidebar tooltips/VoiceOver and live terminal tab titles now label
  failed Runs and CI incidents as **Failed** (`· Failed · <Step>`).
- Cached Desktop and Mobile disk snapshots from revision 45 are discarded on
  launch and replaced by the first live reading.
