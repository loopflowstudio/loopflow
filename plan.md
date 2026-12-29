# LOO-1265 Plan: Remove the legacy held Session exit receipt reader

## Outcome & demo

Pre-LOO-1259 held-terminal exit receipts (`NativeExit` with nested `capture`, omitted `request`, and launcher `diagnostics`) are no longer read or special-cased. `ProviderReceipt` and `ExitSettlement` represent only the current direct-launch receipt written by `keep_provider`, while direct Session exit settlement and holder adoption stay intact across all five harnesses (`claude`, `codex`, `opencode`, `pi`, `antigravity`).

Headless acceptance check:

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow-execution --lib -- harness::exit:: transport::registry::tests:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test -p loopflow --test transport_tests -- held_session_survives_server_restart a_held_conversation_outlives_its_view < /dev/null
```

## Noun inventory

| Noun | Disposition | Reason |
| --- | --- | --- |
| `LegacyExitRecord` (`transport/registry.rs`) | **deleted** | Pre-LOO-1259 read-only shim extracting `capture.key` from old launcher receipts; explicitly scheduled for removal in LOO-1265. |
| `ProviderReceipt.capture` (`transport/registry.rs`) | **deleted** | Only held `Option<LegacyExitRecord>` for deserializing pre-LOO-1259 receipts. |
| `ProviderReceipt.request` (`Option<String>` with `#[serde(default)]`) | **collapsed** into required `request: String` | `keep_provider` has always written `"request"` since LOO-1259 (`3ba7c6859`). Making it required removes the pre-LOO-1259 fallback while keeping wake-preparation staleness checks in `take_up`. |
| `ExitSettlement.diagnostics` (`harness/exit.rs`) + branch in `settle_exit` | **deleted** | Pre-direct-launch launcher log pointer (`/// Pre-direct-launch receipts carry the launcher's log and its starting size.`). Every construction site sets `None` and `skip_serializing_if = "Option::is_none"` means no post-LOO-1259 receipt contains it. |
| `ExitSettlement.capture_key` `#[serde(default)]` | **collapsed** into plain `pub capture_key: Option<String>` | Current receipts always serialize `"capture_key"` (`null` or key string); the `#[serde(default)]` attribute was only a marker for pre-LOO-1259 receipts. |
| `ProviderReceipt` (`transport/registry.rs`) | **survives** | Canonical on-disk receipt (`<holder-state>/<terminal>/exit-record.json`) pairing holder start `request` with flattened `ExitSettlement`. |
| `ExitSettlement` / `settle_exit` / `settle_idle_exit` (`harness/exit.rs`) | **survives** | Canonical direct Session exit settlement for normal quit, crash/signal, idle stop, wake replacement, and post-restart recovery. |
| `Meta` / `Meta.direct` (`transport/registry.rs`) | **survives** | Still distinguishes `Registry::start_session` (`direct: true`, held Sessions) from `Registry::start` (`direct: false`, Desktop shells) during `adopt`, `retry`, and `readopt`. |

Migration-only pieces: none (no SQLite schema or wire DTO change).

## Source of truth & affected surfaces

- **Canonical record:** `<holder-state>/<terminal>/exit-record.json`, written atomically by `keep_provider` (`rust/loopflow-execution/src/transport/registry.rs`) as `ProviderReceipt { request: String, exit: ExitSettlement }`.
- **Consumers (all in `loopflow-execution`):**
  - `transport/hosted.rs`: `Hosted::read_provider` loads `exit_record` on terminal start/adopt/cycle and settles on live exit via `Settling::spawn` -> `harness::exit::settle_exit`, then removes `exit-record.json`.
  - `transport/registry.rs`:
    - `Unsettled::record`: settles provider exits missed while no server ran (`TerminalExit::Provider`) and idle stops (`TerminalExit::Idle`).
    - `Registry::end_for_idle`: verifies attachment ownership before asking the holder to end an idle provider.
    - `Registry::end_for_wake` / `end_child`: settles the previous child before cycling the terminal in place.
    - `Registry::take_up`: compares `receipt.request == held.request` so an exit from an older child during wake preparation does not masquerade as a clean exit for the replacement.
    - `Registry::readopt`: recovers provider child identity (`record_child`) after a server restart.
