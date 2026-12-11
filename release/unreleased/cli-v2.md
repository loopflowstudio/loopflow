Let running Flows reach a checkpoint before upgrading, then continue them with
`lf run <WORK>`. The upgraded CLI rebuilds step commands from the captured Flow.
If an open conversation has a native Flow recipe that still calls root
`--skill-input` or `--output-schema`, reload the recipe before starting another
step.

Upgrade both ends of an SSH route together. Run a command on a saved Machine
with the root `lf --machine <machine> …`. SSH agent forwarding is no longer a
flag: list the Machine in `forward.agent` in your personal config. There is no
root `--repo`; the destination resolves the checkout from the repository's
identity, and `--cwd <path>` names a directory there. Locally, use
`--cwd <path>` to work in another checkout. Replace the root `--task` and
`--wave` flags with `--work` and `--wt` with `--ws`. Root `--chrome` and
`--browser` are gone; Claude Chrome integration is on by default, and `chrome: false` in config turns it off. Use
`--explain` to inspect selection without launching. Set invocation preferences
through `LF_SETTINGS` if a launch needs to override saved preferences.

Find commands, Skills, Flows, and offline guides through `lf help`. Use
`lf help --docs` to list the guides and `lf help <topic> --docs` to read
a guide whose name also names a command.

Update scripts from `lf docs` to `lf help --docs` and replace `lf list`
with `lf help --all`, `lf skill ls`, or `lf flow ls` depending on what they
list. Use `lf skill run <name>` and `lf flow run <name>` for explicit launches,
and `lf flow show <name>` for inspection. Bare `lf <name>` still runs a
definition when no command claims it.

Upgrade Desktop, CLI, and every paired Machine (`laptop` ↔ `mini`) together:
`WorkExecution.watching` is renamed to `WorkExecution.attended` on the wire
(strict deserialization rejects peers still sending `watching` until both sides
upgrade).

Update scripts and habits for the core noun grammar:

- **`lf work`:** `lf attend <WORK>` / `lf unattend <WORK>` replace
  `lf work open`/`close` and `work pin`/`unpin` (`lf work ls --attended`
  replaces `--pinned`). `lf work abandon <WORK> [--children rehome|abandon]`
  replaces `work retire` and `work delete`. `lf work link <ls|add|rm|sync>`
  replaces `work links`, `work link`, `work unlink`, and `work sync <WORK>`;
  use `lf machine hub sync` for bare Hub plan exchange. `lf work diff <WORK>
  --files` replaces `lf work changes`. `lf steer <WORK> <MESSAGE>` replaces
  `lf task comment`. `lf work move <WORK> --to <MACHINE>`
  is canonical (`--machine` stays as an alias). `lf work report`, `lf work
  spend`, and `lf work context` are removed.
- **`lf worktree` (`lf wt`) vs. `lf ws`:** `lf worktree create|ls|path|rm|prune`
  (alias `lf wt`) replaces `lf ws place|ls|path|rm|prune` (`ws switch` and
  multi-Machine placement flags are removed). `lf ws` holds only
  current-checkout delivery (`commit`, `sync`, `publish`, `submit`, `land`).
