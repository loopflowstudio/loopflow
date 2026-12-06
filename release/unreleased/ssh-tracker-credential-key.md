Stored service credentials in SQLite (Linear, Asana, and stored provider keys)
now use a retained owner-only (`0600`) key file at `$LF_HOME/provider-token.key`
on both macOS and Linux so SSH sessions and headless runs work without an
unlocked macOS login Keychain.

After upgrading from `v0.16.1`, restart the Machine server and any still-running
`v0.16.1` processes. The old build can remove the retained file. With the
default Loopflow home and an unlocked login Keychain, the next credential read
retains the existing key automatically, whether it comes from background
tracker sync or `lf machine logins`. Check from the Machine with:

```bash
lf machine logins
#   linear    signed in    <account>
```

If the key hasn't been retained and the Keychain is locked, an SSH session
shows `unknown` with `stored login unreadable` in the account column.
Restore the original key file with mode `0600` if you have a copy. Otherwise,
unlock the login Keychain once to keep existing logins:

```bash
ssh -t mini 'security unlock-keychain "$HOME/Library/Keychains/login.keychain-db" && lf machine logins'
```

If the key is missing and can't be recovered, run the displayed logout commands
on the affected Machine for every `stored login unreadable` row before signing
back in. For example, from a Machine with `mini` registered, when only Linear is
unreadable:

```bash
lf machine logout linear mini
lf machine login linear mini
```
