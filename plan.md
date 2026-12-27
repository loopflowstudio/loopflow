# Plan: Copy program-drawn selections across Machines via OSC 52

## Outcome & demo

Held interactive Sessions on a remote Machine (such as `mini`) run under `lf server` without `SSH_*` variables, and Loopflow never forges them. Probing the live Machine environment and every supported provider establishes two concrete actions:

1. **Pi** gains cross-Machine clipboard copy out of the box on held terminals via its own documented opt-in `PI_CLIPBOARD_OSC52=1` (preserving any explicit override such as `PI_CLIPBOARD_OSC52=0`).
2. **OpenCode** already emits OSC 52 unconditionally alongside host clipboard writes (`destination: "all-available"` in OpenCode's TUI / `@opentui/core`), and Loopflow's live held-terminal stream already delivers live OSC 52 while stripping historical OSC 52 on fresh-attach snapshots.
3. **Codex** (plus **Claude Code** and **Antigravity**) have no per-program OSC 52 setting today (`openai/codex#53208`). On remote macOS or desktop-session Machines, their native clipboard write succeeds locally so they never emit OSC 52; on headless Linux Machines with no display server, Codex already falls back to OSC 52. We keep and sharpen this documented limit in `docs/surfaces.md` and `docs/dev/environment.md` instead of forging `SSH_*` or multiplexer markers.

**Headless acceptance check (demo):**

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib \
  'harness::pi::' -- --nocapture < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib \
  'transport::registry::tests::live_viewer_receives_osc52_while_fresh_snapshot_strips_it' < /dev/null
```

Proves:
- A held Pi launch sets `PI_CLIPBOARD_OSC52=1`, leaves `SSH_TTY`/`SSH_CONNECTION`/`SSH_CLIENT` absent, honors an explicit `PI_CLIPBOARD_OSC52=0`, and leaves non-held direct Pi launches untouched.
- A live attached viewer of a held terminal receives `\x1b]52;c;<base64>\x07` verbatim on `Tag::Out`, while a freshly attached viewer afterwards does not receive that OSC 52 in its `Tag::Snapshot`.

---

## Probe findings

### What a held program on `mini` sees at launch
- Probed live `lf server run` (LaunchAgent `com.loopflow.server.plist`) and a clean login shell (`env -i HOME=... /bin/zsh -ilc env`) on `mini`: `SSH_TTY`, `SSH_CONNECTION`, and `SSH_CLIENT` are **unset** (only `SSH_AUTH_SOCK` is present).
- `MachineEnvironment::snapshot()` (`rust/loopflow-execution/src/os_process/machine_environment.rs`) captures the Machine's interactive login shell once at server startup and drops `LF_*`, `TERM`, `COLORTERM`.
- `held_environment()` (`rust/loopflow-execution/src/transport/registry.rs`) strips `HOST_CONTEXT` (`REX_*`, `CMUX_*`, `HERDR_*`, `TMUX`, `TMUX_PANE`, `LF_DESKTOP`, `TERM_PROGRAM`, `TERM_PROGRAM_VERSION`) and sets `TERM=xterm-256color`, `COLORTERM=truecolor`, `TERM_PROGRAM=ghostty`. `held_start()` adds `LF_HELD_TERMINAL=<id>`.
- **WorkSession vs Chat:** Held WorkSessions (`prepare_held_provider` → `LaunchKind::WorkSession`) run inside `terminal_holder` with `terminals.machine_environment(&machine)` and `LF_HELD_TERMINAL` set; no caller `SSH_*` travels in `session.open`. Direct Chats (`LaunchKind::Chat` via `native_session::run` or `standalone::run`) inherit the caller's shell directly (so `SSH_*` is naturally present over SSH and native clipboard is already local otherwise). Headless (`Batch`/`Worker`) has no interactive TUI selection.

### Sibling-provider matrix (`HarnessKind::ALL`)

| Harness | Upstream / binary probe | Behavior on held macOS (`mini`, `TERM_PROGRAM=ghostty`, no `SSH_*`) | Per-program OSC 52 option | Decision |
|---|---|---|---|---|
| **Pi** | `badlogic/pi-mono` `packages/coding-agent/src/utils/clipboard.ts` | `isRemoteSession()` checks `SSH_CONNECTION \|\| SSH_CLIENT \|\| MOSH_CONNECTION \|\| PI_CLIPBOARD_OSC52 === "1"`. Without it, macOS `getNativeClipboard`/`pbcopy` succeeds and OSC 52 is skipped. | `PI_CLIPBOARD_OSC52=1` (writes native first, then emits `\x1b]52;c;<b64>\x07` up to 100,000 base64 chars). | **Configure** in `Pi::open()` when `LF_HELD_TERMINAL` is set (unless `PI_CLIPBOARD_OSC52` is already set). |
| **OpenCode** | `anomalyco/opencode` `packages/tui/src/clipboard.ts` + `anomalyco/opentui` `packages/core/src/lib/clipboard.ts`, `packages/native/src/terminal.zig` | Calls `clipboard.writeText(payload, { destination: "all-available" })`, writing host clipboard then OSC 52 unless `osc52_support === "unsupported"`. `terminal.zig` starts `.unknown` and treats `!= .unsupported` as allowed; `lf` strips `TMUX`, so raw OSC 52 is emitted without DCS wrapping. | None needed (already emits OSC 52). | **No code change**; document as working. |
| **Codex** | `openai/codex` `codex-rs/tui/src/terminal_capabilities.rs`, `clipboard_copy.rs`, installed `codex-cli 0.180.0`, `openai/codex#53208` | `ClipboardCapabilities::detect()` chooses `FallbackOsc52` for `TerminalName::Ghostty` without `SSH_TTY`/`SSH_CONNECTION`/`TMUX`/`HERDR_ENV`/`HC_TERMINAL_ID`. On macOS `arboard` succeeds locally so OSC 52 is never sent. On headless Linux (no display), `arboard` fails and it falls back to OSC 52 (≤100 KB raw). | **None** (open upstream request `openai/codex#53208`). | **Keep documented limit** on remote macOS/desktop Machines; never forge `SSH_*`, `HERDR_ENV`, `HC_TERMINAL_ID`, or `TERM_PROGRAM=rex`. |
| **Claude Code** | Installed `claude 2.1.346` binary strings | Native clipboard (`pbcopy`/addon) on macOS without `SSH_*`; OSC 52 (`]52;c;`) gated on remote/SSH or missing native clipboard. | **None** found (`CLAUDE_CODE_OSC52` absent). | **Keep documented limit** on remote macOS/desktop Machines. |
| **Antigravity** | Installed `agy` binary (`store.OSC52Clipboard`, `detectOSC52Support`) | Has `AGY_CLI_OSC94`, `AGY_CLI_OSC7501`, `AGY_CLI_FORCE_OSC8`, no OSC 52 force override. | **None** found. | **Keep documented limit** on remote macOS/desktop Machines. |

