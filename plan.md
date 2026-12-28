# Plan: Resolve relative Session links from tool-call working directory

## Outcome & demo

When an agent runs a command inside a subdirectory during a Session — whether via shell `cd subdir && rg …` (Claude, Pi, Codex, OpenCode, Antigravity) or an explicit tool working-directory argument (`workdir`, `cwd`, `Cwd`, `working_directory`, `workingDirectory`) — relative file links in that Session resolve against the subdirectory before falling back to the checkout root, even though the Session terminal's OSC 7 stays at the provider launch root. This works in both **Chat** and **TUI** panes on Loopflow Desktop and Loopflow Mobile, for local and remote Machines, and for live, ended, headless, Work, and bare/unbound Sessions.

**Headless acceptance check:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-harness --lib transcript:: && \
  cargo test -p loopflow-model --lib contract:: && \
  cargo test -p loopflow --test schema_contracts && \
  swift test --package-path swift --filter 'TerminalHyperlinkTests|WorkDesktopNavigationTests|SessionChatViewTests|SessionLinksTests|DTOFixtureTests|ServerProtocolTests'
```
Specifically proves end-to-end:
1. Across all five harnesses (`Claude`, `Codex`, `OpenCode` including oversized SQLite projection, `Pi`, `Antigravity`) plus copied transcripts, `session_transcript_page` emits `working_directory` on `TranscriptItemContent::Tool` for both `cd subdir && rg …` and explicit `workdir`/`cwd`/`Cwd` inputs while rejecting shell variables, `~`, `-`, and control characters.
2. In Desktop TUI (`WorkDesktopNavigationTests`), a Session whose OSC 7 remains at the checkout root resolves `./Package.swift:4`, `Loopflow/Foo.swift:2`, `../AGENTS.md:12`, and colliding `./README.md` against the tool-call subdirectory first, falls back to earlier tool-call subdirectories and the checkout root on `.missing`, and reveals local subdirectory folders in Finder.
3. In Chat (`SessionChatViewTests` + `SessionLinksTests`), bare file references, Markdown links, and `.file` tool subjects resolve against tool-call working directories preceding that item (so scrolling up to an earlier turn uses that turn's subdirectory, not a later turn's).
4. On Mobile (`SessionTerminalTests` + `SessionChatTests`), both raw Session terminal taps and Chat taps resolve through `CheckoutFileReference` with zero extra `client.file` probes when no subdirectory exists or the file is already in `workChanges`.

## Noun inventory

| Noun | Disposition | Notes |
|---|---|---|
| `TranscriptItemContent::Tool.working_directory: Option<String>` | **survives** | Required-nullable wire field on the canonical transcript tool item (Rust `loopflow-model` + Swift `SessionTranscriptContract` + `ChatItem.Content.tool`). Single source of truth extracted once in `loopflow-harness`; eliminates client-side command/JSON parsing and works identically across Chat, TUI, Desktop, Mobile, local, remote, and copied transcripts. |
| `tool_working_directory` (Rust helper in `loopflow-harness::transcript`) | **survives** | Pure extractor called in `Turns::tool_as` and `copied::read_turns`: reads explicit directory keys (`workdir`, `cwd`, `Cwd`, `working_directory`, `workingDirectory`) and lexes leading/chained `cd`/`pushd` (including subshells `(...)`, quoted paths, `bash -lc "…"`) on `TranscriptToolEffect::Runs` tools. |
| `CheckoutFileReference.fallbacks: [String]` (replacing `fallback: String?`) | **collapsed** | Reshapes existing `CheckoutFileReference` from 1 fallback to an ordered list of distinct fallbacks (`candidates = [path] + fallbacks`). Preserves the zero-RPC fast path when `fallbacks.isEmpty`. |
| `TerminalHyperlink.File.toolDirectories: [String]` | **collapsed** | Extends existing `TerminalHyperlink.File` beside `directory: String?` (OSC 7) so hover validation (`..` allowed when any base directory exists) and click-time `reference(in:)` share one type across TUI, Shell, and Chat. |
| `ChatTranscript.toolWorkingDirectories(before:limit:)` | **collapsed** | Pure query on existing `ChatTranscript` returning bounded (`limit = 8`) deduplicated recent working directories up to an item (Chat) or the tail (TUI); returns `[]` when no tool ran in a subdirectory so zero-subdir Sessions pay zero probe cost. |
| Hook-driven OSC 7 mutation (`PostToolUse` -> `output.directory`) | **deleted / rejected** | Passed over after probing: (1) `PostToolUse` is skipped by `steer_gate` on ~99% of Claude/Codex calls and absent in OpenCode; (2) OSC 7 is a single scalar per terminal so a second tool in another subdir or root clobbers earlier links; (3) `output.directory` emits `Event::Directory` which `chdir`s CLI relays and misleads terminal hosts about the checkout root; (4) does nothing for Chat. |
| Linkifying raw tool `output` payloads in Chat | **deleted / out of scope** | Tool output code wells in Chat are intentionally plain mono text (not linkified); only existing Session link surfaces (TUI terminal links + Chat prose, Markdown links, and `.file` tool subjects) change. |

**Migration / wire-only pieces:**
- Bump protocol `REVISION` and `MIN_REVISION` from `51` to `52` in `rust/loopflow-execution/src/machine/wire.rs` and `swift/Loopflow/Services/ServerProtocol.swift`.
- Pin `working_directory` in `tests/fixtures/dto/session_transcript.json`, `rust/loopflow-execution/tests/fixtures/dto/server/{hello,status,welcome,session_transcript_answer}.json`, and regenerate `tests/fixtures/dto/server_schema.json`.
- Add upgrade note `release/unreleased/transcript-tool-working-directory.md`.
- Zero SQLite migrations or storage changes.

## Source of truth & affected surfaces

- **Canonical producer:** `loopflow-harness::transcript` extracts `working_directory` once per tool call in `Turns::tool_as` (`rust/loopflow-harness/src/transcript/mod.rs`) and `copied::read_turns` (`rust/loopflow-harness/src/transcript/page/copied.rs`). For oversized OpenCode SQLite rows (`> 512 KiB`), `rust/loopflow-harness/src/transcript/page/sqlite.rs` extends `SUBJECT_FIELDS_JSON` to also project explicit working-directory keys (bounded to 1024 bytes) alongside `COMMAND_SUBJECT_KEYS`.
- **Cross-harness & launch coverage:**
  - **Claude** (`Bash` with `cd subdir && …`, no `cwd` arg): extracted from `command` string. For Claude's persistent shell (`Bash("cd swift")` then `Bash("rg …")`), the first call records `"swift"` and stays in the Session's candidate list behind checkout root so non-colliding paths resolve automatically.
  - **Codex** (`exec_command` / `shell_command` / `local_shell` / `container.exec`): explicit `"workdir"` / `"cwd"` combined with any `cd` in `"cmd"` / `"command"` (including argv `["bash", "-lc", "…"]`).
  - **OpenCode** (`bash` / `shell` in SQLite): explicit `"workdir"` / `"cwd"` combined with any `cd` in `"command"`, including oversized-row SQLite projection.
  - **Pi** (`bash` JSONL `toolCall`): extracted from `arguments.command`.
  - **Antigravity** (`run_command` in `transcript_full.jsonl`): explicit `"Cwd"` combined with any `cd` in `"CommandLine"`.
  - **Work sessions vs chat/bare launches:** Both Work sessions and unbound/chat Sessions stream `session.transcript` to Desktop (`SessionTranscriptStore` stays active in both `.chat` and `.terminal` presentations) and Mobile (`SessionTranscriptStream` stays resumed behind `rawChatTerminal`). External terminals (`lf open` in Rex/Ghostty/cmux/tmux) receive only PTY OSC 7 and keep launch-root OSC 7 — intentionally untouched so CLI relays do not `chdir` into transient subshells. Shell panes (`⌘J` / Companion → Shell) pass no `toolDirectories` and keep pure OSC 7 behavior from `a06db7`.
- **Precedence & absent/error semantics:**
  1. **OSC 7 proper subdirectory** (if `reportedDirectory` resolves to a non-empty subdirectory inside `checkout`, e.g. Shell pane or nested shell in TUI). When OSC 7 equals the checkout root (the provider launch root), it does **not** mask tool-call subdirectories.
  2. **Tool-call working directories**, most recent first (capped at 8 distinct entries): a tool with a `working_directory` contributes it; a later `Runs` tool with `working_directory == nil` contributes checkout root `""` so root commands (`git status`) beat stale earlier subdirectories on filename collisions while still falling back to earlier subdirectories on `.missing`. Non-`Runs` tools (`Read`, `Edit`, `Grep`) with `working_directory == nil` do not reset precedence.
  3. **Checkout root** (`""`) as final fallback.
  4. **Absent / invalid:** A directory outside the checkout, `~`, control/bidi/NUL characters, or `..` escaping the checkout is silently dropped via `checkoutRelativePath`. A missing/unreachable Machine error during probing surfaces verbatim (never falls back on transport errors, only on confirmed `.missing`).
- **Affected Swift surfaces (no visual/UI chrome changes):**
  - `swift/Loopflow/Models/Contract/SessionTranscriptContract.swift` & `swift/Loopflow/Views/Chat/ChatTranscript.swift` & `SessionTranscriptWindow.swift`: wire field + `toolWorkingDirectories(before:limit:)`.
  - `swift/Loopflow/Models/TerminalHyperlink.swift`: multi-candidate `CheckoutFileReference`, `toolDirectories` on `TerminalHyperlink` initializers (`target:`, `path:line:`, `url:`), and relative/absolute directory resolution inside `reference(in:)`.
  - `swift/Loopflow/Views/Chat/SessionChatView.swift` & `ChatTimelineRowViews.swift`: per-item `openURL` routing so `MarkdownReference.file`, Markdown relative links, and `.file` tool subjects pass `toolWorkingDirectories(before: item.key)` to `actions.openLink`.
  - `swift/LoopflowMac/Services/Ghostty/{GhosttyTerminalView,GhosttyManager}.swift` & `WorkSessionDeckView.swift` & `WorkWindow.swift`: wire `toolDirectories` closure from `presentation.transcript`, update hover check, and probe candidates in `openFileLink` (checking `localDirectory` before `workspaceFile` so local folders reveal in Finder without failing a file read).
  - `swift/LoopflowiOS/{TerminalView,SessionTerminal,TaskWorkspaceView,SessionChatContainerView}.swift`: wire `toolDirectories` closure from `sessionStream` into `SessionTerminal`, and update `SessionFileReferenceView` to resolve across `reference.candidates` checking `changes.files` before `client.file`.
  - `docs/surfaces.md`: update Desktop and Mobile link resolution notes to describe tool-call working directory resolution for Session Chat and TUI.

## Visual Intent

No visual, layout, chrome, typography, or theme changes are introduced. Existing link hit targets, cursors, hover notices, Companion → Files, and Mobile file/diff sheets render unchanged; only the resolved checkout path changes when a relative Session link targets a tool-call subdirectory.

## Boundaries & security

- **Untrusted input confinement:** Tool inputs (`command`, `workdir`, `cwd`, `Cwd`) come from model/provider transcripts and are treated as untrusted.
  - Rust lexes `cd`/`pushd` purely as data (no shell execution), rejects control/bidi/NUL chars, `~`, `-`, globs, and variable/command substitutions (`$`, `` ` ``), and caps `working_directory` at 1024 UTF-8 bytes.
  - Swift resolves every directory and joined target through `checkoutRelativePath(_:in:)` so directories or `..` segments escaping the checkout are dropped and never reach `workspaceFile` or Finder.
  - Existing symlink/launcher/executable guards (`openableURL`, `localDirectory`) stay intact. No auth, secrets, or outbound data change (`lf security-review` not required beyond standard review).