- **`lf run`:** `lf run show <RUN_ID>` replaces `lf run status`; `lf run ls
  --work <WORK>` uses the universal `--work` filter; `lf run pause <RUN_ID>
  [--stop]` takes `RUN_ID`; `lf run <WORK>` also continues a
  waiting checkpoint (`--generation <N>` or `<RUN_ID>@<N>` fences the exact stop,
  `--decision` picks a loop's move) and a parked standalone Run (`lf run
  <RUN_ID>`). There is no separate answer command and no terminal prompt, and any
  conversation may continue a checkpoint, whoever it is addressed to
  (`lf run resume`, `lf run standalone`, and `lf run continue` are removed;
  run standalone Flows with `lf flow run <flow>` or bare `lf <flow>`).
- **`lf session`:** `lf resume [TARGET]` (`lf session resume`) replaces
  `lf session attach` and never silently moves Work across Machines.
  `lf restart [TARGET] [-a <AGENT>] [--on <HARNESS>]` (`lf session restart`)
  replaces `lf session new` and `lf session switch`. `lf session history` is
  retired: use `lf session ls --finished [--limit N] [--since D]`,
  `lf session show <ID> [--history|--receipts|--final|--input <ID>|--context|--instructions|--transcript]`,
  `lf session search <QUERY>`, `lf session replay`, `lf session export`,
  `lf repo tracker --requests` (was `lf history linear`), and
  `lf machine doctor --retention` (replacing `lf session retention`).
- **Cross-cutting commands:** `lf open`, `lf resume`, `lf steer`, and new
  top-level `lf usage [TARGET]` (replacing `work spend`, `work context`, and
  `session usage`) all accept a single positional Work selector or Session ID;
  `lf open` also takes a `loopflow://` URL. `lf memory budget [--work <W>]` replaces `lf context`, and
  `lf page show <PAGE>` replaces `lf page open <PAGE>`.
- **`lf ready` and `lf machine`:** `lf ready` is top-level (replacing
  `lf machine ready`), printing Machine labels, an `inspect: lf work show <label>`
  hint, and copy-pasteable `lf run` commands (`<work>
  --generation <gen>` here, `<run_id>@<gen>` for another Machine). `lf machine` consolidates to 9 public
  subcommands:
  - `lf machine ls` now includes the local Machine marked `(this machine)`
    (replacing `lf machine self`, and adding the local row to `lf machine ls --json`);
    `lf machine ls --check [label]` replaces `lf machine status`.
  - `lf machine add <label> --label <new>` replaces `lf machine rename`.
  - `lf machine auth [login|logout|ls|forward]` replaces `lf machine login`,
    `logout`, `logins`, and `forward` (`lf login` and `lf logout` elide to top
    level; `auth forward` takes `--work <WORK>` instead of `--task`).
  - `lf machine doctor --prune` replaces `lf machine prune` (bare `lf prune`
    now resolves uniquely to `lf worktree prune`).
  - `lf machine ondemand end <label>` replaces `lf machine end <label>`.
  - `lf config set machine.public <name> --global` / `unset` replaces
    `lf machine public <name|off>`. `~/.lf/config.yaml` is now the single
    declaration for `machine.public`; if a Machine previously set a public name
    only in SQLite, set it again with `lf config set machine.public <name> --global`
    after upgrading.
- **`lf desktop`:** Slims to 11 public subcommands (`ls`, `state`, `actions`,
  `events`, `do <ACTION> [KEY=VAL…]`, `send`, `send-key`, `capture`, `wait`,
  `run`, `files`). Gesture wrappers (`back`, `forward`, `goto`, `next`,
  `previous`, `working-tasks`, `enter`, `zoom`, `focus`, `hide`, `show`,
  `close`, `reopen`, `move`, `resize`, `graph-log`, `browse`, `page-back`,
  `page-forward`, `reload`, `switch`) move to `lf desktop do <action> [KEY=VAL…]`.
  Legacy `lf desktop view`, `dashboard`, and `layout` CLI commands are removed;
  `lf desktop portfolio` moves to `lf config` (`portfolio` and `repo_root`).
- **`lf server`, `lf config`, and `lf repo`:** `lf server status --diagnostics`
  replaces `lf server diagnostics`. `lf repo [--bind <ID> | --relocate <ID>]`
  replaces `lf config repo`. `lf config import`, `retained`, `migrate`, `repo`,
  and `scope` are removed.
- **Removed commands and auto mark:** `lf plan`, `lf eval` (plus `.lf/evals/`
  and the builtin `add-evals` / `eval-judge` skills), `lf graph`, the retired
  CLI alias table, and the hidden `lf work symbols|grep|find|files|file|save`
  CLI commands are removed. `lf work auto on|off` is replaced by
  `lf work update <WORK> --auto on|off [--reason TEXT]` (`--auto on` writes the
  mark without starting a Run; use `lf run <WORK>` to start or continue).
  `--auto off` still disarms any auto-merge Loopflow armed on GitHub, and
  `lf run pause <RUN_ID>` also disarms an armed merge without writing a hold
  mark. Drop `lf plan …` from scripts and shell history: with the command gone,
  that spelling runs the builtin `plan` Flow and starts an agent.
