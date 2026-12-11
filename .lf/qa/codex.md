Read when the change touches how Codex launches or what settings it gets.

# Codex launch settings

For signed-out probes, isolate `CODEX_HOME` and set
`cli_auth_credentials_store = "file"` in its disposable `config.toml`.
Start the branch's `lf -i -a codex : "Reply only with QA_OK"` in a PTY. A PTY
driver must answer Codex's cursor-position query (`ESC[6n`, reply `ESC[1;1R`).
Save the terminal transcript, including sign-in or startup failures.

The private store's `agent_sessions.provider_thread` and joined
`processes.endpoint` identify the launched provider. Read them without changing
rows. Connect a WebSocket over that Unix socket with URI `ws://localhost`, send
`initialize` with `clientInfo` and `capabilities.experimentalApi: true`, then
`initialized`. Real Codex supports `thread/resume` with only `threadId` to read
the tier, and `thread/settings/update` to change `serviceTier`. In the disposable
Loopflow home, save the tier with `lf config set --global codex.service_tier default`,
then reattach with `lf session resume SESSION`. Compare the thread, endpoint,
provider PID and tier before and after. Stop and reap private children.

Unauthenticated Codex can create, fork and configure threads through this API,
but its terminal stops at sign-in. Label these provider API checks; they do not
establish authenticated replies or typed `/new`, `/fork` and `/fast` behavior.

For headless recovery, put the debug `lf` first on `PATH`, unset inherited
`LF_*`, and use a disposable `LF_HOME` and Git repo. Use the installed Codex
login for live replies without copying credentials. Commit a one-step Graph
and its differently named skill before running `lf flow run <name> --batch`.
For a real disconnect, wait for a started turn in the private `history.db`
and kill only that invocation's Codex app-server PID. Leave `RUST_LOG` unset
to collect retry diagnostics in `$LF_HOME/logs/lf.log`. Use
`lf machine auth ls --json` to check refusals in the same private home.
