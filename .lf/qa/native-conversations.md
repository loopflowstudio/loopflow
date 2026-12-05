Read when the change wakes idle conversations or opens them natively (Rex).

# Waking idle conversations

Real turns need real logins: keep the account's `HOME` (Claude's Keychain login
and `~/.codex`) and isolate only `LF_HOME`, with the branch `lf` first on `PATH`.
Interactive `-i` launches need no lf account. `lf checkout <task>` itself starts
the Task's primary Claude conversation, which runs one `task-session` turn and
goes idle: that alone is a managed idle conversation. For Codex, `lf task run
<task> -a codex` makes the primary conversation Codex. `lf --task <task> -i -a
codex : …` is a chat: it reports no turns, gets no `session_activity` row and is
never a wake candidate.

Set `TERM=xterm-256color` for a PTY driver started from an agent shell, which
has `TERM=dumb`. Codex's folder-trust dialog ignored every key from the driver
(`\r`, `ESC[13u`, `1`) even then. Trust the repository root by appending
`[projects."<root>"] trust_level = "trusted"` to `~/.codex/config.toml`, the
entry the dialog writes. Back the file up first and restore it afterwards.
Claude's trust dialog defaults to "No, exit": send `ESC [ B`, then Enter. A
repository steer (`lf --repo . steer`) wakes every idle conversation in the
repository and waits on every closed one. A conversation is a wake candidate once
`session_activity.yielded` is 1 and `processes.inbox` (Claude) or
`processes.endpoint` (Codex) is set. Then `lf comment <task> 'Reply only with X'`
and read the reply: Claude's in
`~/.claude/projects/<cwd with / as ->/<thread>.jsonl` (a `queue-operation`
then a `user` cross-session message), Codex's through its app-server
(`thread/turns/list` with `itemsView: full`). A Codex client may sit on an
update dialog; its app-server still runs the turn. Kill the private server's
PID (find it by `LF_HOME` in `ps -E`) to check news recorded while it was down.
`ps` matches `__context-block` in Codex app-server argv: those are hook
declarations, not processes.

Start that private server with `CLAUDECODE`, `CLAUDE_CODE_*` and `AI_AGENT`
unset as well as `LF_*`: from an agent's shell its held Claudes inherit
`CLAUDE_CODE_CHILD_SESSION`, write no `~/.claude/sessions/<pid>.json`, so the
idle wake finds no inbox and skips them silently, and their turns may not reach
the transcript. A fresh repository's main checkout is not trusted, so every
Claude lf starts with `--add-dir <main>` stops on Claude's "Adding a new
directory" dialog and writes no `<pid>.json` until it is answered; trust it once
by running `claude` there and choosing "Yes, I trust this folder".

## A Task conversation hearing its Graph settle

