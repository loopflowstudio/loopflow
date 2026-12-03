# Open choices made for review

- **Desktop Telemetry codebase cards (`TelemetryDashboardView.swift`):** `CodebaseGrowthChart` ("Codebase over time · 12 months") and `CodeFlame` ("Codebase flame") are backed by `ServedRead.repoTokens` (`repo.tokens`). The plan deletes those two cards along with `CodeNode`, `CodeSnapshot`, `CodeSlice`, and `import Charts`, keeping the repo picker (`localCodebases` / `shown(in:)`) for `DirectSessionUsageList`, `RetentionCard`, and ledger health. Passed over: keeping `repo.tokens` as a server-only read after removing `lf repo tokens`.
