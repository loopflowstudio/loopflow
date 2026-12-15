Read when the change touches SQLite upgrades or CLI reads before migration.

A private `LF_HOME` migrates on an ordinary store open. Start in a Git checkout
to include repository discovery. Use a synthetic SQLite fixture with no tokens
or peer routes. For a first launch, omit the backup line. Run from the source
root with a debug `lf` and an absolute `FIXTURE` path.

```sh
(
  set -eu
  bin="$PWD/target/debug/lf"
  root=$(mktemp -d /tmp/lf-upgrade.XXXXXXXX)
  trap 'rm -r "$root"' EXIT
  mkdir "$root/home" "$root/store"
  git init -q "$root/repo"
  sqlite3 -readonly "${FIXTURE:?set FIXTURE to a synthetic database}" ".backup $root/store/loopflow.db"
  cd "$root/repo"
  env -i PATH=/usr/bin:/bin HOME="$root/home" LF_HOME="$root/store" \
    "$bin" repo tracker < /dev/null
)
```

To exercise a returning checkout, run in the fixture’s original disposable
Git repository. Keep its `.git/loopflow` directory with the database snapshot.
Each Machine has its own locator. A missing locator can stop `lf repo tracker`
after migration has already committed.

To inspect a refusal, keep the temporary directory through the second open and
compare the migration ledger, outbox and backup with the fixture. WAL mode can
change the database file even when every row rolls back. The private open
exercises the migration runner. For promotion follow [installer.md](installer.md).