---

## Noun inventory

| Noun | Disposition | Reason |
|---|---|---|
| `PI_CLIPBOARD_OSC52` | **survives** (existing Pi env var, newly defaulted in `Pi::open()`) | Pi's own dedicated opt-in for daemon/multiplexer-held sessions; emits OSC 52 alongside native copy with zero side effects on other Pi behavior. |
| `WITHIN_ENV` (`LF_HELD_TERMINAL`) | **collapsed** (existing env marker reused as the held-session gate) | Already set in `prepare_held_provider()` before `harness.open()` and inside Desktop Shell panes; distinguishes held terminals (which may be viewed remotely without `SSH_*`) from direct local chats without adding a new flag or `LaunchContext` field. |
| `held_environment()` (`TERM_PROGRAM=ghostty`) | **survives** (unchanged) | Continues scrubbing `HOST_CONTEXT` and never synthesizing `SSH_*`; preserves `PI_CLIPBOARD_OSC52`. |
| `loopflow-terminal` `replay::history` OSC 52 filter | **survives** (unchanged) | Strips OSC 52 from fresh-attach snapshots so reconnecting/attaching never overwrites the clipboard with stale copies, while live `Tag::Out` streams OSC 52 unmodified. |
| `GhosttyManager` / `GhosttyRuntime` `write_clipboard_cb` | **survives** (unchanged) | Desktop (Mac) and Mobile (iOS) already accept live OSC 52 writes (`clipboard-write = allow` default; Mac `confirm_read_clipboard_cb` allows `GHOSTTY_CLIPBOARD_REQUEST_OSC_52_WRITE` for `ask` and respects personal `deny`) and deny OSC 52 reads (`GHOSTTY_CLIPBOARD_REQUEST_OSC_52_READ`). |
| Forged `SSH_*` / `HERDR_ENV` / `HC_TERMINAL_ID` / `TERM_PROGRAM=rex` | **deleted** (rejected) | Explicitly prohibited for `SSH_*`; forging multiplexer/terminal identities causes collateral regressions in Codex (paste routing, file-link host resolution, live palette, startup probes) and leaks into child commands. |
| New `lf` config flag / CLI option for OSC 52 | **deleted** (rejected) | No second toggle needed: Pi's own `PI_CLIPBOARD_OSC52=0` already lets a person opt out in env/config, and Desktop respects personal Ghostty `clipboard-write = deny`. |

