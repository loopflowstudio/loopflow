# Kickoff decisions & assumptions (Task 8cfc3f)

- **File-backed retained key (`~/.lf/provider-token.key`, `0600`) vs Keychain-only on macOS:**
  - Chose to revert `#2081`'s Keychain-only restriction on macOS and unify macOS and Linux onto `~/.lf/provider-token.key` (`0600`, retaining any existing Keychain key once), matching PR `#1493` (`f72bc3ab9d`).
  - Passed over: (1) forwarding Linear via `forward.env` (fails raw `ssh mini-heart`, `lf task sync`, background `watch_trackers`, and OAuth refresh), (2) proxying through `lf server` (fails when Mac mini has no unlocked GUI login Keychain and offers the same OS-user trust boundary as a `0600` file), and (3) an opt-in config toggle (traps every SSH-driven Mac behind a failure-first setup flag).
  - Reversible: `token_key.rs` is self-contained and `LF_PROVIDER_TOKEN_KEY_PATH` remains supported.
- **`lf machine logins` on unreadable stored token:**
  - Chose `LoginState::Unknown` (existing enum variant, zero wire/DTO changes) when `store.get_provider_token` fails to decrypt, with a fixed recovery phrase in `account` (concept review, 2026-12-06: bare `unknown` gave nothing to run, and `account` already carries `CLAUDE_CODE_OAUTH_TOKEN has no value here`). Never raw error text.
  - Reversible: `service_login` is a single match block in `rust/loopflow-execution/src/machine/login.rs`.
- **Headless recovery for `v0.16.1` Mac minis with locked Keychain:**
  - Chose fail-closed when `has_encrypted_tokens()` is `true` and Keychain is locked, with explicit recovery advice (unlock Keychain once to retain existing tokens, or `lf machine logout <provider> && lf machine login <provider>` to start fresh) rather than silently wiping existing encrypted rows on `receive`.

# Concept review (2026-12-06)

- **For a person at review: this reverses `#2081` three days after it shipped.** `#2081` said "fail closed … instead of silently downgrading to a plaintext key file" and the `v0.16.1` notes announce the Keychain move. The Task brief allows "a file-backed store the daemon can read", so the plan proceeds. What Keychain-only bought: a same-user process in an ssh session cannot decrypt the Linear token (any GUI-session process can, via `-T /usr/bin/security`). What it cost: `lf machine login linear <machine>`, launches, `lf machine logins`, and `lf task sync` all fail over ssh on a Mac. Keeping both would mean routing every one of those through the Machine server.
- **Assumed:** the Linux `secret-tool` read can go now (installs older than 2026-10-08 only; a Machine that still depends on it signs in again). Reversible.
- **Assumed:** the Keychain item stays in place after the file is retained, until the removal Task. Deleting it early would make a still-running `v0.16.1` process move the file back into the Keychain.
- **Correction to the kickoff record above:** the Machine server on `mini-heart` does read the Keychain and has been publishing to Linear throughout (observed 2026-12-06). The server-proxy option is rejected because credential install, launches, and `lf machine logins` also need the key in the ssh process, not because the server cannot read it.

# Implementation

- **Keychain lookup is only for migration.** When the key file and encrypted rows are both absent, create a fresh key without running `security`. With encrypted rows, an unavailable key still requires recovery. Private homes and explicit key paths fail closed without consulting Keychain.

# Credential reporting and CLI proof

- Keep credential receive fail-closed. The `unknown` row points to restoring the key or signing out unreadable services on that Machine before signing in again. Signing in alone must not replace an unreadable encrypted row.
- The CLI proof uses an isolated `LF_HOME` and the existing test-only Linear endpoint override extended to the CLI via `test-support`. It exercises real credential receive, logout and Task sync without host Keychain or account access. The separate token-key test exercises the default-home Keychain reader.
- An unreadable stored service token takes precedence over a healthy native login in `lf machine logins`. The shared key can't be recreated until all unreadable encrypted rows are gone, so hiding one behind a native OpenCode or GitHub login makes the missing-key recovery incomplete. Healthy credentials keep native precedence.

- Compression keeps the real CLI missing-key and multi-service logout sequence as the file-only regression test. The macOS unit test still covers locked and unlocked Keychain migration.