- **Latency & probe bounds:**
  - `toolWorkingDirectories(before:limit:)` caps distinct directories at `8` (and returns `[]` when no subdirectory exists -> 0 extra RPCs).
  - `CheckoutFileReference.resolvedPath` stops on the first non-`.missing` candidate (or first `workChanges` match on iOS / local folder on Desktop), and never masks network/server errors as `.missing`.
  - `SessionTranscriptPage` byte budget (`256 KiB`) is unaffected: `working_directory` is `null` for non-subdir tools and a short bounded string otherwise.
- **Recovery / stale transcripts:** Cached or delayed transcripts degrade cleanly to OSC 7 + checkout root until the next transcript push arrives; incompatible pre-rev-52 cached tails reload cleanly without losing drafts or steers.

## What goes

- Replace `CheckoutFileReference.fallback: String?` with `fallbacks: [String]` (updating its initializer and all callers/tests in the same change; no legacy single-fallback adapter left behind).
- Replace single `directory: String?`-only assumption in `TerminalHyperlink.File` with OSC 7 `directory: String?` + `toolDirectories: [String]` (default `[]` so non-Session callers stay concise).
- Exclusions: no GhosttyKit patch changes, no `transport/output.rs` or `relay.rs` OSC 7 hacks, no Chat tool-output linkification, no `f2` root-level `..` changes (tracked separately).

