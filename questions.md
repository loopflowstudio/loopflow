# LOO-1265 Open Choices & Assumptions

1. **Also remove `ExitSettlement.diagnostics` and tighten `ProviderReceipt.request` to `String`:**
   - Assumption: Both `ExitSettlement.diagnostics` ("Pre-direct-launch receipts carry the launcher's log and its starting size") and `ProviderReceipt.request: Option<String>` ("Older receipts carry the exit alone") were introduced in LOO-1259 solely for pre-direct-launch receipts alongside `LegacyExitRecord`. Every post-LOO-1259 receipt written by `keep_provider` already serializes `"request"` and never serializes `"diagnostics"` (`None` everywhere with `skip_serializing_if`).
   - Passed over: Deleting only `LegacyExitRecord` while leaving `ExitSettlement.diagnostics` (dead code in `settle_exit`) and optional `ProviderReceipt.request` behind.

2. **Keep `Meta.direct` untouched:**
   - Assumption: `Meta.direct` still separates `Registry::start_session` (held Sessions, `direct: true`) from `Registry::start` (Desktop shells, `direct: false`) during `adopt`, `retry`, and `readopt`. Keeping it honors the brief's constraint to preserve holder adoption and avoids changing shell adoption semantics.
   - Passed over: Deleting `Meta.direct` in this Task.
