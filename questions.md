# LOO-1265 Open Choices & Assumptions

1. **Also remove `ExitSettlement.diagnostics` and tighten `ProviderReceipt.request` to `String`:**
   - Assumption: Both `ExitSettlement.diagnostics` ("Pre-direct-launch receipts carry the launcher's log and its starting size") and `ProviderReceipt.request: Option<String>` ("Older receipts carry the exit alone") were introduced in LOO-1259 solely for pre-direct-launch receipts alongside `LegacyExitRecord`. Every post-LOO-1259 receipt written by `keep_provider` already serializes `"request"` and never serializes `"diagnostics"` (`None` everywhere with `skip_serializing_if`).
   - Passed over: Deleting only `LegacyExitRecord` while leaving `ExitSettlement.diagnostics` (dead code in `settle_exit`) and optional `ProviderReceipt.request` behind.

2. **Also delete `Meta.direct` (updated in concept-review):**
   - Assumption: `Meta.direct` (`#[serde(default)] direct: bool`) was introduced in LOO-1259 solely to shield pre-direct-launch CLI re-exec terminals during `adopt`, `retry`, and `readopt`. Once pre-LOO-1259 receipts are retired, `ProviderReceipt::read` is already the single owner of whether a terminal hosts a direct Session in `readopt`, and dropping `!meta.direct` in `adopt`/`retry` fixes orphaned Desktop shell cleanup when a server crashes between `create_terminal` and `client.start`. Serde ignores `"direct"` in existing post-LOO-1259 `meta.json` files on disk, so live upgrades are unaffected and the change is fully reversible.
   - Passed over: Keeping `Meta.direct` untouched as a redundant shell-vs-Session flag.

3. Compression keeps the low-level launch fixture so adoption must recover the child identity. The stale-wake test covers request matching. Drop the retired launcher JSON fixture.