- **Sibling surfaces:** Held work sessions across all five harnesses (`claude`, `codex`, `opencode`, `pi`, `antigravity`) share `prepare_held_provider` -> `keep_provider` -> `ProviderReceipt` / `ExitSettlement`. Foreground chat sessions do not write `exit-record.json` and call `harness::exit::{observe_exit, finish_attachment}` directly; they are unaffected.
- **Absent / unreadable receipt behavior:** `ProviderReceipt::read` delegates to `hosted::read_kept`, which returns `None` (logging a warning on malformed/legacy JSON). For shells (no receipt) or an unreadable file, `Unsettled::record` still closes `held_terminals` in SQLite and removes the terminal directory; `end_for_wake` / `end_for_idle` fail explicitly rather than settling without a receipt.

## Boundaries & security

- No change to latency, concurrency, wire protocols, auth, secrets, outbound data, or untrusted input handling (`lf security-review` not needed).
- Existing post-LOO-1259 `exit-record.json` files on disk already include `"request"` and omit `"diagnostics"`, so live upgrades across `lf install` from any post-LOO-1259 build deserialize without disruption.
- No upgrade notes required under `release/unreleased/`.

## What goes

- `rust/loopflow-execution/src/transport/registry.rs`: delete `struct LegacyExitRecord`, `ProviderReceipt.capture`, legacy fallback merge in `ProviderReceipt::read`, and `#[serde(default)]` / `Option` wrapper on `ProviderReceipt.request`.
- `rust/loopflow-execution/src/harness/exit.rs`: delete `ExitSettlement.diagnostics`, dead diagnostics-line branch in `settle_exit`, and redundant `#[serde(default)]` on `ExitSettlement.capture_key`.
- `rust/loopflow-execution/src/harness/native_session.rs`: remove `diagnostics: None` initializer.
- `rust/loopflow-execution/src/transport/registry_tests.rs`: remove legacy JSON construction (`capture` object, `diagnostics` tuple, omitted `request`) in `write_receipt` and bare `ExitSettlement` serialization in `kept_exit_record`.
- **Exclusions:** Keep `Meta.direct` and holder adoption (`adopt`/`retry`/`readopt`), `terminal_holder/wire.rs` protocol compatibility, and `terminal_output.rs` foreground diagnostics output untouched.

## Passes

### Pass 1: Remove legacy exit receipt handling and verify current settlement paths

1. **`rust/loopflow-execution/src/harness/exit.rs` & `rust/loopflow-execution/src/harness/native_session.rs`**
   - Remove `ExitSettlement.diagnostics`, its dead check in `settle_exit`, and `#[serde(default)]` on `capture_key`.
   - Remove `diagnostics: None` from `prepare_held_provider` and `exit.rs` unit tests.
2. **`rust/loopflow-execution/src/transport/registry.rs`**
   - Delete `LegacyExitRecord` and `ProviderReceipt.capture`.
   - Change `ProviderReceipt.request` to `String` (no `#[serde(default)]`), update doc comment, and reduce `ProviderReceipt::read` to `super::hosted::read_kept(file)`.
   - Update `keep_provider` and simplify `take_up`'s request match to `receipt.is_none_or(|receipt| receipt.request == held.request)`.
3. **`rust/loopflow-execution/src/transport/registry_tests.rs`**
   - Update `write_receipt` in `a_cycle_keeps_the_view_and_the_next_child_can_still_be_recovered` to write a real `ProviderReceipt` with `request` and `ExitSettlement.capture_key`.
   - Update `kept_exit_record` to write a real `ProviderReceipt` (including `request` and `capture_key`), and assert capture `terminal.json` settlement as well as attachment completion and receipt cleanup across:
     - normal quit (add/verify explicit normal-quit settlement test with a current `ProviderReceipt`),
     - exit while no server ran followed by server restart (`an_exit_record_kept_while_no_server_ran_is_settled_by_the_next_one`),
     - adoption across server restart followed by normal quit (`a_server_taking_up_a_terminal_settles_the_exit_record_kept_beside_it`).
   - Add a focused test confirming a legacy pre-LOO-1259 receipt (nested `"capture": {"key": ...}` without `"request"`) returns `None` from `ProviderReceipt::read`.
4. **Verify**
   - Run `cargo fmt --check`, focused `loopflow-execution` tests (`harness::exit::`, `transport::registry::tests::`), and focused `loopflow` integration tests (`held_session_survives_server_restart`, `a_held_conversation_outlives_its_view`).
   - Probe confirmed baseline: `cargo test -p loopflow-execution --lib -- harness::exit:: transport::registry::tests::an_exit_record transport::registry::tests::a_server_taking_up_a_terminal_settles transport::registry::tests::a_cycle_keeps_the_view` passed (`6 passed; 0 failed`).
