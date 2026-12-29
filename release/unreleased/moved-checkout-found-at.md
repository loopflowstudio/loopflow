### One-click reconnect for moved checkouts

Update Loopflow Desktop, Loopflow Mobile, the CLI, and connected Machine
servers together. `machine.state` now includes required
`found_at` paths on each repository registration, so older clients
and servers report a version mismatch until updated.

When a tracked checkout is renamed or moved inside a Machine's repository folder
(`repo_root`, default `~/src`), **Go → Repositories** reports where the Machine
found it and offers one-click **Reconnect** locally and on connected peers.
**Locate…** remains available for checkouts moved outside the repository folder.
