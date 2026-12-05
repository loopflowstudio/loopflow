# Client API Server

Authoritative operation schemas and wire examples live in `lf server describe --json`
(`tests/fixtures/dto/server_schema.json`, verified by `ServerProtocolTests`).

## Quick commands

```bash
lf server status
lf server describe --json
nc -U ~/.lf/machine.sock
```

## Process & supervision model

- One resident server per Machine (`~/.lf/machine.sock`); `machine.sock` stays stable across upgrades.
- macOS: SMAppService (`com.loopflow.server.plist`); Linux: systemd; private `LF_HOME` servers exit after 10 min idle.
- Terminal holders (`lf holder run`) run providers directly and outlive server
  restarts and upgrades. The server resolves the Session under its launch lock
  and keeps the data needed to settle its exit.

## Client contract invariants

- `session.open` sends startup updates as `progress` frames with the
  request ID, followed by a terminal ID or typed error. Repeating the same
  launch request recovers its terminal ID. The optional `settings` YAML mapping
  applies to the start this open causes. Every start uses the owning Machine
  server's environment.
- Never auto-retry `outcome_unknown` writes; distinguish creation receipts from transport IDs.
- Event sequence numbers are connection-local with no replay cursor: on a gap or reconnect, fetch a fresh baseline (`resume: null`).
- `select` is rejected on writes; local-only operations (`page.url`, `mobile.*`) are refused on remote/loopback carriers; routed operations never fall back locally.
- Loopback HTTP enforces `Host`/`Origin`/CSP/`no-store` and constant-time token comparison.
- iOS Simulator same-device pairing requires opt-in (`touch ~/.lf/mobile-same-device`).

## Claude conversation boundaries

A Claude hook can follow an in-place copy only when the Session’s live Claude
process record confirms the new conversation ID. The selection, transition
history and resume reference move together. Prompt, tool and compact hooks can
also follow without a server. Stop hooks leave turn-end recording to the server.
