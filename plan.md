# Plan: Guard peer SSH error builders and Machine admin naming helpers against blank or missing peer labels

## Outcome & demo

Unnamed (`label: None`) or blank-label (`label: Some("")` / `Some("   ")`) peer Machines no longer leak raw `home_...` IDs or empty target quotes (`''` / `'   '`) into `MachineReadingValue::Unreachable.reason` (or `lf machine state`, `lf ready`, and set-aside sentences) when SSH connections fail with a protocol incompatibility (`client::incompatible_on`) or exit before answering (`ssh::Pipe::ended`). Hydration (`store::machines::present`) stops blank `config.machines` keys from entering `Machine.label` or shadowing valid aliases, `Machine::name()` treats whitespace-only labels as absent, and one shared display-label helper (`store::machines::display_label`) replaces the three divergent copies across `server::machines::named`, `lf machine ls [--check]`, and `machine::login::name` so admin listings never print blank columns or leading whitespace.

**Demo (headless acceptance check):**

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test \
  -p loopflow-model --lib durable::tests < /dev/null && \
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test \
  -p loopflow-execution --lib -- machine:: store::machines:: < /dev/null && \
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo test \
  -p loopflow --lib -- lf::commands::machine:: server::peers:: server::machines:: < /dev/null
```

Cargo accepts one positional filter. Pass multiple filters to libtest after `--`. The CLI fixtures live under `-p loopflow --test integration -- machine_commands::…`.

This proves all unit tests pass across:
- `Machine::configured_label()` and `Machine::name()` on named, padded, blank, and unnamed Machines (`loopflow-model`).
- `store::machines::present` ignoring blank `config.machines` keys (including when a valid alias also exists for the same `MachineId`) and `store::machines::display_label` across named, padded, blank, unnamed local, and unnamed remote Machines (`loopflow-execution`).
- `client::incompatible_on`, `connection::repair_commands`, `client::unavailable_on`, `client::unanswered`, `client::verify_welcome`, and `ssh::Pipe::ended` (exit 0, exit 2, non-zero exit, timeout) for named, unnamed, and blank-label peers (`loopflow-execution`).
- `lf machine ls` / `lf machine ls --check` formatting for unnamed/blank peers and end-to-end `PeerPool::query` → `server::machines::resolve` producing `MachineReadingValue::Unreachable { reason, .. }` free of `home_...` and empty quotes (`loopflow`).

## Noun inventory

| Noun | Disposition | Reason |
| --- | --- | --- |
| `Machine.label` (`loopflow-model/src/durable.rs`) | survives | Canonical raw configured label from `~/.lf/config.yaml` (nullable; may still hold whitespace if constructed or deserialized from a hub `RentalRoute`). |
| `Machine::configured_label(&self) -> Option<&str>` (`durable.rs`) | survives (replaces `client::check_target`) | Single model invariant for a non-blank configured label, preserving the exact config key so CLI selectors (`find_machine`) and `shlex::try_quote` match verbatim while peer SSH errors can omit `home_...` IDs and `lf machine ...` commands when `None`. |
| `client::check_target` (`loopflow-execution/src/machine/client.rs`) | collapsed | Collapsed into `Machine::configured_label()`. |
| `Machine::name(&self) -> String` (`durable.rs`) | survives | Administrative fallback: returns `configured_label()` if present, else `self.id.to_string()` (never returns `""` or whitespace). Distinct from `configured_label()` because admin commands (`lf machine update`, `probe_machine`, `rental::recovery`, `forward`, `plan_sync`) always need a non-empty target and accept `home_...` IDs. |
| `store::machines::display_label(machine: &Machine) -> Option<String>` (`loopflow-execution/src/store/machines.rs`) | survives (replaces `machine.rs::label_of` and duplicated `trimmed` + `local_label()` logic) | Single owner of human display-label resolution: trimmed `configured_label()`, else trimmed `local_label()` when `machine.is_local()`, else `None`. Shared by `server::machines::named`, `lf::commands::machine` (`ls` / `ls --check`), and `machine::login::name`. |
| `machine.rs::label_of` (`loopflow/src/lf/commands/machine.rs`) | collapsed | Collapsed into `store::machines::display_label`. Eliminates the blank-string fallback that dropped peer identity in `lf machine ls --check` and printed leading spaces in `lf machine ls`. |
| `store::machines::present` (`loopflow-execution/src/store/machines.rs`) | survives (reshaped) | Hydration boundary from `config.yaml` + SQLite: ignores blank `config.machines` keys when resolving `Machine.label` while keeping `declared` separate so blank-only entries stay visible as unnamed peers and never shadow valid aliases (which sort after whitespace in `BTreeMap`). |
| `connection::repair_commands` (`loopflow-execution/src/machine/connection.rs`) | survives (reshaped) | Takes `name: Option<&str>`; when `None`, omits `lf machine update ...` and keeps only the capitalized local install/update line (`Install its build here: ...` / `Update this Machine: lf install`). |
| `client::incompatible_on` (`loopflow-execution/src/machine/client.rs`) | survives (reshaped) | Uses `machine.configured_label()` instead of `machine.name()`, formatting unnamed/blank peers without raw IDs or `lf machine update` commands. |
| `ssh::Pipe::ended` (`loopflow-execution/src/machine/ssh.rs`) | survives (reshaped) | Uses `self.machine.configured_label()` instead of `self.machine.name()` across exit 0, non-zero exit, and timeout arms (exit 2 delegates to `incompatible_on`; exit 255 / signal continues to use `self.machine.route`). |
| `login::name` (`loopflow-execution/src/machine/login.rs`) | survives (reshaped) | Thin caller of `store::machines::display_label(machine).unwrap_or_else(|| machine.route.clone())` for `lf machine auth` diagnostics. |
| `rental/recovery.rs` inline `machine.label.as_deref().unwrap_or(...)` | collapsed | Collapsed into `machine.name()`. |

No migration-only pieces, wire schema changes, or protocol revision bumps.

## Source of truth & affected surfaces

- **Source of truth:**
  - `store::machines::present` (`rust/loopflow-execution/src/store/machines.rs`) is the hydration boundary from `~/.lf/config.yaml` and SQLite: it ignores blank `config.machines` keys when resolving `label` (while checking `declared` separately so a blank-only entry does not cause `machines()` to return `NotFound` and a blank key never shadows a non-blank alias for the same `MachineId`).
  - `Machine::configured_label(&self)` (`rust/loopflow-model/src/durable.rs`) is the single model-level check for a non-blank label (defense-in-depth for deserialized `RentalRoute` or constructed structs); `Machine::name(&self)` builds the admin fallback on top of it.
  - `store::machines::display_label(&Machine) -> Option<String>` (`rust/loopflow-execution/src/store/machines.rs`) is the single owner of display-label resolution (trimmed `configured_label()`, else trimmed `local_label()` when local, else `None`).
- **Formatting contracts for unnamed or blank-label peers (`machine.configured_label() == None`):**
  - **`client::incompatible_on` + `connection::repair_commands(None, ...)`:**
    - With probed `version`: `"Machine runs lf {version}: {refusal.message}\n  {local_repair}"`
    - Without `version`: `"{refusal.message}\n  {local_repair}"`
    - `local_repair` is always capitalized (`"Install its build here: {pin}"` when `pinned_install_command(version)` succeeds, else `"Update this Machine: lf install"`), regardless of `local_first`.
    - Named peers keep exact existing output (`{name} runs lf {version}: ...\n  Update {name}: ...` / `Install {name}'s build here: ...`).
  - **`ssh::Pipe::ended`:**
    - `Ok(Some(2))`: delegates to `client::incompatible_on`.
    - `Ok(Some(255) | None)`: unchanged (`connection::transport_failure(&self.machine.route, said)` — uses SSH destination route or hashed rental alias, never label or ID).
    - `Ok(Some(0))`: `"Machine closed the connection before answering"` (plus `; the destination said: {said}` if non-empty).
    - `Ok(Some(code))`: `"remote lf exited with status {code} before answering"` (plus `; the destination said: {said}` if non-empty; omits `; check \`lf machine ls --check ...\``).
    - `Err(error)`: `"ssh did not exit: {error}"` (plus `; the destination said: {said}` if non-empty).
    - Named peers keep exact existing output.
  - **`client::verify_welcome` & `client::unavailable_on`:**
    - Error `data`: `"machine_label": machine.configured_label()` (`null` instead of blank whitespace), `"machine_name": machine.name()` (falls back to ID, never blank).
    - `verify_welcome` message: when `configured_label()` is `Some(name)`, `"{name} is unavailable: the peer welcome did not identify Machine {id}"`; when `None`, `"The peer welcome did not identify Machine {id}"` (avoids duplicating `home_...` on direct CLI / subscription paths while `server::machines::resolve` continues to mask `wrong_machine` errors with `"Peer did not identify the expected Machine"`).
  - **`lf machine ls` & `lf machine ls --check` (`rust/loopflow/src/lf/commands/machine.rs`):**
    - `print_machine`: uses `display_label(machine)`: when `Some(label)`, prints `"{label}{here}  {route}  {id}"`; when `None`, prints `"{route}{here}  {id}"` (no leading two-space blank column).
    - `lf machine ls --check`: uses `display_label(&status.machine).unwrap_or_else(|| status.machine.id.to_string())` so unnamed/blank-label peers print their copy-pasteable `home_...` ID instead of a blank column (matching `report_version(&status.machine.name(), version)` right below it).
  - **`server/machines.rs::named`:** calls `store::machines::display_label(machine)` directly with identical wire behavior.
  - **`login::name`:** calls `store::machines::display_label(machine).unwrap_or_else(|| machine.route.clone())`.
