# OSC 7577 Program Resume Protocol (`lf` emit + held-terminal consume)

Implements [Program Resume Protocol (OSC 7577) rev 0.6](https://www.superlogical.com/rex/docs/build/program-resume) across both sides of Loopflow: `lf` emits authenticated OSC 7577 reports to 7577-capable outer terminals (Rex, Herdr, nested Loopflow terminals), and Loopflow's terminal holder + Machine server mint per-PTY tokens, verify incoming reports, persist validated resume hints on held Sessions, and restore compliant agents across crashes and reboots.

## Outcome & demo

**Outcome:**
1. Running an interactive Loopflow Session (`lf`, `lf <skill>`, `lf session attach` / `lf resume`, `lf open --here`, `lf --machine <m> resume`) inside a terminal that sets `OSC7577_TOKEN` registers an authenticated OSC 7577 resume command (`lf session attach <session_id>`, or `lf --machine <machine> session attach <session_id>` for remote Sessions), strips `OSC7577_TOKEN` from child providers, clears the record on deliberate exit or detach, and leaves the record intact on `SIGHUP`/`SIGTERM`/EOF so the outer terminal restores the Session on restart.
2. Every PTY started by `lf holder run` receives a fresh 192-bit `OSC7577_TOKEN`. The Machine server parses incoming OSC 7577 sequences off the raw PTY stream alongside OSC 7501, verifies SHA-256 MAC, 60 s clock window, per-PID monotonicity, OS PID/UID/session membership, and program/flag trust rules, and persists validated hints on `agent_sessions.resume_hint` so crash/reboot recovery restores compliant agents (`claude`, `codex`, `pi`, `opencode`, `agy`, or custom CLIs) directly without per-harness resume scraping.

**Headless acceptance check:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-model --lib program_resume \
  && env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib program_resume \
  && env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib transport::registry::tests::osc7577 \
  && env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test transport_tests osc7577 < /dev/null
```
Proves end-to-end: (a) all spec rev 0.6 test vectors and ignore-vs-reject rules pass, (b) an interactive `lf` viewer emits signed OSC 7577 on attach, clears on `Ctrl+]`/clean exit, and does not clear on `SIGTERM`/`SIGHUP`, and (c) a compliant CLI in a held terminal emits a signed OSC 7577 hint, survives simulated holder death/reboot, and restores with its exact reported `argv` and `cwd` (while tampered MACs, stale timestamps, foreign PIDs, denied shells, and permission-escalation flags are rejected).

## Source of truth & affected surfaces

### Protocol core (`loopflow-model`)
- **Canonical types & codec:** `rust/loopflow-model/src/program_resume.rs` (mirrors `program_status.rs`).
  - `ResumeRecord { pid: u32, owner_started_at: i64, owner_uid: u32, time: i64, argv: Vec<String>, cwd: Option<PathBuf>, attempted: bool }` (serialized to JSON in SQLite only; never exported in `lf --json` DTOs or Swift mirrors).
  - Strict two-phase verification per spec rev 0.6:
    - **Ignore (no state mutation):** truncated/oversized (>8192 B), `?`, missing/misplaced/invalid `:mac=<64 hex>`, constant-time SHA-256 mismatch over `<body_before_mac>:<token>`, missing/malformed/out-of-window `time` (`|time - now| > 60s`), or `time < last_accepted_time[pid]`.
    - **Reject (remove all records for `pid`):** malformed pair, duplicate key, missing/invalid `pid`, unimplemented key in `need`, neither or both of `argv` and `clear=1`, invalid base64 (indifferent padding, rejects wrong padding), non-UTF-8 or control chars (`char::is_control()`), empty/relative/dash-prefixed `argv[0]`, relative `cwd`, or >64 `argv` elements.

### Emitter side (`lf` inside outer terminal)
- **Single emitter helper:** `loopflow_execution::transport::program_resume::Emitter` reads `OSC7577_TOKEN` once (never logs it, never forwards it), writes `ESC ] 7577 ; pid=...:time=...:argv=...:mac=... ESC \` to stdout only when `stdout.is_terminal()`, not `--json`, not `LF_VIEWER_STREAM`, and not `LF_SERVER_STATUS`.
- **Emitted `argv`:**
  - Local Session: `["lf", "session", "attach", "<session_id>"]` (bare `lf` per live-upgrade rules; no `cwd` key so retired Task checkouts still restore in the main repo per spec rev 0.5).
  - Remote Session (`lf --machine <m> resume`, routed `lf open --here`): `["lf", "--machine", "<machine_id>", "session", "attach", "<session_id>"]`.
- **Launch-kind & host matrix:**
  - **Work session relay** (`transport/relay.rs`: `relay`, `relay_socket`, `relay_over`): emits on live TTY attach (and re-emits when following a replacement terminal); clears (`clear=1`) on `Ctrl+]`, `Event::Detached`, `CloseReason::Finished | Retired`; does **not** clear on `SIGHUP`, `SIGTERM`, or `stdin` EOF. `relay_with_preview` and `replace_view` preserve `OSC7577_TOKEN` across `exec()` to self; `relay_over` strips `OSC7577_TOKEN` from its SSH child.
  - **Tracked interactive chat inside Git** (`harness/native_session.rs::run_provider`): emits before spawning the provider child, strips `OSC7577_TOKEN` from the provider child's env, re-emits after `SIGCONT` (`foreground.follow_stop`) and Antigravity chat wake cycles, clears on clean provider exit (`!interrupted`), does **not** clear on `SIGHUP`/`SIGTERM`.
  - **Standalone interactive chat outside Git** (`harness/standalone.rs`, `Mode::Interactive`): no Loopflow Session exists, so `lf` does not emit and leaves `OSC7577_TOKEN` in the child env (pass-through like a shell).
  - **Batch, Worker, Detached, Holder, Server, SSH, Rentals:** `OSC7577_TOKEN` is added to `HOST_CONTEXT` in `terminal_host.rs`, so every detached run, batch, worker, held work session base env, `lf holder run`, and `lf server` strips it automatically.
  - **Terminal hosts:** Rex and Herdr set `OSC7577_TOKEN` and consume `lf`'s reports. cmux, tmux, and Ghostty do not set `OSC7577_TOKEN`, so `lf` emits nothing. Desktop panes set `LF_SERVER_STATUS`, suppressing emission.

### Consumer side (holder + Machine server + SQLite)
- **Token lifecycle (`terminal_holder.rs` + `terminal_holder/wire.rs`):**
  - Bump `terminal_holder::wire::REVISION` from `5` to `6`.
  - `terminal_holder::spawn` mints a fresh 192-bit CSPRNG token (32 chars of `[A-Za-z0-9_-]`) per PTY start, stored only in holder memory (wrapped in `Osc7577Token` with redacted `Debug`) and injected into the child's env (overwriting any inherited `OSC7577_TOKEN`). Never written to disk.
  - Token travels from holder to server only over the private `0o600` holder Unix socket in `Answer::Started`, `Held` (on `list` for server-restart adoption), and `Cycle` (on wake recycle). Older rev-5 holders omit the field (`#[serde(default)]` -> `None`), degrading cleanly without breaking live upgrades.
