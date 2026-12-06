# Plan: Reach Linear from a Machine driven over SSH

## Outcome & demo

A macOS Machine driven over SSH (`ssh mini-heart`, `lf --machine mini`, or headless `lf server`) reads and writes its stored tracker credentials without requiring an unlocked macOS login Keychain, so `lf task create` and `lf task sync` publish Tasks to Linear (and Asana) from SSH sessions. When an existing encrypted credential cannot be decrypted (for example, a Mac mini upgrading from `v0.16.1` with a locked login Keychain), `lf machine logins` reports `unknown` instead of `signed in`, and `lf task sync` surfaces the actionable key-retrieval cause instead of swallowing it as `"Could not read the credential"`.

**Concrete headless acceptance check (demo):**
Run focused integration and unit checks (no `LF_PROVIDER_TOKEN_KEY_PATH` override, with a stand-in `security` executable on `PATH` returning exit `36` for a locked macOS login Keychain):
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib store::token_key:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib ops::linear::oauth_tests:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow --test machine_credentials < /dev/null
```
Specifically, an end-to-end headless test in `machine_credentials` / `token_key` proves:
1. With a locked Keychain (`security` exiting `36`), a fresh Machine receives a Linear credential (`lf machine credentials receive`), writes `~/.lf/provider-token.key` with mode `0600`, reports `linear` as `signed_in` in `lf machine logins --json`, and resolves/publishes a queued Task via `lf task sync <id>` against a local mock GraphQL server.
2. With a `v0.16.1`-style encrypted `provider_tokens` row, missing `provider-token.key`, and locked Keychain (`exit 36`), `lf machine logins --json` reports `linear` as `unknown` (not `signed_in`), `lf task sync` reports the key-retrieval reason, a single unlocked Keychain read retains `~/.lf/provider-token.key` (`0600`), and subsequent locked-Keychain SSH calls succeed.
3. Without unlocking Keychain, `lf machine logout linear` followed by credential install clears the trapped row, creates `~/.lf/provider-token.key`, and succeeds.

**What a person runs on the Mac mini after installing the build there (the agent never installs on a live Machine):**
```text
laptop$ ssh mini-heart
mini$ ls -l ~/.lf/provider-token.key          # -rw------- once the Machine server has made one tracker pass
mini$ lf machine logins | grep linear         # linear  signed in  <account>
mini$ lf task create --wave coverage --no-run 'ssh publication check' && lf task sync <id>
<id>: nothing open                            # and the issue exists in Linear
```

## Why this happened (history & rejected alternatives)

- **History:** PR `#541` encrypted `provider_tokens` in SQLite using a macOS Keychain key with file fallback. PR `#1493` (`f72bc3ab9d`) deliberately moved macOS to retain the encryption key atomically in an owner-only (`0600`) `~/.lf/provider-token.key` so remote Macs work over SSH without an unlocked login Keychain. PR `#2081` (`03907e4313`, shipped in `v0.16.1` on 2026-12-03) reverted macOS to Keychain-only and actively deleted `~/.lf/provider-token.key`. Three days later, `ssh mini-heart` broke `lf task create` / `lf task sync` on the Mac mini.
- **Why we reject per-launch `forward.env` (like `CLAUDE_CODE_OAUTH_TOKEN`):** Raw `ssh mini-heart`, `lf task create --no-run`, `lf task sync`, and `lf server`'s 15s background `watch_trackers` loop do not carry `forward.env` (which only runs on agent launches). Linear and Asana use OAuth with rotating refresh grants in SQLite, not static API keys (`Provider::api_key_configure_error`).
- **Observed on `mini-heart` (2026-12-06 16:18 UTC, `v0.16.1`, read-only):** the Machine server runs as LaunchAgent `gui/<uid>/com.loopflow.server` under a console login and reaches Linear: the `provider_tokens` row was refreshed at 02:46 UTC and tracker actions were sent at 16:16 UTC. In the ssh session `security find-generic-password … -w` exits `36` and `~/.lf/provider-token.key` is absent. Only `lf` processes started in an ssh session fail; they stamped `Could not read the credential` on 4,283 `tracker_actions` rows (4,266 already `confirmed` by the server).
- **Why we reject routing only tracker sync through the Machine server while keeping Keychain-only:** it would fix `lf task sync` and the post-create sync, but three other ssh-session paths read or write the key in their own process: `lf machine credentials receive` (how `lf machine login linear <machine>` installs a login), `provider_auth::provider_env_vars` at launch (`stored provider credentials are unavailable` in the mini's `lf.log`), and `lf machine logins`. Serving the key over the same-user `~/.lf/server.sock` would be the same OS-user boundary as a `0600` file. Single ownership of tracker I/O is still the right model; it is a separate outcome (see `## Deferred findings`).
- **Committed mechanism:** Unify macOS and Linux onto one retained owner-only (`0600`) key file (`~/.lf/provider-token.key`), retaining any existing Keychain/`secret-tool` key once on first readable access, isolating custom `LF_HOME` stores from the host keyring, verifying decryption in `lf machine logins`, and preserving safe key-retrieval diagnostics in `ops::linear`.

## Source of truth & affected surfaces

- **Canonical key & credential store:**
  - Encrypted tokens live in `$LF_HOME/loopflow.db` table `provider_tokens` (`encrypted = 1`, AES-256-GCM).
  - The 32-byte key lives in `$LF_HOME/provider-token.key` (mode `0600`), or `LF_PROVIDER_TOKEN_KEY_PATH` when explicitly set.
  - **Migration-only:** the macOS Keychain item (`security find-generic-password`) is a read-only source for the default `~/.lf` home when `~/.lf/provider-token.key` is absent. It serves `v0.16.1` installs and leaves with a removal Task about 30 days after release; that Task also deletes the Keychain item. Until then the item stays (a `v0.16.1` process still running needs it). Custom `LF_HOME` homes (`store::custom_home_selected()`), `LF_PROVIDER_TOKEN_KEY_PATH`, and `cfg!(test)` never touch the Keychain, so tests and private installs cannot copy the real key into their homes.
  - The Linux `secret-tool` read is deleted: it served installs older than `#1493` (2026-10-08), past the staged window.
- **Every consumer & sibling provider/tracker/host trace:**
  - **Linear & Asana (`ops/linear.rs::resolve_planning_token`, `ops/tracker.rs::asana`, `server/plan_sync.rs::watch_trackers`, `ops/task.rs::task_sync`, `ops/task.rs::sync_admitted`):** Both trackers share `resolve_planning_token(Provider::Linear | Provider::Asana)` -> `store.get_provider_token` -> `token_key::encryption_key()`. Both work identically in GUI, LaunchAgent, and SSH once `~/.lf/provider-token.key` is retained.
  - **Remote credential transfer (`machine/credentials.rs::receive`):** `lf machine login linear <machine>` runs `lf machine credentials receive` over SSH stdin -> calls `get_provider_token` and `upsert_provider_token`. Works on fresh headless Macs with locked Keychain (creates `~/.lf/provider-token.key` when `has_encrypted_tokens()` is `false`).
  - **Login status (`machine/login.rs::service_login`):** Currently calls `store.provider_auth_snapshot(provider)` (unencrypted metadata only), falsely reporting `linear signed in` when decryption fails. Change to call `store.get_provider_token(provider.as_str())`: active non-empty unexpired token -> `SignedIn`; missing/expired -> `SignedOut` (the same rule as today's snapshot); decryption/key error -> `Unknown` with the fix in the `account` column, e.g. `stored login unreadable; lf machine login linear` (the column already carries `CLAUDE_CODE_OAUTH_TOKEN has no value here`). `credentials::remote_has` matches only `SignedIn` rows, so it no longer skips re-login. `LoginRow` wire DTO is unchanged; no Swift mirror exists.
  - **Tracker status (`lf/commands/tracker.rs::local_tracker_reading`):** Keeps `SqliteStore::provider_auth_snapshot` for `needs_sign_in` (checks row absence) so unreadable-key errors recorded in `tracker_actions.error` stay visible instead of being stripped as "No credential found".
  - **Other SQLite-backed providers & agent launches (chat vs work sessions):** `provider_auth::provider_env_vars` / `configure_provider_env` (`provider_auth/mod.rs:2401-2431`) read `store.list_provider_tokens()` for `GH_TOKEN` and `OPENCODE_API_KEY` on both chat and work session launches; unified file-backed keys fix SSH launches for these too.
  - **Sibling native/forwarded providers (unchanged, verified):**
    - `GitHub` (`gh`): `lf machine login github` already writes file-backed `~/.config/gh/hosts.yml` (`--insecure-storage`, `0600`).
    - `Codex`: file-backed `~/.codex/auth.json` (`0600`).
    - `OpenCode` OAuth: file-backed OpenCode auth store.
    - `Claude` remote: forwarded per-launch via `CLAUDE_CODE_OAUTH_TOKEN` in `forward.env` (never stored in SQLite).
    - **Linux / Modal / Daytona rentals:** Already use `~/.lf/provider-token.key` (`0600`); `rental::prepare` intentionally excludes Linear/Asana because rentals sync via the plan hub.
- **Absent / error states:**
  - No `provider_tokens` row -> `Ok(None)` -> `SignedOut` / `"No Linear credential found..."` (key is never read or created on empty reads).
  - Key file missing + `has_encrypted_tokens() == true` + Keychain locked or item missing -> **fail closed** (`TokenCryptoError::KeyRetrieval`), never generate a mismatched key. `lf machine logins` reports `unknown`; `ops/linear.rs` preserves the safe key-retrieval message (telling the operator to unlock the login Keychain once or run `lf machine logout <provider>` then `lf machine login <provider>`).
  - `lf machine logout <provider>` deletes the row via `delete_provider_token` without reading `token_key`, so a headless Machine trapped on a `v0.16.1` Keychain key can always recover without unlocking Keychain.

## Boundaries & security

- **Security and privacy note (`lf security-review` recommended before publishing):**
  - **What changes:** On macOS, the AES-256-GCM key for SQLite `provider_tokens` is retained in `~/.lf/provider-token.key` (`0600`, written atomically via `NamedTempFile` + `sync_all` + `persist_noclobber`) instead of macOS Keychain-only.
  - **Threat-model justification:** Loopflow's containment boundary is the OS user (`docs/security.md`). Under `#2081`, the Keychain item was written with `-T /usr/bin/security`, so any same-user process in a GUI session could already read it without a prompt, while SSH sessions and headless Mac minis broke. Keeping tokens encrypted in SQLite with a separate `0600` key file protects raw database copies/dumps while matching Linux, `gh --insecure-storage`, Codex, OpenCode, and Doppler on the same OS-user boundary.
  - **Secret handling invariant:** `TokenCryptoError` variants contain only static descriptions, I/O errors, or actionable recovery guidance — never key bytes, ciphertext, or token values. `ops/linear.rs` only surfaces `StoreError::InvalidData` decryption/key-retrieval diagnostics, never raw SQLite/token bytes.
  - **Unchanged boundaries:** Modal and Daytona credential forwarding, telemetry and outbound data, mobile and Tailscale server auth, and install/release publishing do not change.
- **Operational bounds & recovery:**
  - `CACHED_KEY` is deleted. The key is a 43-byte file read, and a process that reads the file each time notices when it is gone. This matters during upgrade: a `v0.16.1` process still running (an old held Session, an unrestarted server) deletes `~/.lf/provider-token.key` whenever the Keychain holds the same key. The new Machine server, which can read the Keychain, writes it back on its next tracker pass (15s) instead of holding a cached key over a missing file while ssh sessions fail closed.
  - Reading `~/.lf/provider-token.key` avoids spawning `/usr/bin/security` on every CLI invocation.

## What goes

- Delete macOS Keychain-only write/migration paths in `rust/loopflow-execution/src/store/token_key.rs`:
  - `load_or_create_macos_key`
  - `store_or_load_macos_keychain_key`
  - Obsolete test `macos_stores_key_in_keychain_only_and_migrates_legacy_file`
  - `CACHED_KEY`
  - `load_key_from_secret_tool`, `command_available`, and the Linux arm of `load_key_from_platform`
- Delete unused async wrapper `Store::provider_auth_snapshot` in `rust/loopflow-execution/src/store/mod.rs` (once `machine/login.rs` switches to `get_provider_token`; keep `SqliteStore::provider_auth_snapshot` for `tracker.rs` and `opening.rs`).
- **Exclusions:** No SQLite schema migration, no Wire DTO or Swift mirror changes, no changes to `forward.env` / `CLAUDE_CODE_OAUTH_TOKEN`, and no changes to `rental.rs`.

## Passes

### Pass 1: Unify `token_key.rs` onto retained `0600` file storage on macOS and Linux
- Replace the macOS/non-macOS split in `rust/loopflow-execution/src/store/token_key.rs` with one `load_or_create_retained_key` path:
  - Isolate `cfg!(test)`, `LF_PROVIDER_TOKEN_KEY_PATH`, and `crate::store::custom_home_selected()` to file-only (never touch OS keyring).
  - Read existing `~/.lf/provider-token.key` first without touching Keychain.
  - When absent on macOS, read the Keychain item and retain it atomically in `~/.lf/provider-token.key` (`0600`). No cache: every call starts at the file.
  - When the Keychain is unavailable/locked (or on Linux) and `!has_encrypted_tokens()`, create a fresh key file (`0600`); when `has_encrypted_tokens()` is `true`, fail closed with an actionable `TokenCryptoError::KeyRetrieval` naming both recovery paths (unlock Keychain once, or `lf machine logout` + `lf machine login`).
- Replace the `#2081` Keychain-only test with unit tests covering file-first bypass, one-time Keychain retention to `0600`, fresh creation under locked Keychain (`exit 36`), fail-closed under locked/empty Keychain with existing encrypted tokens, custom `LF_HOME` isolation, and one process re-retaining the file after it is deleted underneath it (the `v0.16.1` straggler case).
- **Check:** `cargo test -p loopflow-execution --lib store::token_key::`

### Pass 2: Honest `lf machine logins`, preserved `ops/linear.rs` diagnostics, and end-to-end tests
- Update `service_login` in `rust/loopflow-execution/src/machine/login.rs` to call `store.get_provider_token(provider.as_str()).await` and map unreadable/decryption errors to `LoginState::Unknown` with the fix in `account`; remove now-unused `Store::provider_auth_snapshot` in `rust/loopflow-execution/src/store/mod.rs`.
- Update `resolve_planning_token_from_store` in `rust/loopflow-execution/src/ops/linear.rs` to surface the safe key-retrieval/decryption error detail instead of discarding it behind bare `"Could not read the credential"`.
- Add focused tests:
  - `ops/linear/oauth_tests.rs`: unreadable key surfaces actionable reason (for both Linear and Asana).
  - `rust/loopflow/tests/machine_credentials.rs` (or `machine_commands.rs`): end-to-end CLI test with a locked `security` stand-in (`exit 36`) and no `LF_PROVIDER_TOKEN_KEY_PATH` proving (a) fresh `receive` + `lf machine logins --json` (`signed_in`) + token readability, (b) trapped encrypted token reports `unknown` with the fix in `account` in `lf machine logins --json`, retains key to `0600` file when Keychain unlocks once, and succeeds afterwards with Keychain locked again, and (c) `logout` + `receive` recovers without unlocking Keychain.
- **Check:** focused Cargo tests for `store::token_key`, `ops::linear::oauth_tests`, `machine::login`, and `machine_credentials`.

### Pass 3: Docs, upgrade note, and security review
- User-facing docs drafted before implementation:
  - `docs/security.md` ("Credentials over SSH" -> Service transfer)
  - `docs/subscriptions.md` ("Sign in on any Machine" -> `lf machine logins`, and "Service authentication")
  - `release/unreleased/ssh-tracker-credential-key.md` (`v0.16.1` -> next-release transition and headless recovery)
- Re-check drafted docs against final implementation copy (especially the exact `lf machine logins` `unknown` recovery string) and remove `process:secret-tool` from `docs/dev/reference.md` once `load_key_from_secret_tool` is deleted.
- Run `cargo fmt --check`, `uv run python scripts/check_repo_rules.py`, and focused Rust tests.

## Open questions from write-docs

- **`lf machine logins` recovery hint vs. fail-closed `receive`:** Line 49 suggests `stored login unreadable; lf machine login linear` in the `account` column when `store.get_provider_token` fails to decrypt. Because Pass 1 fails closed while `has_encrypted_tokens()` is `true` (and `credentials::receive` also reads `get_provider_token` before writing), running `lf machine login linear` alone fails until `lf machine logout linear` deletes the trapped row or the login Keychain is unlocked once. Question for implementation/review: keep fail-closed and make the `account` hint name the working recovery (`stored login unreadable; unlock Keychain or run lf machine logout <provider> && lf machine login <provider>`), or allow `lf machine login <provider>` to overwrite an unreadable row for that provider when no other encrypted rows remain? (The drafted docs assume fail-closed: `lf machine logout <provider> [<machine>]` then `lf machine login <provider> [<machine>]`, or unlocking the Keychain once.)

## Deferred findings

- **Two tracker clients on a hub (separate outcome, medium):** docs say the hub is "the one Machine that talks to the tracker" and `lf work sync` asks the local server, but `ops/task.rs::task_sync` and `sync_admitted` do tracker I/O in the CLI process while `server/plan_sync.rs::watch_trackers` does the same every 15s. `planning_refresh_lock` exists to referee them. Route `lf task sync` and the post-create sync through the Machine server.
- **Confirmed actions keep a stale error (separate outcome, small):** 4,266 `confirmed` rows on `mini-heart` still carry `Could not read the credential`. Clear `tracker_actions.error` when an action advances.
- **Removal Task for the Keychain read (file at ship):** delete `load_key_from_macos_keychain`, the `has_encrypted_tokens` fail-closed branch that names the Keychain, and the Keychain item, about 30 days after release.
- **Note:** a Mac with no console login has no `gui/<uid>` launchd domain and nothing that can read the Keychain. No such Machine exists today; `lf machine logout` + `lf machine login` covers it.