- **Consumers verified:** `PeerPool::query`, `PeerSubscription::open`, `Connection::open_peer_named`, `Connection::fetch_peer`, `server::machines::resolve`, `lf machine state`, `lf ready`, `lf machine ls [--check]`, `lf machine auth`, `lf machine update`, and Desktop/Mobile `Unreachable.reason` consumers (wire type unchanged: `string`).

## Boundaries & security

- **Latency/recovery:** Unchanged. `incompatible_on` keeps the existing `HANDSHAKE` / `until` timeout on `probe_machine`; `Pipe::ended` keeps its `until` exit-wait bound.
- **Security & privacy:** Reduces accidental exposure of opaque `home_...` Machine IDs in human-facing `Unreachable.reason` strings and eliminates malformed empty shell-quoted arguments (`''`) in suggested commands. Does not alter SSH argument construction (`bounded_ssh_args`), authentication, credential forwarding, or server auth; `lf security-review` is not needed.

## What goes

- **Deleted symbols:**
  - private `client::check_target` in `rust/loopflow-execution/src/machine/client.rs` (replaced by `Machine::configured_label`).
  - private `label_of` in `rust/loopflow/src/lf/commands/machine.rs` (replaced by `store::machines::display_label`).
- **Exclusions:**
  - `MachineReading.label` wire contract and protocol revision (56) — already shipped in PR #2396 (`fa67ac`).
  - `lf machine ls` / `lf machine ls --check` intentionally retain `machine.id` for administrative targeting (`lf machine update <id>`, `lf machine ls --check <id>`).
  - `MachineRef::name()` / `Display for TaskOwner` and ownership/history label maps (`origin_labels`, `machine_names`) — outside peer SSH and Machine admin naming scope (tracked under Deferred findings).

