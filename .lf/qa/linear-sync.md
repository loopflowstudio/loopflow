Read when the change touches Linear sync or planning export.

# Linear sync

The shipped binary has no Linear stand-in endpoint, so Linear sync is checked
on the Machine's own store and Linear. First compare `schema_migrations` in
`~/.lf/loopflow.db` with `rust/loopflow/src/store/migrations/`: only with
identical sets can the branch `lf` open the real store without making the
installed one refuse it. Find held Tasks with a read-only query
(`task_changes.error`, `tasks.completion_error`, `tracker_writeback` in
`lf task show <issue> --json`). Run the installed `lf task sync <issue>` once to
see the failure, then the branch binary, from `~/src/loopflow` with `LF_*`
unset and stdin closed. Each sync sends that Task's queued state and field
edits to Linear: pick recent ones, and leave the rest to the installed pass.
`~/.lf/logs/linear-requests.jsonl` shows each request by `lf_process_id`, and
counting `target` over a day shows reads that never reach a mutation. Linear
can answer a read just after a write with its previous `updatedAt`.

## Private home with real Linear

When the branch carries a migration the live store lacks, use a private home
on real Linear instead. Build with `LOOPFLOW_MIGRATION_ORDER` (see
`server.md`), make `$LF_HOME`, run `lf machine list` there, and start
`lf server run` for it. Clone the repository with `git clone --depth 1
file://…`, then `git remote set-url origin` to the real GitHub URL so it
resolves to the same Team. Hand the home the live access token only: decrypt
`provider_tokens` (provider `linear`, AES-256-GCM, base64 nonce‖ciphertext)
with the Keychain key `security find-generic-password -s
loopflow.provider-token-key -a default -w`, ask Linear `{ viewer { id } }`
for the login, and pipe `{"provider":"linear","login":…,"access_token":…,
"expires_at":…}` into `LF_HOME=<private> lf machine credentials receive`.
The refresh grant stays on the live Machine. The home works until that
token expires (check `expires_at`). Do it in one Python process (`uv run
--no-project --with cryptography python -I`), so the token never prints.

`lf task create '<words>'` there makes a real issue, and its first
delta imports the Team's recently updated issues. `lf wave plan connect
<wave> <Project name>` links an existing Project and reads its inventory.
Check that `tracker_actions` holds nothing unsent before any `lf wave sync`.
`lf task abandon <id>` cancels the probe. Turn on
`logs: {linear_requests: true}` in the private home's `config.yaml` to get
`logs/linear-requests.jsonl`. A note starting with `- ` needs `--notes=<value>`;
Clap reads `--notes '- one'` as a flag.

For a Desktop tick, send `{"kind":"wave.sync","directory":…,"wave":…}`
after `hello` with `client.kind: desktop`. The inventory reruns only when
`tracker_wave_sync.synced_at` is over an hour old. Backdate that stamp to
force it. `HTTPS_PROXY=http://127.0.0.1:9` gives a refused network.
A local listener that accepts and never answers gives a hung one. Both
reach the CLI's own requests, not the server's. A real conflict needs the
local edit queued while offline (hung proxy), a direct `issueUpdate` to Linear,
then `lf task sync <id>` online.

## Rate limits and the drain

A pause lives in `~/.lf/locks/linear-cooldown/<key>` (Home-wide, a bare
epoch-ms deadline; empty means none) and `<key>.op/<Operation>` (one
operation). Every `check` creates the files it reads, so empty ones are
normal. While an installed `lf` holds a Home-wide pause, the branch binary
is held by the same file: copy it aside and remove it to let the branch pass
run, knowing installed processes start sending at once too. The request log
shows which binary sent what only by `lf_process_id` and `command`; the
server's rows have `command: null`.

Any saving branch command (`lf task create '<words>'`) runs one after-save
pass: the saved owner first, then 20 requests oldest-first. `lf task sync
<issue>` drains that one owner now and prints what is still open afterwards
("nothing open" after it just sent everything). `lf task create` prints
"Saved locally; pending Linear sync" whenever Linear is connected, because the
export runs after the answer; read `tasks.issue_identifier` to see when it
arrived. `lf task abandon <id>` cancels a probe's Linear issue.
