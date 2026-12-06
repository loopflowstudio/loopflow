Stored service credentials in SQLite (Linear, Asana, and stored provider keys)
now use a retained owner-only (`0600`) key file at `$LF_HOME/provider-token.key`
on both macOS and Linux so SSH sessions and headless runs work without an
unlocked macOS login Keychain.

On a macOS Machine upgraded from `v0.16.1` with a console login, the Machine
server reads the existing Keychain key (`loopflow.provider-token-key`) on its
first tracker pass and retains `~/.lf/provider-token.key` (`0600`)
automatically; SSH sessions reach Linear and Asana after that pass without any
manual steps. Check with:

```bash
lf machine logins <machine>
#   linear    signed in    <account>
```

On a headless macOS Machine whose login Keychain stays locked, `lf machine
logins <machine>` reports `unknown` until the key is retained or the stored
login is replaced. Recover either by unlocking the login Keychain once (keeping
existing stored logins):

```bash
ssh -t <machine> 'security unlock-keychain && lf machine logins'
```

Or without unlocking the Keychain, sign out each unreadable stored service
login (every `unknown` SQLite-backed row in `lf machine logins <machine>`) and
sign in again:

```bash
lf machine logout linear <machine>
lf machine login linear <machine>
```
