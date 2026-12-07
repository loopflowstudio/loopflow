# OSC 7577 Program Resume Protocol (`lf` emit first; held-terminal consume waits on a decision)

Implements [Program Resume Protocol (OSC 7577) rev 0.6](https://www.superlogical.com/rex/docs/build/program-resume). `lf` emits authenticated OSC 7577 reports to 7577-capable outer terminals (Rex, Herdr) so a pane showing a Loopflow Session comes back after the terminal restarts. The consume half (holder + Machine server verify reports from held terminals and restore from them) is designed below but **does not start until question 1 in `.lf/scratch/questions.md` is answered**; the concept review (`.lf/scratch/concept-review.html`) found it places the protocol on held Sessions, whose launch Loopflow already owns.

## Outcome & demo

**Outcome (Passes 1–2, buildable now):**
Running an interactive Loopflow Session (`lf`, `lf <skill>`, `lf session attach` / `lf resume`, `lf open --here`) inside a terminal that sets `OSC7577_TOKEN` registers an authenticated OSC 7577 resume command (`lf session attach <session_id>`), strips `OSC7577_TOKEN` from child providers, clears the record on deliberate exit or detach, and leaves the record intact on `SIGHUP`/`SIGTERM`/EOF so the outer terminal restores the Session on restart.

**Demo:** in a Rex pane, `lf session attach <id>`; quit Rex; reopen it; the pane is back in the same conversation. `Ctrl+]` first, and the pane comes back as a shell.

**Headless acceptance check (Passes 1–2):**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-model --lib program_resume \
  && env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib program_resume \
  && env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test transport_tests osc7577 < /dev/null
```
Proves: (a) all spec rev 0.6 test vectors and ignore-vs-reject rules pass, (b) an interactive `lf` viewer emits signed OSC 7577 on attach, clears on `Ctrl+]`/clean exit, does not clear on `SIGTERM`/`SIGHUP`, and (c) no provider, SSH child, batch, detached, holder or server process sees `OSC7577_TOKEN`.

## Source of truth & affected surfaces

### Protocol core (`loopflow-model`)
- **Canonical types & codec:** `rust/loopflow-model/src/program_resume.rs` (mirrors `program_status.rs`): `Report` (pid, time, `argv` or `clear`, optional `cwd`), encode with MAC, decode + verify. Both halves use it; the emit half needs encode, and decode/verify is built now because the spec vectors are the only proof the MAC is right.
  - Strict two-phase verification per spec rev 0.6:
    - **Ignore (no state mutation):** truncated/oversized (>8192 B), `?`, missing/misplaced/invalid `:mac=<64 hex>`, constant-time SHA-256 mismatch over `<body_before_mac>:<token>`, missing/malformed/out-of-window `time` (`|time - now| > 60s`), or `time < last_accepted_time[pid]` (equal `time` is accepted).
    - **Reject (remove all records for `pid`):** malformed pair, duplicate key, missing/invalid `pid`, unimplemented key in `need`, neither or both of `argv` and `clear=1`, invalid base64 (padding optional, wrong padding rejected), non-UTF-8 or control chars (`char::is_control()`), empty/relative/dash-prefixed `argv[0]`, relative `cwd`, or >64 `argv` elements.
  - **No per-element size cap.** The spec forbids rejecting for size anything within 2048 bytes total and 64 elements; the 8192-byte parser bound is the only size rule.
- `sha2` and `subtle` are already dependencies of `loopflow-execution`; add them to `loopflow-model` only if the codec lives there.

### Emitter side (`lf` inside outer terminal)
- **Single emitter helper:** `loopflow_execution::transport::program_resume::Emitter` reads `OSC7577_TOKEN` once (never logs it, never forwards it), writes `ESC ] 7577;pid=...:time=...:argv=...:mac=... ESC \` (no spaces; the spaces in the spec prose are notation) to stdout only when `stdout.is_terminal()`, not `--json`, not `LF_VIEWER_STREAM`, and not `LF_SERVER_STATUS`.
- **Emitted `argv`:**
  - Local Session: `["lf", "session", "attach", "<session_id>"]` (bare `lf` per live-upgrade rules; no `cwd` key so retired Task checkouts still restore in the main repo per spec rev 0.5). No `--fork`, `-a` or `--work`: the exact Session ID is the whole command.
  - Remote Session (`lf --machine <m> resume`, routed `lf open --here`): **emit nothing until a test shows that replaying `["lf", "--machine", "<machine_id>", "session", "attach", "<session_id>"]` against a Session that now lives on another Machine views it without moving it.** `lf --machine <machine> resume <session>` is documented as "move only this conversation to another Machine", and a resume command must be safe to repeat. If the test shows a pure view, emit that form; if not, find or add the non-moving spelling, or leave remote views unreported and say so in the docs.
- **Launch-kind & host matrix:**
  - **Work session relay** (`transport/relay.rs`: `relay`, `relay_socket`, `relay_over`): emits on live TTY attach when the relay has a Session (a Task-shell relay with `session: None` emits nothing), and re-emits when following a replacement terminal; clears (`clear=1`) on `Ctrl+]`, `Event::Detached`, `CloseReason::Finished | Retired`; does **not** clear on `SIGHUP`, `SIGTERM`, or `stdin` EOF. `relay_with_preview` and `replace_view` preserve `OSC7577_TOKEN` across `exec()` to self (same pid, so the record's owner survives); `relay_over` strips `OSC7577_TOKEN` from its SSH child.
  - **Tracked interactive chat inside Git** (`harness/native_session.rs::run_provider`): emits before spawning the provider child, strips `OSC7577_TOKEN` from the provider child's env, re-emits after `SIGCONT` (`foreground.follow_stop`) and Antigravity chat wake cycles, clears on clean provider exit (`!interrupted`), does **not** clear on `SIGHUP`/`SIGTERM`.
  - **Standalone interactive chat outside Git** (`harness/standalone.rs`, `Mode::Interactive`): no Loopflow Session exists, so `lf` does not emit and leaves `OSC7577_TOKEN` in the child env (pass-through like a shell).
  - **Batch, Worker, Detached, Holder, Server, SSH, Rentals:** `OSC7577_TOKEN` is added to `HOST_CONTEXT` in `terminal_host.rs`, so every detached run, batch, worker, held work session base env, `lf holder run`, and `lf server` strips it automatically; the existing per-name `HOST_CONTEXT` tests cover it.
  - **Terminal hosts:** Rex and Herdr set `OSC7577_TOKEN` and consume `lf`'s reports. cmux, tmux, and Ghostty do not set `OSC7577_TOKEN`, so `lf` emits nothing. Desktop panes set `LF_SERVER_STATUS`, suppressing emission.

### Consumer side (held until question 1 is answered)

What the concept review established; any consume design starts from these:

- **No installed agent CLI reports today** (`OSC7577_TOKEN` appears in none of claude 2.1.337, codex 0.174.0, pi, opencode, agy). Held Sessions launch only those five harnesses.
- **`harness.open()` is the one owner of a held Session's launch.** Recovery already restarts a down conversation with the recorded thread (`session_runtime.rs` → `resume_config` → `prepare_held_provider`), and hooks, status line and steer delivery ride on per-launch flags such as `--settings <file lf wrote for this launch>`. A reported argv launched directly loses them.
- **Reported argv never becomes a built-in harness's launch flags.** The token is in the provider's environment, so the agent's own tool calls can sign a report naming the provider's pid. A denylist of flag spellings cannot hold the permission boundary across five CLIs (`--permission-mode`, `--settings`, `--add-dir`, Codex `--sandbox`/`-c` are all unlisted). Flags come from the Session's recorded settings.
- **If a record is persisted, it is `{ argv, cwd }`.** pid, owner start time and report time live only in the tracker's memory. Restore takes the record (reads and clears it in the write that records the start), so there is no `attempted` flag and a failed resume cannot loop.
- **The record's owner is the holder's own child** (`ChildIdentity { pid, started_at }`): its exit and every `Cycle` are already reported, so no ancestor preference, session-membership lookup or pid polling.
- **Store permissions are fixed where the store opens** (`loopflow.db`, WAL and backups are `0644` under a `0755` `~/.lf` today), before any hint is persisted; not a chmod triggered by a pty report plus a refuse-on-read guard.
- **Token transport is undecided:** the server can mint the token and pass it in the `start` request's environment with no holder wire change (reports from children that outlive a server restart are then ignored until the next start), or the holder mints it and `wire::REVISION` goes to 6 with an `Option` field like `ChildIdentity.started_at` (no `#[serde(default)]`).
- **Shells:** a Desktop or Task shell is where Loopflow is a terminal in the spec's sense, and `desktop/shells.rs` promises "Its commands will not be replayed". Shells set no token unless question 2 says they restore.

