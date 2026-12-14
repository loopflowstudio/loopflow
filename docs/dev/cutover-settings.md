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

Drop the cutover's bulk audited import of `~/.lf/config.yaml` into
`work_settings`. Keep `~/.lf/config.yaml` on disk as a standing fallback rather
than migrating it into SQLite.

Why:

- **No secret exposure surface:** `~/.lf/config.yaml` contents — including
  `forward.env`, `forward.files`, `forward.agent`, `approvers`, `connections`,
  and any unknown keys — never enter SQLite, Hub sync, or a migration journal.
- **Nothing to rehearse or roll back:** no one-shot migration job, backup
  directory, or rollback procedure is required during cutover.
- **Runbook reconciliation is separate:** shared runbook items C.1.2 and C.2.2
  are updated by the runbook owner outside this change.

## Standing rule

A synced key's personal global value is its `My Work` leaf, else its
`~/.lf/config.yaml` leaf, unless `My Work` cleared it. See
[Which value wins](../config.md#which-value-wins) for the full precedence ladder
and the Machine-local key list.

Editing or clearing one portable key with `lf config set --global` or
`lf config unset --global` writes only that leaf to `My Work` (`work_settings`)
and leaves `~/.lf/config.yaml` byte-unchanged. Sibling leaves in the file —
including nested entries under `context.*`, `skills.<name>.*`, and
`machines.<alias>.*` — remain active.

## Multi-Machine behavior & Step 6 checks

- **0 rows in `work_settings` is expected at cutover:** an empty `work_settings`
  table means personal defaults are resolving cleanly from `~/.lf/config.yaml`.
- **`machine.public` first-boot copy:** `store::copy_public_name` copies
  `machine.public` from `~/.lf/config.yaml` into `machines.public_name` on
  server start (setting `NULL` when absent). If a Machine previously stored a
  public name only in SQLite, re-declare it with
  `lf config set --global machine.public <name>`.
- **Per-Machine divergence until edited:** two Machines whose
  `~/.lf/config.yaml` files disagree on a synced key keep their local file
  values until someone edits that key with `lf config set --global`, which moves
  that leaf to `My Work` and syncs it through the Hub.
- **A `My Work` clear syncs everywhere:** `lf config unset --global <key>`
  writes a `cleared` tombstone on `My Work`. That tombstone syncs through the
  Hub and silences the other Machine's `~/.lf/config.yaml` value for that key as
  well.

## Known gap

- **Desktop `config.theme` and `config.scope(None)`:** both still read and write
  `~/.lf/config.yaml` directly (`engine/config.rs::theme`,
  `engine/config/scope.rs::scope`). Because `theme` is catalogued portable,
  `lf config set --global theme` writes `My Work`, which Desktop and Mobile do
  not read and which shadows Desktop's file writes in resolved reads. Routing
  those paths through the same global declaration as the CLI is tracked
  separately.

## Synthetic-file verification

Verify preservation, leaf suppression, and static rules with isolated synthetic
fixtures (never read live personal files or stores):

```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 \
  cargo test -p loopflow-execution --lib config::settings::tests:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 \
  cargo test -p loopflow-execution --lib engine::config::tests:: < /dev/null
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_INCREMENTAL=0 CARGO_BUILD_JOBS=2 \
  cargo test -p loopflow-execution --lib config::remote::tests:: < /dev/null
uv run python scripts/check_repo_rules.py
uv run python scripts/check_architecture.py
uv run python scripts/check_migrations.py
```
