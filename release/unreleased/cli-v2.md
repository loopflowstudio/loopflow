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
  [--stop]` takes `RUN_ID`; `lf answer <RUN_ID>@<N> <VALUE>` (or `lf run answer
  <RUN_ID> --generation <N> <VALUE>`) answers checkpoints and parked standalone
  Runs (`lf run resume`, `lf run standalone`, and `lf run continue` are removed;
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