## Boundaries & security

- **Limits:** emitter output stays under 2048 bytes (the argv above is ~120). Parser accepts up to `8192` bytes per sequence and `64` `argv` elements, `±60 s` window, constant-time MAC compare.
- **Secrets:** `OSC7577_TOKEN` is read once into memory (redacted `Debug`), never written to disk, logs, `lf --json`, or viewer streams, and never leaves the Machine: stripped from `relay_over` (SSH), provider children, detached runs, holders, and servers; `ssh.rs` and `rental/sandbox.rs` / `sandbox.py` build explicit env allowlists and need no change.
- **Unchanged:** viewer wire (`transport/wire.rs`, `transport/registry::REVISION`), holder wire, SQLite schema, `lf --json` DTOs, Swift.
- **Inner reports pass through the viewer untouched.** A program in a held terminal that prints OSC 7577 is signed with nothing the outer terminal knows, so Rex ignores it by MAC; `lf` does not strip or rewrite it.
- **Security review:** run `lf security-review` on the branch diff before shipping (token handling, env stripping).

## What goes

- Nothing is retired by Passes 1–2.
- **Excluded:** `libghostty-vt` patches, Swift Desktop UI, `lf --json` DTO additions, new `lf.config.yaml` keys, SQLite migration, holder changes.

