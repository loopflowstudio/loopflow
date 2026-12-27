### Reconnect a missing checkout

Update Loopflow Desktop and the CLI on each connected Machine together.
Clients calling `repositories.set` must now send `machine` on every request.
Use `null` for this Machine or the peer's Machine ID for a remote checkout.
The local store upgrades automatically. No edits to `~/.lf/config.yaml` are needed.

In **Go → Repositories**, choose **Locate…** under **Setup → Checkouts** to
reconnect a moved checkout. If the repository is set aside, start with
**Fix or remove** in the footer. **Remove** forgets a missing checkout only
on the named Machine. Files and Work history stay intact.
