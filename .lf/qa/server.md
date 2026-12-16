Read when the change touches Machine startup, held verification, private stores or plan replication.

# Private Machine and server QA

Run in Bash with `jq` from a checkout with a debug build. Copy the binary so a rebuild
leaves the running process alone. Use a different private home for each walk.

```bash
QA_ROOT=$(mktemp -d /tmp/lf-qa.XXXXXX)
QA_HOME="$QA_ROOT/machine"
mkdir "$QA_HOME"
cp target/debug/lf "$QA_ROOT/lf"
qa_lf=(env -i HOME="$QA_ROOT" LF_HOME="$QA_HOME" LF_BIN="$QA_ROOT/lf"
       PATH="$QA_ROOT:/usr/bin:/bin" "$QA_ROOT/lf")
```

For a fresh store, create Work in a disposable repository. Omit the hold
command for an ordinary start.

```bash
git init -q -b main "$QA_ROOT/repo"
git -C "$QA_ROOT/repo" -c user.name=QA -c user.email=qa@example.invalid commit -qm first --allow-empty
cd "$QA_ROOT/repo"
"${qa_lf[@]}" work create --title Orchard
"${qa_lf[@]}" server hold
"${qa_lf[@]}" server run &
SERVER_PID=$!
"${qa_lf[@]}" machine doctor
until "${qa_lf[@]}" server status | jq -e '.ready' >/dev/null; do
  kill -0 "$SERVER_PID" || break
  sleep 0.1
done
"${qa_lf[@]}" server status
```

Read the store with `sqlite3 -readonly "$QA_HOME/loopflow.db"`.
Stop with `kill -TERM "$SERVER_PID"` and `wait "$SERVER_PID"`.
`"${qa_lf[@]}" server resume` starts a detached process. Find its PID by
the unique `$QA_ROOT/lf server run` command line and stop it too. Verify
no fixture processes remain before deleting `$QA_ROOT`.

On an ordinary private start, run `"${qa_lf[@]}" machine ls` to initialize the
empty registry for a first Personal replica cursor. Starting the server alone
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