Migration-only pieces: none.

---

## Source of truth & affected surfaces

- **Canonical launch env assembly:**
  - `rust/loopflow-execution/src/transport/registry.rs` (`Registry::machine_environment`, `held_environment`, `held_start`) owns the base Machine env for held terminals.
  - `rust/loopflow-execution/src/harness/native_session.rs` (`prepare_held_provider`) sets `WITHIN_ENV` (`LF_HELD_TERMINAL`) before calling `prepare_provider` → `harness.open()`.
  - `rust/loopflow-execution/src/harness/pi.rs` (`Pi::open`) sets `PI_CLIPBOARD_OSC52=1` via `.entry(...).or_insert_with(...)` when `WITHIN_ENV` is present.
- **Canonical PTY transport & replay:**
  - `rust/loopflow-execution/src/terminal_holder.rs` → `rust/loopflow-execution/src/transport/hosted.rs` (`deliver_chunk` / `Tag::Out`) streams live OSC 52 bytes verbatim to every attached viewer.
  - `rust/loopflow-terminal/src/replay.rs` (`history`) strips OSC 52 from `Tag::Snapshot` on fresh attach.
  - `rust/loopflow-execution/src/transport/relay.rs` + `wire.rs` (`Scanner`) passes non-APC escape sequences (including OSC 52) through untouched to Desktop, Rex, Ghostty, iTerm2, Kitty, tmux, or any attached terminal.
- **Viewers (verified, no code changes required):**
  - Loopflow Desktop (`swift/LoopflowMac/Services/Ghostty/GhosttyManager.swift`): `write_clipboard_cb` updates `NSPasteboard.general`; `confirm_read_clipboard_cb` allows `GHOSTTY_CLIPBOARD_REQUEST_OSC_52_WRITE` and denies `GHOSTTY_CLIPBOARD_REQUEST_OSC_52_READ`.
  - Loopflow Mobile (`swift/LoopflowiOS/GhosttySurface.swift`): `GhosttyRuntime` uses default `clipboard-write = allow` and `write_clipboard_cb` updates `UIPasteboard.general.string`; denies OSC 52 reads.
- **Docs updated:**
  - `docs/surfaces.md` (`### Copy in terminal panes`): name per-program cross-Machine behavior (Pi and OpenCode via OSC 52; Codex/Claude/Antigravity native-only on remote macOS/desktop Machines with Shift-drag + ⌘C workaround, and Codex headless Linux fallback; personal Ghostty `clipboard-write = deny` caveat).
  - `docs/dev/environment.md` (`## Terminal-host context`): document `TERM_PROGRAM=ghostty`, absence of forged `SSH_*`, and Pi's `PI_CLIPBOARD_OSC52=1` default on held terminals.
- **Absent / error states:**
  - Explicit `PI_CLIPBOARD_OSC52=0` (or empty) in Machine/config env is preserved, disabling Pi OSC 52 without error.
  - Oversized payloads (>100,000 base64 chars in Pi ≈ 75 KB raw; >100,000 raw bytes in Codex headless fallback) are rejected by the provider itself without crashing or corrupting the PTY stream; `loopflow-terminal`'s ring scanner bounds oversized control strings (`terminal_oversized_strings_do_not_wedge_replay_or_pollute_history`).
  - If a viewer's terminal denies OSC 52 (e.g. Ghostty `clipboard-write = deny` or Apple Terminal), the OSC 52 sequence is silently ignored and **Shift-drag + ⌘C** remains available.

---

## Boundaries & security

