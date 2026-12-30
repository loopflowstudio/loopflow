# Loopflow Mobile

UI behavior lives in `docs/surfaces.md`; design tokens live in `swift/LoopflowDesign/Tokens/DesignSystem.swift` (`DesignDisciplineTests` enforces token usage).

## Build & test

```bash
uv run python scripts/loopflow-dev.py ghostty-build
xcodegen --spec swift/ios.yml
uv run python scripts/test_ios.py
uv run python scripts/loopflow-dev.py screenshots
```

- Use `lf run <work> mobile` for UI changes. The Flow checks rendered screenshots against the plan before publishing. See [the Mobile QA guide](../../.lf/qa/mobile.md).

## Architecture & traps

- `LoopflowMobile` holds macOS-testable mobile logic (`MobileRemoteWorkTests`) and phone-only domain adapters (`swift/LoopflowMobile/Design/`, such as `WorkListRow`); `LoopflowiOS` holds UIKit, Keychain, and Ghostty integration.
- Ghostty runs with external IO (no local shell on iPhone — bytes bridge over Tailscale to the host Machine's server).
- Same-device Simulator pairing requires `touch ~/.lf/mobile-same-device`; Simulator slice is arm64-only.