## Passes

Pass 1 complete in `93e3271446`. All focused tests passed, including the CLI check by ID when a hand-edited blank alias is the only declaration.

Concept review pass 1 (`advance`): audited the full Machine naming, store hydration, peer SSH error builder, and admin CLI area in `.lf/scratch/concept-review.page.html`. Every Task outcome requirement holds at `93e3271446`; all noun dispositions hold; no findings meet the `## Review targets` bar.

## Deferred findings

- **Multi-alias deduplication in `store::machines::machines()` (`separate outcome`, small):** `machines()` iterates `config.machines.values()` and re-calls `present()` by ID, so a `MachineId` with both a blank key and a real alias (or two real aliases) prints twice in `lf machine ls` (and secondary aliases cannot be matched by `find_machine`). `server::machines::roster()` already deduplicates by ID; changing `machines()` requires revisiting `aliases_of_one_machine_keep_the_same_saved_observation`.
- **Ownership & history label maps (`separate outcome`, small):** `store::machines::origin_labels`, `store::ownership::machine_names`, `MachineRef::name()`, and `Display for TaskOwner` still pass through whitespace-only labels if present in `config.yaml` or stored ownership entries. Kept out of this Task (outside peer SSH and Machine admin naming scope).
- **`Pipe::ended` named non-zero exit wording (`separate outcome`, small):** `lf --machine {name} exited with status {code} before answering` uses pre-CLI-v2 `--machine` syntax and does not quote labels containing spaces (e.g., `"Fixture Mini"`). Existing test `an_lf_that_dies_before_answering_says_so_and_what_it_printed` pins the named wording; leave unchanged here.
- **Strict YAML rejection of blank `config.machines` keys (`separate outcome`, medium, irreversible UX choice):** Rejecting blank keys during `config.yaml` parsing would break startup for hand-edited files instead of degrading gracefully to an unnamed Machine; soft normalization in `present` + `configured_label()` is safer.
- **Padded key prose vs shell selector (`note`, speculative):** `configured_label()` preserves exact untrimmed keys so `find_machine` and `shlex::try_quote` match verbatim; if a hand-edited YAML key has leading/trailing spaces (e.g., `" mini "`), error prose echoes those spaces while `display_label()` trims them. Low value to split prose vs selector inside SSH errors unless padded keys occur in real configs.