## Passes

### Pass 1 — Rust extraction, wire contract rev 52, and fixtures (de-risks parsing & cross-harness shape)
- Add `working_directory: Option<String>` (`#[serde(deserialize_with = "Option::deserialize")]`) to `TranscriptItemContent::Tool` in `rust/loopflow-model/src/contract/session_transcript.rs`.
- Implement `tool_working_directory` (explicit keys + POSIX `cd`/`pushd` lexer + lexical normalization + safety bounds) in `rust/loopflow-harness/src/transcript/` and wire it into `Turns::tool_as`, `page.rs`, `page/copied.rs`, and `page/sqlite.rs` (`SUBJECT_FIELDS_JSON`).
- Bump protocol `REVISION`/`MIN_REVISION` to `52` in Rust (`wire.rs`) and Swift (`ServerProtocol.swift`), update `tests/fixtures/dto/session_transcript.json`, server handshake/transcript fixtures, regenerate `tests/fixtures/dto/server_schema.json`, and add `release/unreleased/transcript-tool-working-directory.md`.
- Focused Rust tests covering all 5 harnesses (Claude, Codex, OpenCode normal + oversized SQLite, Pi, Antigravity), copied transcripts, compound/quoted/subshell `cd`, explicit `workdir` + relative `cd`, unsafe rejections (`$VAR`, `~`, `-`, control chars, NUL), and schema/contract round-trips.

