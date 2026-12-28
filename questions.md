# Kickoff assumptions (headless)

1. **Transcript DTO (`working_directory`) over hook-driven OSC 7 mutation.**
   Chose `TranscriptItemContent::Tool.working_directory: Option<String>` (protocol rev 52) consumed by Desktop and Mobile in both Chat and TUI, instead of pushing OSC 7 from `PostToolUse` hooks. `PostToolUse` is skipped by `steer_gate` on ~99% of Claude/Codex calls and absent in OpenCode, OSC 7 is a single scalar that clobbers earlier subdirectories, and `output.directory` emits `Event::Directory` which `chdir`s CLI relays. External terminal hosts (`lf open` in Rex/Ghostty/cmux) stay at launch-root OSC 7.

2. **Existing link surfaces only (no Chat tool-output linkification).**
   TUI links (Ghostty) and Chat prose / Markdown links / `.file` tool subjects resolve against tool-call working directories; raw tool `output` code wells in Chat stay plain mono text.

3. **Precedence when a later `Runs` tool executes at checkout root.**
   A later `Runs` tool with `working_directory: null` places checkout root ahead of earlier subdirectories so root paths (`git status`, `README.md`) win on collisions while earlier subdirectory-only paths still resolve via fallback. Non-`Runs` tools (`Read`, `Edit`, `Grep`) with `working_directory: null` do not reset precedence.