- **Stream parsing & validation (`transport/program_resume.rs`, `transport/hosted.rs`, `transport/registry.rs`):**
  - `Hosted` feeds **raw PTY `chunk.bytes`** into `ResumeTracker` *before* `NativeClient` withholds/strips exit-time OSC sequences (including inside `finish_client`), so exit-time `clear=1` reports are never lost. `libghostty-vt` silently discards unknown OSC 7577 sequences without screen corruption or R2 archive rebuilds.
  - `ResumeTracker` enforces: non-root (`geteuid() != 0`), valid MAC & 60 s window, monotonic `time` per PID, live OS process (`OsProcess::read`), same UID (`process_uid(pid) == geteuid()`), same PTY POSIX session (`OsProcess::session_id(pid) == Some(child_pid)`), ancestor preference over descendants, and preservation across `RIS`/`DECSTR`/`OSC 133`.
  - **Trust & flag rules (`TrustPolicy`):**
    - Unconditionally denies shells (`sh`, `bash`, `zsh`, `fish`, `dash`, `csh`, `tcsh`, `ksh`), privilege escalators (`sudo`, `su`, `doas`), generic interpreters (`python`, `python3`, `node`, `ruby`, `perl`, `lua`, `awk`), and exec wrappers (`env`, `xargs`, `nohup`, `timeout`, `eval`, `exec`, `osascript`).
    - Accepts built-in harnesses (`claude`, `codex`, `pi`, `opencode`, `agy`) matching the Session's launched provider, `lf`, or a non-denied executable whose basename matches the held terminal's own launched executable (supporting custom CLIs without a new config key).
    - Rejects arbitrary command-execution flags (`--exec`, `--eval`, `--cmd`, `--command`, `--shell`, `--pre-exec`, `--post-exec`, `--init-command`, `-e`) and permission-escalation flags (`--dangerously-skip-permissions`, `--dangerously-bypass-approvals-and-sandbox`, `--yolo`, `--allow-all`, `--no-sandbox`) unless the Session's own launch already permitted them.
    - Absolute `argv[0]` must exist as a regular executable file, owned by current user or root, and not world-writable (`mode & 0o002 == 0`).
