# Personal settings cutover

Skip the bulk import of `~/.lf/config.yaml`. Even with an empty `work_settings`
table, Loopflow reads each portable key from the file until `My Work` sets or
clears it. See [Which value wins](../config.md#which-value-wins).

An edit with `--global` records only the edited portable key on `My Work`.
The file stays intact. The cutover copies no personal file contents or
`forward.env` entries into Work settings, Hub sync or a migration journal.
The shared runbook owner will reconcile C.1.2 and C.2.2 separately.

## Step 6 checks

- For an unedited portable key, `lf config get --global <key> --json` should
  report the personal file path. Use `lf config explain <key>` to see what
  wins in the checkout.
- Check the public Machine name after server start. `store::copy_public_name`
  copies `machine.public` into `machines.public_name` and sets it to `NULL`
  when absent. To restore a name previously held only in SQLite, run
  `lf config set --global machine.public <name>`.
- Two Machines can keep different file values for the same key. Once the
  Hub syncs an edit on `My Work`, the new value takes effect on both.
  A synced clear suppresses that key in both files, even if the values differ.

## Known gap

Desktop’s `config.scope(None)` reads the personal file directly. The
`config.theme` route used by Desktop and Mobile reads and writes that file.
A theme set with `lf config set --global theme` lives on `My Work` and takes
precedence in resolved settings, but those routes still see the file theme.

## Synthetic-file verification

The tests start with a temporary personal file and an empty store. They
check the source before and after an edit, sibling keys, Machine aliases
and the forwarded profile. A temporary home also isolates profile discovery.

```bash
(
  home=$(mktemp -d) || exit 1
  trap 'rm -rf "$home"' EXIT
  env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
    CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}" HOME="$home" \
    CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 \
    cargo test -p loopflow-execution --lib -- engine::config::tests::global_ \
    config::settings::tests::my_work_inherits config::settings::tests::personal_defaults_yield \
    config::remote::tests::forwarding_projects_my_work --test-threads=1 < /dev/null
)
```
