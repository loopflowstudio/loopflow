# LOO-1265 Plan: Remove the legacy held Session exit receipt reader

## Outcome & demo

Pre-LOO-1259 held-terminal exit receipts (`NativeExit` with nested `capture`, omitted `request`, and launcher `diagnostics`) and pre-LOO-1259 coexistence flags (`Meta.direct`) are no longer read or special-cased. `ProviderReceipt` and `ExitSettlement` represent only the current direct-launch receipt written by `keep_provider`, while direct Session exit settlement and holder adoption stay intact across all five harnesses (`claude`, `codex`, `opencode`, `pi`, `antigravity`) and Desktop shells.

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
| `Meta.direct` (`transport/registry.rs`) | **deleted** | Pre-LOO-1259 coexistence flag (`#[serde(default)]`) added only so `adopt`/`retry`/`readopt` left old CLI-re-exec launchers alone. Presence of `ProviderReceipt` (`exit-record.json`) already distinguishes direct held Sessions from Desktop shells in `readopt`, and removing `!meta.direct` from `adopt`/`retry` fixes orphaned Desktop shell cleanup when a server crashes between `create_terminal` and `client.start`. Existing post-LOO-1259 `meta.json` files containing `"direct"` deserialize cleanly (serde ignores unknown fields). |
| `Meta` (`transport/registry.rs`) | **survives** | Persists terminal start identity (`session: Option<LfSessionId>`, `request: String`) beside the holder so `readopt` restores `started`/`live` maps and `pending_terminal` resolves Session ownership before a slow holder answers. |
| `ProviderReceipt` (`transport/registry.rs`) | **survives** | Canonical on-disk receipt (`<holder-state>/<terminal>/exit-record.json`) pairing holder start `request` with flattened `ExitSettlement`. |
| `ExitSettlement` / `settle_exit` / `settle_idle_exit` (`harness/exit.rs`) | **survives** | Canonical direct Session exit settlement for normal quit, crash/signal, idle stop, wake replacement, and post-restart recovery. |

Migration-only pieces: none (no SQLite schema or wire DTO change).

## Source of truth & affected surfaces

- **Canonical record:** `<holder-state>/<terminal>/exit-record.json`, written atomically by `keep_provider` (`rust/loopflow-execution/src/transport/registry.rs`) as `ProviderReceipt { request: String, exit: ExitSettlement }`.
- **Terminal metadata:** `<holder-state>/<terminal>/meta.json`, written atomically by `Meta::write` as `Meta { session: Option<LfSessionId>, request: String }`.
- **Consumers (all in `loopflow-execution`):**
  - `transport/hosted.rs`: `Hosted::read_provider` loads `exit_record` on terminal start/adopt/cycle and settles on live exit via `Settling::spawn` -> `harness::exit::settle_exit`, then removes `exit-record.json`.
  - `transport/registry.rs`:
    - `Unsettled::record`: settles provider exits missed while no server ran (`TerminalExit::Provider`) and idle stops (`TerminalExit::Idle`).
    - `Registry::end_for_idle`: verifies attachment ownership before asking the holder to end an idle provider.
    - `Registry::end_for_wake` / `end_child`: settles the previous child before cycling the terminal in place.
    - `Registry::take_up`: compares `receipt.request == held.request` so an exit from an older child during wake preparation does not masquerade as a clean exit for the replacement.
    - `Registry::readopt`: recovers provider child identity (`record_child`) whenever `ProviderReceipt::read` finds `exit-record.json` (present for held Sessions, absent for Desktop shells).
    - `Registry::adopt` / `Registry::retry`: settles any `held_terminals` row (Session or Desktop shell) absent from a live holder's inventory once it answers.
- **Sibling surfaces:** Held work sessions across all five harnesses (`claude`, `codex`, `opencode`, `pi`, `antigravity`) share `prepare_held_provider` -> `keep_provider` -> `ProviderReceipt` / `ExitSettlement`. Foreground chat sessions do not write `exit-record.json` and call `harness::exit::{observe_exit, finish_attachment}` directly; they are unaffected. Desktop shells (`Registry::start`) write `meta.json` with `session: None` and no `exit-record.json`.
- **Absent / unreadable receipt behavior:** `ProviderReceipt::read` delegates to `hosted::read_kept`, which returns `None` (logging a warning on malformed/legacy JSON). For shells (no receipt) or an unreadable file, `Unsettled::record` still closes `held_terminals` in SQLite and removes the terminal directory; `end_for_wake` / `end_for_idle` fail explicitly rather than settling without a receipt.

## Boundaries & security

- No change to latency, concurrency, wire protocols, auth, secrets, outbound data, or untrusted input handling (`lf security-review` not needed).
- Existing post-LOO-1259 `exit-record.json` files on disk already include `"request"` and omit `"diagnostics"`, and serde ignores `"direct"` in existing `meta.json` files, so live upgrades across `lf install` from any post-LOO-1259 build deserialize without disruption.
- No upgrade notes required under `release/unreleased/`.

## What goes

- `rust/loopflow-execution/src/transport/registry.rs`:
  - Delete `struct LegacyExitRecord`, `ProviderReceipt.capture`, legacy fallback merge in `ProviderReceipt::read`, and `#[serde(default)]` / `Option` wrapper on `ProviderReceipt.request`.
  - Delete `Meta.direct` from `Meta`, `Registry::start`, `Registry::start_session`, and remove its guards in `adopt`, `retry`, and `readopt`.