Give the private repository `graph: qa` with three `- cmd: help …` steps and
`default_agent: claude:haiku`, and a bare `origin`. `lf task checkout <task>`
starts the primary Claude; it stops on the `--add-dir` dialog, whose default is
"No, exit" (Enter there exits Claude): attach with `lf resume --task <task>`
in a drained PTY, wait about 15 s for the dialog, send `ESC [ B` then Enter.
Once `yielded` is 1 and `inbox` is set, `lf task run <task>`, then read
`lf session steers <session> --json` (each steer's `delivered_at`) and count
`queue-operation` `enqueue` lines in the Task's transcript: one per wake. A
steer written while the woken turn runs is delivered at its next tool
boundary, with no second enqueue. A command Graph with no interactive step
completes the Task about a second after the run settles, so "Task completed."
arrives as its own steer.

## Step lines over a looping run

A loop needs a deciding skill, so give the private repository
`.lf/graphs/qa.yaml` with `- loop: [- cmd: help task, - decide]` and
`.lf/skills/decide.md` telling the model to run `sleep 25`, then return
iterate on decision pass 1 and advance otherwise: two passes, about a minute.
Set `default_agent: pi:openai/gpt-6.2-sol` (the ChatGPT login serves only the
`gpt-6.2-*` family; OpenCode-billed models answer 402 when its credits are
gone; Pi's Anthropic OAuth may have expired). Each Task completes when its run
settles, so use one Task per scenario.

`lf task checkout <task> [-a claude:haiku]` starts the primary; view it from a
private tmux server (`tmux -L <name> -f /dev/null new-session -d … "env LF_HOME=…
LF_BIN=… PATH=… lf resume --task <task>"`, plus `USER` and `HOME` for Claude)
and read it with `capture-pane -p`. Claude stops on the `--add-dir` dialog:
`send-keys Down`, then `Enter`. Merge `origin/main` into each checkout after
changing the repository's config.

- Pi: lines land in `~/.pi/agent/sessions/<cwd with / as ->/*.jsonl` as
  `custom` entries with `customType: loopflow-step` and a `key`; no `message`
  appears until the settle's `loopflow-steer` pair. Pi's TUI clears tmux
  history: to see the whole log, `resize-window -y 120` and capture again.
  `/quit` then `lf resume --task` mid-run shows each earlier line once.
- Claude: the status line is in the per-launch `--settings` file under
  `$LF_HOME/hook-settings/`; `LF_STEP_LINE` in the provider's environment names
  `$LF_HOME/steps/<agent process>`. Poll `capture-pane` every 6 s: the bar
  moves at Claude's 10 s refresh, so short step ends are skipped. Count
  `queue-operation` `enqueue` lines in the transcript: one, at settle.
- Killing the server's PID mid-run: a client restarts it within a second.
- Killing a run (`kill -9` the `lf task run`, `graph run`, `--batch` and `pi`
  PIDs): recovery relaunches it ("from decide") 60 s later, in the same pass
  that would show `unknown at <step>`, so the ending never appears.

# Starting a stopped conversation

Prepare a Session (`lf -a claude session resume --prepare --json`) and give it
turns with `lf -b steer`; then, with the server running, `lf steer <id> TEXT`
starts it in a held terminal: `pgrep -f 'resume <thread>'`, its reply in the
transcript, the steer `delivered` in `lf session steers <id>`. Each steer starts
its Session once: a second start needs a new steer. For a Task, `lf checkout`
starts the primary conversation; wait for its first turn, kill its Claude, then
`lf steer <task> TEXT`. Killing a Claude before its first turn leaves an
assigned thread Claude never wrote, and every later resume exits with "No
conversation found with session ID". Attach with the PTY viewer
(`lf resume <id>`, answering `ESC[6n`/`ESC[5n`) to see a start that is waiting.
With `LF_BIN` on the branch, `lf checkout` starts that home's server itself
when none runs, so a "server down" scenario ends at the first checkout. Before
restarting, find every server for the home (`ps -E -ww -p <pid>` showing
`LF_HOME=/private/tmp/...`; the macOS path is `/private`): `lf server status`
stays ready while any one of them runs.

# Native conversation opening

Use the private homes above for native servers too. Start Rex with
`rex server run --listen unix://<root>/rex.sock --state-dir <root>/rex-state
--config <root>/empty.lua`; create an empty Lua file first. Every Rex client
command takes `--autostart=false -S unix://<root>/rex.sock`. Never launch a second
Rex app: its preferences share the installed app's cached route. A headless Rex
server can attach and capture real terminals; focus correctly fails without a
capable display client.

Open with `lf open --tab --host rex --server unix://<root>/rex.sock --json`.
Use `rex api call session.list_blocks '{"session_id":"…"}'`, then
`rex block capture -s <session> -b <block>` to read the terminal. To check the
direct default inside Rex, create a `session.new_window` whose terminal command
is `["<branch-lf>","open","--task","<task>"]`; it must stay in that block.

For tmux, start a private server from the cleaned environment
(`tmux -L <name> -f /dev/null new-session -d -s caller -c <repo> "zsh -f"`):
panes inherit the server's environment, so one started from an agent shell
leaks its `LF_*` and `REX_*` into every conversation. `lf open --host tmux`
reads `TMUX` and `TMUX_PANE`, so the caller is a pane: `send-keys` the command
with its output redirected to files and wait for a `.rc` file. Address the
caller by pane ID (`-t %0`): `-t caller` is the session's current window, which
is the conversation once a tab opens. With the real `HOME`, `zsh -f` still puts
`~/.cargo/bin` first, where an old `lf` may sit; name the branch `lf` by path.
Claude needs `USER` to find its Keychain login: under a bare `env -i` it starts
and says "Not logged in". Read the new
window with `capture-pane -p -t <destination>` and its command with
`list-panes -a -F '#{pane_id} #{pane_start_command}'`.

tmux gives a window the `PATH` of the client that asked for it, and nothing
else from that client. Every later `new-window` you run for a caller pane goes
through the cleaned environment too, or the pane gets your shell's `PATH` and
its `lf` is the installed one. To check what a conversation was started with:
`ps -Eww` shows the viewer (`lf session attach`) and the holder, but macOS
hides the environment of a `/bin/sh` stand-in, so have the stand-in write
`env > <file>` and read `PATH` and `TMUX_PANE` there. A provider the holder
already runs is not restarted by an open: type `quit` in its pane first.
`--tab` always adds a view; `--focus` reveals the last one opened and needs an
attached client (`tmux attach` in a PTY you drain), else "no current client".
For `--host tmux` from outside tmux, set `TMUX_TMPDIR` to a private directory
on both the default server and the caller.

To open with a provider missing, give the Machine an empty `HOME` (plus
`CLAUDE_CONFIG_DIR` and `CODEX_HOME` inside it): lf adds `~/.local/bin` and the
other tool directories to every `PATH`, so a bare `PATH` alone hides nothing.
Start `lf server run` yourself from that environment before the first open:
otherwise the open registers the private server under launchd, whose `HOME`
is the account's real one, and the holder finds the real providers. Set
`lf config set agent claude` too: with no preference the only installed
harness is taken, and `/opt/homebrew/bin/opencode` is one.
That works in tmux and Herdr. A Rex terminal runs through `login`, which puts
the account's real `HOME` back, so there the real providers are found; open
with a harness no tool directory holds (`-a pi` when Pi is installed under nvm)
to see a failure. `rex` and `herdr` must be on the cleaned `PATH` themselves
(`ln -s` them into the private `bin`). `--json` on a `--here` open prints the
conversation's terminal bytes before the JSON; use `--tab`.

Rebuilding `lf` under a running private server leaves the server on the old
build's holder: the next open fails with "Holder at … is not answering".
Restart the server after every rebuild. A headless `lf -b steer <id> TEXT` saves the steer while the agent is running.
Move an attached conversation with `lf resume -a
<harness> <id>` in another pane. `lf install server` with a private `LF_HOME`
registers `com.loopflow.server.<hash>` (the hash is in the socket path);
`launchctl print gui/$UID/<label>` shows its environment, `ps eww` of the
holder and provider shows the `PATH` they were given, and `launchctl bootout`
removes it. A killed provider is restarted by the server's recovery, which
registers that job again: stop the conversation's processes, then boot out.
The installation entry gate is found from the OS account, not `HOME` or
`LF_HOME`, and `lf install` takes only published builds: a branch's code
cannot run behind the gate before it is published.

For Herdr, isolate `XDG_CONFIG_HOME` and `XDG_STATE_HOME`, start
`herdr --session qa server`, and set `HERDR_SOCKET_PATH` to
`<config>/herdr/sessions/qa/herdr.sock` in clients. `herdr pane list` and
`herdr pane read <pane> --source visible --format text` show the real destination.
Two simultaneous opens of one prepared Session should create one attachment.
`herdr workspace create --cwd <repo>` makes the calling pane; to act as an agent
tool call from it, set `HERDR_ENV=1`, `HERDR_PANE_ID`, `HERDR_WORKSPACE_ID` and
`LF_AGENT_CALLER` to `{"session_id":…,"origin_exec_id":"<any UUID>"}` of a
Session prepared with `lf session resume --prepare --json`; without
`origin_exec_id` the value is ignored and the open attaches here. Opening
then takes the sibling-tab path. In zsh, kill a PID list with `kill ${=pids}`:
an unquoted variable is not word-split.

To exercise failed-start recovery with real Codex, exit its private sign-in
screen with Ctrl+C, temporarily put invalid TOML in the private Codex config,
and reopen that Session. Capture the retained error tab, restore the config,
then repeat the exact opening command. Check the Session and provider-thread
identity, and capture again after startup settles. Attachment at the sign-in
screen does not establish authenticated conversation behavior. Stop native
servers and their terminal descendants, including detached owners recorded in
the private store.

## A conversation from another Claude account

Claude stamps each transcript with a `session-owner` line naming the stored
login's account and organization (`claudeAiOauth` in the Keychain item
`Claude Code-credentials`, reported by `claude auth status --json` as
`storedLoginOrganizationUuid`). `.claude.json`'s `oauthAccount` can name a
different account; compare hashes, never print the UUIDs. No second login is
needed: start a Task conversation (`lf task checkout`), `/exit` it, rewrite its
transcript's `session-owner` lines with any other account and organization
(another transcript's owner or `oauthAccount`), then `lf resume --task`.
Claude shows "This session belongs to another account" at once. `lf steer`
says it will read the steer when you send a message, and `lf session steers`
keeps it pending. "Copy to … and continue", then Continue, makes the in-place
copy. Look for the new `sessionId` and the old one in `formerNames` in
`~/.claude/sessions/<pid>.json`. The copy's first hook moves `agent_sessions.provider_thread`
(`lf session show` lists a `started` transition within the same agent process).
The waiting steer arrives on the copy.

On Claude 2.1.337, "Don't ask again" for an unrestricted login-to-login move
instead keeps the original conversation ID and records the move in
`approvedAccountMoves`. A subsequent steer should wake that same conversation
and be marked delivered. Exercise this with a disposable Claude config and
transcript so the remembered approval does not change the main login's config.