- **Size & ring limits:** OSC 52 sequences emitted by Pi are capped at 100,000 base64 bytes (~75 KB raw), well inside `terminal_holder`'s 2 MiB ring and `wire::MAX_PAYLOAD`. Oversized control strings cannot wedge `loopflow-terminal`'s parser.
- **Replay safety:** Fresh-attach snapshots strip OSC 52 (`replay::history`), so opening or reattaching a Session never overwrites the local clipboard with an earlier copy.
- **Clipboard read protection:** Both Desktop (`GhosttyManager.swift`) and Mobile (`GhosttySurface.swift`) deny `GHOSTTY_CLIPBOARD_REQUEST_OSC_52_READ`, so remote programs cannot exfiltrate local clipboard contents via OSC 52 `?` queries.
- **User opt-out respected:** Desktop does not override a person's personal `~/.config/ghostty/config` `clipboard-write = deny`, and `Pi::open()` does not overwrite an explicit `PI_CLIPBOARD_OSC52` setting.
- **Multi-viewer behavior:** Live `Tag::Out` broadcasts to all currently attached viewers of that Session, matching standard shared-terminal semantics; detached Sessions emit nothing to unattached viewers and snapshots strip it.
- **`lf security-review` needed?** No. No auth, secrets, outbound network paths, or untrusted input parsers change; clipboard read remains denied and no `SSH_*` or host credentials are forged.

---

## What goes

- **Deleted files/symbols:** None (no deprecated wrappers or dead code introduced or retired).
- **Exclusions (passed over):**
  - Do **not** forge `SSH_TTY`, `SSH_CONNECTION`, `SSH_CLIENT`, `HERDR_ENV`, `HC_TERMINAL_ID`, `TMUX`, or `TERM_PROGRAM=rex` for Codex or any other held program.
  - Do **not** add an `lf` config key or CLI flag for OSC 52.
  - Do **not** modify `swift/LoopflowMac/` or `swift/LoopflowiOS/` (Desktop and Mobile already handle live OSC 52 writes and deny OSC 52 reads; this Task runs on the `code` flow).
  - Do **not** change `opencode.rs`, `codex.rs`, `claude.rs`, or `antigravity.rs` (OpenCode already emits OSC 52; Codex/Claude/Antigravity have no upstream per-program OSC 52 toggle yet).

---

## Passes

### Pass 1 — Enable held Pi OSC 52, pin live-vs-snapshot OSC 52 transport, and update docs

1. **`rust/loopflow-execution/src/harness/pi.rs`**:
   - In `Pi::open()`, when `client.launch.env.contains_key(crate::transport::WITHIN_ENV)`, default `PI_CLIPBOARD_OSC52` to `"1"` via `.entry("PI_CLIPBOARD_OSC52".into()).or_insert_with(|| "1".into())`.
2. **`rust/loopflow-execution/src/harness/pi_tests.rs`**:
   - Add unit test covering:
     - Held Pi launch (`WITHIN_ENV` present) sets `PI_CLIPBOARD_OSC52=1` and leaves `SSH_TTY`, `SSH_CONNECTION`, and `SSH_CLIENT` absent.
     - Explicit `PI_CLIPBOARD_OSC52=0` in `config.env` (or inherited env) is preserved.
     - Non-held direct Pi launch (no `WITHIN_ENV`) does not inject `PI_CLIPBOARD_OSC52`.
3. **`rust/loopflow-execution/src/transport/registry_tests.rs`**:
   - Add `live_viewer_receives_osc52_while_fresh_snapshot_strips_it` proving that when a held terminal emits `\x1b]52;c;Y3Jvc3MtbWFjaGluZQ==\x07`, an already-attached viewer receives those exact bytes live on `Tag::Out`, and a second viewer attaching afterwards receives the visible text in `Tag::Snapshot` without the OSC 52 sequence.
4. **`docs/surfaces.md` & `docs/dev/environment.md`**:
   - Update `### Copy in terminal panes` in `docs/surfaces.md` with exact cross-Machine behavior per provider (Pi and OpenCode emit OSC 52 across Machines; Codex on headless Linux falls back to OSC 52; Codex, Claude Code, and Antigravity on remote macOS/desktop Machines copy locally and require **Shift-drag** + **⌘C**; personal Ghostty `clipboard-write = deny` disables OSC 52).
   - Update `## Terminal-host context` in `docs/dev/environment.md` to record `TERM_PROGRAM=ghostty`, that held launches never forge `SSH_*`, and that held Pi launches default `PI_CLIPBOARD_OSC52=1`.
5. **Verify:**
   - Run focused `cargo test -p loopflow-execution --lib` on `harness::pi::` and `transport::registry::tests::live_viewer_receives_osc52_while_fresh_snapshot_strips_it` (with `LF_*` unset and `< /dev/null`).
   - Run `cargo fmt --check` and `uv run python scripts/check_repo_rules.py`.