- **Persistence (`loopflow-storage`):**
  - One additive migration (`uv run python scripts/new_migration.py program_resume_hint`):
    `ALTER TABLE agent_sessions ADD COLUMN resume_hint TEXT CHECK (resume_hint IS NULL OR json_valid(resume_hint));`
  - `StoreWork::ResumeHint(TerminalId, Option<ResumeRecord>)` persists/clears immediately on the `held-status` worker, fenced to `(held_terminal_id, agent_process_id)` like `record_held_program_status`.
  - Clean user quit (`quit_by_person`) clears `resume_hint`; abrupt death/kill/reboot (`Ended::Unknown` or non-quit exit, or owner exit within 2 s of terminal end) preserves it.
  - Update `docs/dev/reference.md` and regenerate `rust/loopflow-storage/SCHEMA.md` via `uv run python scripts/schema_page.py`.
- **Restore (`harness/native_session.rs::prepare_held_provider` + `server/session_runtime.rs`):**
  - On crash/reboot restore (not harness switch, not `lf session new`, not `--fork`, not steer wake): read `resume_hint`, re-verify DB file permissions/owner, non-root & `geteuid() == record.uid`, existing `cwd` (if set — missing `cwd` refuses restore per spec rev 0.5), and `TrustPolicy`.
  - Mark `attempted = true` (or clear before spawn) so a failed hint is never retried in a loop (spec rev 0.5), then launch `record.argv` directly (`ProviderLaunch`, zero shell invocation) in `record.cwd.unwrap_or(session.cwd)` with Loopflow's clean held environment.
  - Absent, cleared, or invalid hint falls back transparently to `harness.open()`.

## Boundaries & security

