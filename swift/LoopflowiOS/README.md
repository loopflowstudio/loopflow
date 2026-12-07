# Loopflow for iPhone

UI behavior lives in `docs/surfaces.md`; design tokens live in `swift/Loopflow/Design/DesignSystem.swift` (`DesignDisciplineTests` enforces token usage).

## Build & test

```bash
uv run python scripts/loopflow-dev.py ghostty-build
xcodegen --spec swift/ios.yml
uv run python scripts/test_ios.py
uv run python scripts/loopflow-dev.py screenshots   # shared Loopflow views at 390×844 + manifest.json in .lf/scratch/screenshots/
```

- `scripts/loopflow-dev.py screenshots` renders shared `Loopflow` views (`mobile-chat`, `mobile-task-rows`) on AppKit at compact iPhone width (`390×844`) across bundled themes without booting Simulator; verify `LoopflowiOS`-owned screens (`TaskListView`, `TaskWorkspaceView`, navigation, `ChatComposerInputIOS`) in a Simulator per `.lf/qa/iphone-simulator.md`.
- Use `lf run <work> mobile` for Mobile UI Tasks so Visual Intent (`DESIGN.md`) and rendered screenshot QA run inside the build loop before publish.

## Architecture & traps

- `LoopflowMobile` holds macOS-testable shared logic (`MobileRemoteTaskWorkspaceTests`); `LoopflowiOS` holds UIKit, Keychain, and Ghostty integration.
- Ghostty runs with external IO (no local shell on iPhone — bytes bridge over Tailscale to the host Machine's server).
- Same-device Simulator pairing requires `touch ~/.lf/mobile-same-device`; Simulator slice is arm64-only.
