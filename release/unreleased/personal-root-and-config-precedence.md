Let `lf repo tracker` reach zero unsent edits before upgrading, then upgrade
your hub Machine and spokes together. Plan sync bumps to Hub protocol v3 to add
the Personal channel (`My Work`, Org Areas, global portable settings, and daily
usage rollups) and key-level `work_settings` records; mixed v2/v3 peers refuse
exchange with no partial writes.

Configuration now resolves strictly by tree position: Work settings down to the
repository sit above `.lf/config.yaml`, which now sits above Org Areas and
personal global defaults (`My Work` / `~/.lf/config.yaml`). If a repository's
committed `.lf/config.yaml` sets `agent`, it now takes precedence over your
global `agents` or `skill.<name>.agent` preferences; override it for that
repository with `lf config set skill.<name>.agent …` on the repository or a
Work inside it, or remove the pin from `.lf/config.yaml`.

`.lf/config.yaml` is now parsed strictly and fails on syntax errors or duplicate
keys rather than falling back silently. Machine-local settings (`chrome`,
`context.paste`, `scratch.backup`, `machine.jobs`, `hub`, `repo_root`, `logs.*`)
are no longer saved on Work; migration moves any existing Machine-local rows in
`work_settings` into that repository's `.lf/config.local.yaml`.
