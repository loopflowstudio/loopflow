# Personal Settings Cutover

On a Machine with an existing `~/.lf/config.yaml` and an empty `work_settings`
table, existing personal settings remain active without a bulk import:

```yaml
# ~/.lf/config.yaml (untouched on disk)
default_agent: codex
machines:
  laptop: { id: m1 }
  mini: { id: m2 }
```

```bash
lf config get --global default_agent
# codex
lf config get --global default_agent --json   # "path": "<LF_HOME>/config.yaml"

lf config set --global skill.implement.agent claude
# My Work: skills.implement.agent saved
# default_agent and machines.* stay active from ~/.lf/config.yaml; the file is untouched.

lf config unset --global default_agent
# My Work: default_agent unset
lf config get --global default_agent
# My Work: no default_agent                   # tombstone on My Work silences the file
```

## Decision

Skip the bulk import of `~/.lf/config.yaml`. Loopflow already reads the file
for each synced key that `My Work` has neither set nor cleared. See
[Which value wins](../config.md#which-value-wins) for precedence.

`lf config set --global` and `lf config unset --global` record just the edited
synced key in `work_settings` on `My Work`. The file stays intact, including
sibling settings under `context`, `skills` and `machines`. The cutover copies
no personal file contents or `forward.env` entries into Work settings, Hub
sync or a migration journal. There is no import to rehearse or roll back.
The shared runbook owner will reconcile C.1.2 and C.2.2 separately.

## Step 6 checks

- Expect an empty `work_settings` table before the first edit. Check a known
  portable key with `lf config get --global <key> --json`. Its path should
  point to the personal file. Use `lf config explain <key>` to see what wins
  in the checkout.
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

Run the focused tests with a temporary home so profile discovery also sees
only synthetic fixtures.

```bash
(
  home=$(mktemp -d) || exit 1
  trap 'rm -rf "$home"' EXIT
  env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
    CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}" HOME="$home" \
    CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 \
    cargo test -p loopflow-execution --lib -- config::settings::tests:: \
    engine::config::tests:: config::remote::tests:: --test-threads=1 < /dev/null
)
uv run python scripts/check_repo_rules.py
uv run python scripts/check_architecture.py
uv run python scripts/check_migrations.py
```
