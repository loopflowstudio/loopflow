# Kickoff decisions & assumptions (Task 8cfc3f)

- **File-backed retained key (`~/.lf/provider-token.key`, `0600`) vs Keychain-only on macOS:**
  - Chose to revert `#2081`'s Keychain-only restriction on macOS and unify macOS and Linux onto `~/.lf/provider-token.key` (`0600`, retaining any existing Keychain key once), matching PR `#1493` (`f72bc3ab9d`).
  - Passed over: (1) forwarding Linear via `forward.env` (fails raw `ssh mini-heart`, `lf task sync`, background `watch_trackers`, and OAuth refresh), (2) proxying through `lf server` (fails when Mac mini has no unlocked GUI login Keychain and offers the same OS-user trust boundary as a `0600` file), and (3) an opt-in config toggle (traps every SSH-driven Mac behind a failure-first setup flag).
  - Reversible: `token_key.rs` is self-contained and `LF_PROVIDER_TOKEN_KEY_PATH` remains supported.
- **`lf machine logins` on unreadable stored token:**
  - Chose `(LoginState::Unknown, None)` (existing enum variant, zero wire/DTO changes) when `store.get_provider_token` fails to decrypt, rather than adding a new `LoginState` variant or putting raw error text in `account`.
  - Reversible: `service_login` is a single match block in `rust/loopflow-execution/src/machine/login.rs`.
- **Headless recovery for `v0.16.1` Mac minis with locked Keychain:**
  - Chose fail-closed when `has_encrypted_tokens()` is `true` and Keychain is locked, with explicit recovery advice (unlock Keychain once to retain existing tokens, or `lf machine logout <provider> && lf machine login <provider>` to start fresh) rather than silently wiping existing encrypted rows on `receive`.
