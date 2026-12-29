# Plan: Guard peer SSH error builders and Machine admin naming helpers against blank or missing peer labels

## Outcome & demo

Unnamed (`label: None`) or blank-label (`label: Some("")` / `Some("   ")`) peer Machines no longer leak raw `home_...` IDs or empty target quotes (`''` / `'   '`) into `MachineReadingValue::Unreachable.reason` (or `lf machine state`, `lf ready`, and set-aside sentences) when SSH connections fail with a protocol incompatibility (`client::incompatible_on`) or exit before answering (`ssh::Pipe::ended`). Administrative naming helpers (`Machine::name()`, `machine.rs::label_of()`, and sibling `login::name()`) treat whitespace-only labels as absent instead of printing blank strings or broken `lf machine ... ''` suggestions.

**Demo (headless acceptance check):**

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test \
  -p loopflow-model --lib durable::tests && \
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test \
  -p loopflow-execution --lib machine:: && \
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test \
  -p loopflow --lib lf::commands::machine:: server::peers:: server::machines:: < /dev/null
```

This proves all unit tests pass across:
- `Machine::configured_label()` and `Machine::name()` on named, padded, blank, and unnamed Machines (`loopflow-model`).
- `client::incompatible_on`, `connection::repair_commands`, `client::unavailable_on`, `client::unanswered`, and `ssh::Pipe::ended` (exit 0, exit 2, non-zero exit, timeout) for named, unnamed, and blank-label peers (`loopflow-execution`).
- `machine.rs::label_of` and end-to-end `PeerPool::query` → `server::machines::resolve` producing `MachineReadingValue::Unreachable { reason, .. }` free of `home_...` and empty quotes (`loopflow`).

## Noun inventory

| Noun | Disposition | Reason |
| --- | --- | --- |
| `Machine.label` (`loopflow-model/src/durable.rs`) | survives | Canonical raw configured label from `~/.lf/config.yaml` (nullable; may be whitespace-only if hand-edited). |
| `Machine::configured_label(&self) -> Option<&str>` (`durable.rs`) | survives (replaces `client::check_target`) | Single predicate for whether `Machine` has a non-blank configured label, preserving the exact config key so CLI selectors (`find_machine`) and `shlex::try_quote` match verbatim. |
| `client::check_target` (`loopflow-execution/src/machine/client.rs`) | collapsed | Collapsed into `Machine::configured_label()`. |
| `Machine::name(&self) -> String` (`durable.rs`) | survives | Administrative fallback: returns `configured_label()` if present, else `self.id.to_string()` (never returns `""` or whitespace). |
| `connection::repair_commands` (`loopflow-execution/src/machine/connection.rs`) | survives (reshaped) | Takes `name: Option<&str>`; when `None`, omits `lf machine update ...` and keeps only the local install/update line (`Install its build here: ...` / `Update this Machine: lf install`). |
| `client::incompatible_on` (`loopflow-execution/src/machine/client.rs`) | survives (reshaped) | Uses `machine.configured_label()` instead of `machine.name()`, formatting unnamed/blank peers without raw IDs or `lf machine update` commands. |
| `ssh::Pipe::ended` (`loopflow-execution/src/machine/ssh.rs`) | survives (reshaped) | Uses `self.machine.configured_label()` instead of `self.machine.name()` across exit 0, non-zero exit, and timeout arms (exit 2 delegates to `incompatible_on`; exit 255 / signal continues to use `self.machine.route`). |
| `machine.rs::label_of` (`loopflow/src/lf/commands/machine.rs`) | survives (reshaped) | Display label for `lf machine ls` / `lf machine ls --check`: trimmed `configured_label()`, else trimmed `local_label()` when `machine.is_local()`, else `""`. |
| `login::name` (`loopflow-execution/src/machine/login.rs`) | survives (reshaped) | Sibling helper for `lf machine auth`: trimmed `configured_label()`, else trimmed `local_label()` when local, else `machine.route`. |
| `rental/recovery.rs` inline `machine.label.as_deref().unwrap_or(...)` | collapsed | Collapsed into `machine.name()`. |

No migration-only pieces, wire schema changes, or protocol revision bumps.

## Source of truth & affected surfaces

- **Source of truth:** `Machine` (`rust/loopflow-model/src/durable.rs`) hydrated from `~/.lf/config.yaml` and SQLite by `store::machines::present`. `Machine::configured_label(&self)` is the single check for a non-blank label; `Machine::name(&self)` builds the admin fallback on top of it.
- **Formatting contracts for unnamed or blank-label peers (`machine.configured_label() == None`):**
  - **`client::incompatible_on` + `connection::repair_commands(None, ...)`:**
    - With probed `version`: `"Machine runs lf {version}: {refusal.message}\n  {local_repair}"`
    - Without `version`: `"{refusal.message}\n  {local_repair}"`
    - `local_repair` is `"Install its build here: {pin}"` when `pinned_install_command(version)` succeeds, else `"Update this Machine: lf install"`.
    - Named peers keep exact existing output (`{name} runs lf {version}: ...\n  Update {name}: ...` / `Install {name}'s build here: ...`).
  - **`ssh::Pipe::ended`:**
    - `Ok(Some(2))`: delegates to `client::incompatible_on`.
    - `Ok(Some(255) | None)`: unchanged (`connection::transport_failure(&self.machine.route, said)` — uses SSH destination route, never label or ID).
    - `Ok(Some(0))`: `"Machine closed the connection before answering"` (plus `; the destination said: {said}` if non-empty).
    - `Ok(Some(code))`: `"remote lf exited with status {code} before answering"` (plus `; the destination said: {said}` if non-empty; omits `; check \`lf machine ls --check ...\``).
    - `Err(error)`: `"ssh did not exit: {error}"` (plus `; the destination said: {said}` if non-empty).
    - Named peers keep exact existing output.
  - **`client::verify_welcome` & `client::unavailable_on` error data:** `"machine_label": machine.configured_label()` (`null` instead of blank whitespace), `"machine_name": machine.name()` (falls back to ID, never blank). `server::machines::resolve` already masks `wrong_machine` errors with `"Peer did not identify the expected Machine"`.
  - **`machine.rs::label_of`:** trimmed `configured_label()` → if `machine.is_local()`, trimmed `local_label()` → else `""`.
  - **`server/machines.rs::named`:** reuses `machine.configured_label().map(|s| s.trim().to_owned())` with identical existing behavior.