### Pass 2 — Shared Swift transcript model & multi-directory `TerminalHyperlink` / `CheckoutFileReference`
- Decode/encode `workingDirectory` in `SessionTranscriptContract.swift`, propagate through `SessionTranscriptWindow.swift` to `ChatItem.Content.tool`, and add `ChatTranscript.toolWorkingDirectories(before:limit:)`.
- Update `TerminalHyperlink` (`target:`, `path:line:`, `url:`) and `CheckoutFileReference` (`fallbacks: [String]`, ordered candidate resolution, proper-subdir OSC 7 vs launch-root OSC 7 vs `toolDirectories` precedence, strict checkout confinement).
- Focused Swift tests in `DTOFixtureTests`, `ServerProtocolTests`, `TerminalHyperlinkTests`, `SessionTranscriptWindowTests`, and `SessionChatModelTests`.

### Pass 3 — Desktop & Mobile Chat + TUI wiring, end-to-end tests, and docs
- Route Chat links in `SessionChatView` / `ChatTimelineRowViews` with `toolWorkingDirectories(before: item.key)` for `MarkdownReference.file`, Markdown links, and `.file` tool subjects.
- Wire `toolDirectories` from `presentation.transcript` into Desktop `GhosttyTerminalView` / `GhosttyManager` (both hover and ⌘-click) and update `WorkWindow.openFileLink` to probe multi-candidate `CheckoutFileReference` (preserving local folder reveal and zero-RPC fast path).
- Wire `toolDirectories` from `sessionStream` into Mobile `TerminalView` / `SessionTerminal` and update `SessionFileReferenceView` to resolve across `reference.candidates` checking `changes.files` before `client.file`.
- Update `docs/surfaces.md` and add end-to-end tests in `WorkDesktopNavigationTests`, `SessionChatViewTests`, `SessionLinksTests`, `TerminalFeedbackTests`, `SessionTerminalTests`, and `SessionChatTests`.
