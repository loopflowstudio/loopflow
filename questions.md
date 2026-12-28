# Open Choices & Assumptions

- **Keep `TerminalHyperlink.webURL` as a pure `.web` case projection (assumed yes):** Mirrors `TerminalHyperlink.refusal` right below it (`if case .web(let url) = self { return url }; return nil`), removes the host check and stale comment as requested, and avoids churn across four expression-oriented view/presentation call sites (`ChatToolPresentation`, `LandedDetail`, `WorkDetailView`, `TaskWorkspaceView`). If removing `webURL` altogether is preferred, those four sites can switch to `if case .web(let url) = ...`.

- **Keep the reconnect repair in the iOS test:** The test should synchronize on the refusing peer's updated checkout paths. The existing refresh can return before the Task feed consumes the new reading, and a live report alone can still show the old path.