## Passes

### Pass 1: Protocol core and emitter helper
- `rust/loopflow-model/src/program_resume.rs`: `Report`, encode/decode/verify, ignore-vs-reject outcomes, spec rev 0.6 valid vectors (token `dummy-token-replace-me`) and each invalid row of the spec table.
- `rust/loopflow-execution/src/transport/program_resume.rs`: `Emitter` (report, clear), suppression rules, redacted token.
- Unit tests: spec vectors, tampered/missing/reordered MAC, stale/future/non-monotonic and equal timestamps, a 2000-byte single-element report accepted, emitter round-trips through the verifier.

### Pass 2: `lf` emission across interactive paths, with docs
- Add `"OSC7577_TOKEN"` to `HOST_CONTEXT`; strip it from `relay_over` and `native_session::run_provider` children; preserve across self-`exec()` (`relay_with_preview`, `replace_view`).
- Wire `Emitter` into `transport/relay.rs` and `harness/native_session.rs` (`run_provider` + `SIGCONT`/wake re-emit); clear on explicit detach/clean exit, never on `SIGHUP`/`SIGTERM`/EOF.
- Settle the remote argv by test as described under "Emitted `argv`".
- Integration tests in `transport_tests.rs`, `viewer_tests.rs`, `launch_matrix.rs`: emit-on-attach, clear-on-detach/exit, no-clear-on-SIGTERM/SIGHUP, and env isolation for chat vs work session vs standalone vs batch across `HarnessKind::ALL`.
- Docs drafted in place (update remote-view wording if the remote attach test above proves a non-moving spelling):
  - `docs/sessions.md`
  - `docs/surfaces.md`
  - `docs/dev/environment.md`
  - `rust/loopflow-execution/src/transport/README.md`
- `cargo fmt --check`, `scripts/check_architecture.py`, `scripts/check_repo_rules.py`, focused tests, `lf security-review`.

### Stop: question 1
Passes 1–2 are a complete, shippable change. Do not start consume work until question 1 in `.lf/scratch/questions.md` has an answer; if the run reaches this point without one, stop and report that the answer is what is missing.

### Pass 3 (only under answer 1b or 1c): consume in held terminals
Design it from the consumer facts above, starting with the store-permission default and the token-transport choice, and name the program that will exercise it outside a fixture.
