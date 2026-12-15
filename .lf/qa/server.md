Read when the change touches the Machine server, private stores or plan replication.

# Private Machine & Server QA

Run destructive or branch-server QA against a disposable `LF_HOME` with inherited `LF_*`/`CLAUDE_CODE*` cleared:

```bash
QA_HOME=$(mktemp -d /tmp/lf-qa.XXXXXX)
env -u LF_HOME -u LF_BIN -u LF_SERVER -u CLAUDECODE LF_HOME="$QA_HOME" target/debug/lf server run &
SERVER_PID=$!
```

- Read the store read-only while the server runs: `sqlite3 "file:$QA_HOME/loopflow.db?mode=ro"`.
- Replacing a binary a live server runs on macOS: `rm` the old binary before copying the new one (overwriting in place triggers SIGKILL / exit 137), then restart the private server.
- Stop `$SERVER_PID` on teardown and verify no test process remains before deleting `$QA_HOME`.

For a first Personal replica cursor, initialize the empty registry with
`LF_HOME="$QA_HOME" target/debug/lf machine ls`. Starting the server alone
leaves the registry absent. Use only a disposable store since selecting a
carrier can replace the saved hub. Follow the handshake in
[`served-launches.md`](served-launches.md) with client kind `machine` and
send `rust/loopflow-execution/tests/fixtures/dto/server/plan_replica.json`
with `operation.action.scope` set to `{"kind":"personal_root","work_id":"6a270ff8-8482-5c54-9ba6-23d2786d9769"}`.
Use a second local connection for `work.show` during refresh.

## Linked Work without a tracker account

Use a fresh Git checkout and disposable Home with no tracker settings or sign-in.
Run `lf machine ls`, then `lf repo` to register the checkout. Use the Machine
handshake above and `plan_apply.json` from the same fixture directory. Set
`operation.scope.work_id` to the ID from `lf repo` and supply these
`operation.records`, replacing `REPO_ID` with that same ID.

```json
[
  {"kind":"work","id":"task_22222222222222222222222222222222","fields":[
    {"field":"parent_id","value":"REPO_ID"},
    {"field":"title","value":"Deliver locally"}]},
  {"kind":"work_link","id":"link_task_22222222222222222222222222222222","fields":[
    {"field":"work_id","value":"task_22222222222222222222222222222222"},
    {"field":"binding","value":{"domain":"tracker","provider":"linear","external_kind":"issue","external_id":"33333333-3333-4333-8333-333333333333"}},
    {"field":"external_identifier","value":"QA-412"}]}
]
```

Set `tracker: linear` in the checkout's `.lf/config.yaml` after the import.
Advance `sender_seq` for each new upload and reuse it for a replay. Inspect
`lf work show QA-412 --json` and `lf repo tracker` while signed out.

## Live Linear

For live Linear QA, use the branch binary to run `lf machine auth login linear` in
the private Home. Give the disposable checkout the real repository's `origin`
URL so it resolves to the same Linear Team. Set `logs: {linear_requests: true}`
in the private Home's `config.yaml` to capture `logs/linear-requests.jsonl`.

## Returning user: the branch on a copy of the live store

```bash
sqlite3 ~/.lf/loopflow.db ".backup $QA_HOME/loopflow.db"
sqlite3 "$QA_HOME/loopflow.db" "DELETE FROM provider_tokens; DELETE FROM planning_peer_routes; DELETE FROM plan_outgoing; DELETE FROM plan_unsent;"
```

The copy carries tracker tokens (decryptable with the login keychain) and routes to your other Machines. Delete both before the first branch command, or a read can reach Linear or peers. The first command migrates the copy, about 3 s for an 800 MB store. Run only reads from a real checkout (`lf work list --named`, `lf work show <area>`, `lf memory list --work <area>`, `lf usage <area>`).
