Before upgrading, verify the original hub on every spoke and finish syncing
all edits, including settings removals. Upgrade the hub and spokes together.
Hub protocol v3 adds the Personal channel (`My Work`, Org Areas, global
portable settings and daily usage rollups) and key-level `work_settings`
records. Mixed v2/v3 peers refuse exchange with no partial writes.

Configuration now resolves strictly by tree position: Work settings down to the
repository sit above `.lf/config.yaml`, which now sits above Org Areas and
personal global defaults (`My Work` / `~/.lf/config.yaml`). If a repository's
committed `.lf/config.yaml` sets `agent`, it now takes precedence over your
global `agents` or `skill.<name>.agent` preferences; override it for that
repository with `lf config set skill.<name>.agent …` on the repository or a
Work inside it, or remove the pin from `.lf/config.yaml`. The same positional
order applies to every other key, including Machine-local defaults: a committed
`.lf/config.yaml` setting `yolo` or `chrome` now outranks `~/.lf/config.yaml`
unless overridden at the repository/Work (or `--local` for `chrome`) or on the
command line.

`.lf/config.yaml` is now parsed strictly and fails on syntax errors or duplicate
keys rather than falling back silently. Machine-local settings (`chrome`,
`context.paste`, `scratch.backup`, `machine.jobs`, `hub`, `repo_root`, `logs.*`)
are no longer saved on Work. The next `lf config set --local`,
`lf config unset --local`, or repository registration exports earlier settings to
`.lf/config.local.yaml` at the original Work. An existing local declaration
wins, and a failed export leaves the staged settings intact.