- **Consumers verified:** `PeerPool::query`, `PeerSubscription::open`, `Connection::open_peer_named`, `Connection::fetch_peer`, `server::machines::resolve`, `lf machine state`, `lf ready`, `lf machine ls [--check]`, `lf machine auth`, `lf machine update`, and Desktop/Mobile `Unreachable.reason` consumers (wire type unchanged: `string`).

## Boundaries & security

- **Latency/recovery:** Unchanged. `incompatible_on` keeps the existing `HANDSHAKE` / `until` timeout on `probe_machine`; `Pipe::ended` keeps its `until` exit-wait bound.
- **Security & privacy:** Reduces accidental exposure of opaque `home_...` Machine IDs in human-facing `Unreachable.reason` strings and eliminates malformed empty shell-quoted arguments (`''`) in suggested commands. Does not alter SSH argument construction (`bounded_ssh_args`), authentication, credential forwarding, or server auth; `lf security-review` is not needed.

## What goes

- **Deleted symbol:** private `client::check_target` in `rust/loopflow-execution/src/machine/client.rs` (replaced by `Machine::configured_label`).
- **Exclusions:**
  - `MachineReading.label` wire contract and protocol revision (57) — already shipped in PR #2396 (`fa67ac`).
  - `lf machine ls` intentionally retains the `machine.id` column and `Machine::name()` intentionally falls back to `machine.id` for administrative targeting (`lf machine update <id>`, `lf machine ls --check <id>`).
  - `MachineRef::name()` / `Display for TaskOwner` (ownership display records, out of scope for peer SSH and Machine admin helpers).

## Passes

### Pass 1: Guard `Machine` naming helpers, `incompatible_on`, `Pipe::ended`, and `label_of` with tests

1. **`rust/loopflow-model/src/durable.rs`:** Add `Machine::configured_label(&self) -> Option<&str>` and update `Machine::name(&self)` to use it. Add unit tests for named, padded, empty, whitespace-only, and `None` labels.
2. **`rust/loopflow-execution/src/machine/connection.rs`:** Update `repair_commands` to take `name: Option<&str>`, omitting `lf machine update` when `None`. Update `report_version` to pass `Some(name)`. Add unit tests covering `Some` and `None` across pinned/unpinned and `local_first` flags.
3. **`rust/loopflow-execution/src/machine/client.rs`:** Delete `check_target`; update `incompatible_on`, `unavailable_on`, `unanswered`, and `verify_welcome` to use `machine.configured_label()`. Add unit tests for `incompatible_on`, `unavailable_on`, and `unanswered` with named, unnamed, and blank-label peers (both with and without probed version).
4. **`rust/loopflow-execution/src/machine/ssh.rs`:** Update `Pipe::ended` to use `self.machine.configured_label()`. Add unit tests exercising exit 0, exit 2, non-zero exit (with/without stderr), and timeout on named, unnamed, and blank-label peers.
5. **`rust/loopflow-execution/src/machine/login.rs` & `rust/loopflow-execution/src/rental/recovery.rs`:** Update `login::name` to use `machine.configured_label()` and replace open-coded `machine.label.as_deref().unwrap_or(machine.id.as_str())` in `rental/recovery.rs` with `machine.name()`.
6. **`rust/loopflow/src/lf/commands/machine.rs` & `rust/loopflow/src/server/machines.rs` & `rust/loopflow/src/server/peers.rs`:** Update `label_of` (and `server/machines.rs::named`) to use `machine.configured_label()`. Add unit tests for `label_of` (blank/unnamed local and remote) and an end-to-end fleet test in `server/peers.rs` or `server/machines.rs` verifying `Unreachable.reason` for unnamed and blank-label peers on non-zero exit and protocol refusal contains no `home_...` ID and no empty quotes.
7. Run the focused test suites in the demo command plus existing `machine_commands` incompatibility/exit tests (`an_lf_without_the_entry_names_its_version_and_update`, `a_peer_protocol_refusal_names_both_exact_build_repairs`, `an_lf_that_dies_before_answering_says_so_and_what_it_printed`).