- **Limits:** Parser accepts up to `8192` bytes per OSC 7577 sequence (4× spec's 2048 B minimum), up to `64` `argv` elements, `<= 1024` bytes per arg, `±60 s` timestamp window, constant-time MAC compare. Oversized/truncated sequences are ignored without mutating existing records.
- **Security and privacy:**
  - **Untrusted input:** All PTY output is untrusted; only 192-bit token-authenticated reports within 60 s are parsed, and every accepted command is re-validated against `TrustPolicy` before persistence and again before execution. Never passes `argv` through a shell.
  - **Secrets & storage:** `OSC7577_TOKEN` stays in memory only (redacted `Debug`), never written to disk, logs, `lf --json`, or viewer streams. Persisting `resume_hint` tightens `loopflow.db` (and `-wal`/`-shm` if present) to `0o600` on Unix; restoring refuses a hint if the DB is not owned by `geteuid()` or is group/world-writable. `resume_hint` never enters `lf --json`, wire DTOs, or logs.
  - **Root & privilege boundaries:** Never accepts or executes OSC 7577 when `geteuid() == 0` or `geteuid() != record.uid`.
  - **Modal, Daytona, SSH, and remote forwarding:** `OSC7577_TOKEN` is in `HOST_CONTEXT` and stripped from `relay_over` (SSH), `native_session` children, detached runs, holders, and servers. `ssh.rs` and `rental/sandbox.rs` / `sandbox.py` construct explicit env allowlists and never forward `OSC7577_TOKEN` off the Machine.
  - **Mobile / Tailscale / install & release:** No changes to mobile/Tailscale auth, release publishing, or viewer wire protocol (`transport/wire.rs` and `transport/registry::REVISION` stay unchanged; holder `wire::REVISION` bumps 5 -> 6 with additive optional fields).
  - **Security review:** Run `lf security-review` on the branch diff before shipping (touches crypto token generation/verification, untrusted PTY parsing, OS process checks, and delayed command execution).

## What goes

- No existing files, symbols, tests, or fixtures are retired or deleted; this is an additive protocol implementation.
- **Explicit exclusions:**
  - No `libghostty-vt` patches or R2 archive rebuilds (OSC 7577 is scanned in Rust on raw PTY bytes; Ghostty silently ignores unknown OSC 7577).
  - No Swift Desktop UI changes and no `lf --json` DTO additions (`resume_hint` is internal execution state, never serialized to clients).
  - No Desktop shell command replay (`desktop_shells` mints `OSC7577_TOKEN` like every held PTY, but Desktop shells deliberately do not auto-replay after exit).
  - No new `lf.config.yaml` setting keys.

## Passes

### Pass 1: Protocol core, streaming scanner, OS UID lookup, and trust policy
- Add `sha2` and `subtle` to `rust/loopflow-model/Cargo.toml`; implement `rust/loopflow-model/src/program_resume.rs` (`ResumeRecord`, `Report`, `VerificationOutcome`, encode/decode/verify, spec rev 0.6 test vectors).
- Add `OsProcess::uid(pid)` in `rust/loopflow-execution/src/process/os_process.rs` (+ `macos.rs`).
- Implement `rust/loopflow-execution/src/transport/program_resume.rs` (`Osc7577Scanner`, `TrustPolicy`, `ResumeTracker`, `Emitter`).
- Verify `libghostty-vt` silently discards OSC 7577 without screen residue or breaking `at_ground()`.
- Unit tests covering spec vectors, tampered/missing/reordered MAC, stale/future/non-monotonic timestamps, byte-split scanning, DCS/APC isolation, RIS/OSC 133 preservation, denied shells/interpreters, permission-escalation flags, and custom CLI matching.

### Pass 2: Holder token minting, server consumption, and SQLite persistence
- Advance `terminal_holder::wire::REVISION` to `6`; add redacted `Osc7577Token`, per-PTY CSPRNG minting in `terminal_holder::spawn`, and optional token transport in `Started`/`Held`/`Cycle`.
- Wire `ResumeTracker` into `Hosted` on raw PTY `chunk.bytes` (including `finish_client` before `NativeClient::controls`), update token on `Cycle`, and dispatch `StoreWork::ResumeHint` in `registry.rs`.
- Create additive migration (`scripts/new_migration.py program_resume_hint`) for `agent_sessions.resume_hint`; add SQLite helpers with `0o600` tightening and owner/mode check; update `docs/dev/reference.md` and regenerate `rust/loopflow-storage/SCHEMA.md`.
- Add holder + registry tests covering per-PTY unique tokens, no inherited token leak, valid/invalid/stale reports, `clear=1`, clean quit clearing vs crash preserving, and server-restart adoption.

### Pass 3: `lf` emission across interactive paths + crash/reboot restore round-trip
- Add `"OSC7577_TOKEN"` to `HOST_CONTEXT` in `terminal_host.rs`; strip it from `relay_over` and `native_session::run_provider` children; preserve across self-`exec()` (`relay_with_preview`, `replace_view`).
- Wire `Emitter` into `transport/relay.rs` (`relay`, `relay_socket`, `relay_over`) and `harness/native_session.rs` (`run_provider` + `SIGCONT`/wake re-emit); clear on explicit detach/clean exit, never on `SIGHUP`/`SIGTERM`/EOF.
- Wire persisted `resume_hint` restore into `harness/native_session.rs::prepare_held_provider` and `server/session_runtime.rs` with full restore-time re-validation, single-attempt failure guard, and transparent fallback to `harness.open()`.
- Add integration tests in `transport_tests.rs`, `viewer_tests.rs`, and `launch_matrix.rs`: emit-on-attach, clear-on-detach/exit, no-clear-on-SIGTERM/SIGHUP, chat vs work session vs standalone vs batch env isolation, and full crash/reboot restore round-trip with a compliant custom CLI.

### Pass 4: Docs, mechanical checks, and security review
- Document OSC 7577 alongside OSC 7501 in `docs/sessions.md`, `docs/surfaces.md`, `docs/dev/environment.md`, and `rust/loopflow-execution/src/transport/README.md`.
- Run `cargo fmt --check`, `scripts/check_architecture.py`, `scripts/check_repo_rules.py`, `scripts/check_migrations.py`, and the focused test suite; run `lf security-review` on the branch diff.