- `rust/loopflow-execution/src/harness/exit.rs`: delete `ExitSettlement.diagnostics`, dead diagnostics-line branch in `settle_exit`, and redundant `#[serde(default)]` on `ExitSettlement.capture_key`.
- `rust/loopflow-execution/src/harness/native_session.rs`: remove `diagnostics: None` initializer.
- `rust/loopflow-execution/src/transport/registry_tests.rs`: remove legacy JSON construction (`capture` object, `diagnostics` tuple, omitted `request`) in `write_receipt`, bare `ExitSettlement` serialization in `kept_exit_record`, and `direct: false` in `Meta` literal.
- **Exclusions:** Keep `terminal_holder/wire.rs` and `transport/held.rs` older-holder wire compatibility, `native-client.json` separate from `exit-record.json`, and `terminal_output.rs` foreground diagnostics output untouched.

## Passes

### Pass 1: Remove legacy exit receipt handling and `Meta.direct`, and verify current settlement paths

1. **`rust/loopflow-execution/src/harness/exit.rs` & `rust/loopflow-execution/src/harness/native_session.rs`**
   - Remove `ExitSettlement.diagnostics`, its dead check in `settle_exit`, and `#[serde(default)]` on `capture_key`.
   - Remove `diagnostics: None` from `prepare_held_provider` and `exit.rs` unit tests.
2. **`rust/loopflow-execution/src/transport/registry.rs`**
   - Delete `LegacyExitRecord` and `ProviderReceipt.capture`.
   - Change `ProviderReceipt.request` to `String` (no `#[serde(default)]`), update doc comment, and reduce `ProviderReceipt::read` to `super::hosted::read_kept(file)`.
   - Update `keep_provider` and simplify `take_up`'s request match to `receipt.is_none_or(|receipt| receipt.request == held.request)`.
   - Delete `Meta.direct`: remove the field from `Meta`, `Registry::start`, and `Registry::start_session`; remove the `if place.claimed() && !Meta::read(...).is_some_and(|meta| meta.direct)` skip in `adopt`, the `&& Meta::read(...).is_some_and(|meta| meta.direct)` filter in `retry`, and the `if meta.direct` guard in `readopt` (leaving `if let Some(record) = ProviderReceipt::read(...)` directly).
3. **`rust/loopflow-execution/src/transport/registry_tests.rs`**
   - Remove `direct: false` from `Meta` construction in `adoption_filters_history_across_a_holder_gap_before_admitting_a_viewer`.
   - Update `write_receipt` in `a_cycle_keeps_the_view_and_the_next_child_can_still_be_recovered` to write a real `ProviderReceipt` with `request` and `ExitSettlement.capture_key`.
   - Update `kept_exit_record` to write a real `ProviderReceipt` (with matching `request` and `capture_key`), and assert capture `terminal.json` settlement as well as attachment completion and receipt cleanup across:
     - normal quit while the server hosts the terminal (explicit normal-quit settlement test with a current `ProviderReceipt`),
     - exit while no server ran followed by server restart (`an_exit_record_kept_while_no_server_ran_is_settled_by_the_next_one`),
     - adoption across server restart followed by normal quit (`a_server_taking_up_a_terminal_settles_the_exit_record_kept_beside_it`), also verifying `readopt` recovers provider child identity and accepts a pre-LOO-1265 `meta.json` containing `"direct": true`.
   - Add focused tests confirming:
     - a legacy pre-LOO-1259 receipt (nested `"capture": {"key": ...}` without `"request"`) returns `None` from `ProviderReceipt::read`,
     - a stale wake-preparation receipt on restart (`receipt.request != held.request` in `take_up`) settles the prepared attachment as killed (`SIGKILL` / 137) even when the old child exited `0`,
     - an orphaned `held_terminals` row absent from a live holder's inventory (e.g. Desktop shell crash between `create_terminal` and `client.start`) is settled by `adopt`.
4. **Verify**
   - Run `cargo fmt --check`, focused `loopflow-execution` tests (`harness::exit::`, `transport::registry::tests::`), and focused `loopflow` integration tests (`held_session_survives_server_restart`, `a_held_conversation_outlives_its_view`).
   - Probe confirmed baseline: `cargo test -p loopflow-execution --lib -- harness::exit:: transport::registry::tests::an_exit_record transport::registry::tests::a_server_taking_up_a_terminal_settles transport::registry::tests::a_cycle_keeps_the_view` passed (`6 passed; 0 failed`).

## Deferred findings

- **Separate outcome (small-to-medium):** Retire older-holder wire compatibility in `terminal_holder/wire.rs` and `transport/held.rs` (`ChildIdentity.started_at: Option<i64>`, `supports_end()`, `holder_revision >= 3`, `revision >= 2`) once pre-rev-5 holders are no longer supported.
- **Note (no change):** Keep `exit-record.json` and `native-client.json` separate files in `<holder-state>/<terminal>/` because `native-client.json` is removed when `finish_client` drains the exit line while `exit-record.json` remains until `Settling` commits.
- **Note (no change):** `Unsettled::record` re-reading `exit-record.json` after `take_up` checks `receipt.request == held.request` is intentional to keep `Unsettled` lightweight across settlement retries.
