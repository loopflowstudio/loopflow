### Repository selection moves from `portfolio` to `repositories`

Update Loopflow Desktop, Loopflow Mobile, the CLI, and connected Machine
servers together. Rebuild existing review pages with `lf page build`.

Server clients must send protocol revision 45 (`x-revision: 45`,
`x-min-revision: 45`). Older clients receive `incompatible`. Rename
`portfolio.get` and `portfolio.set` to `repositories.get` and `repositories.set`.
The payloads are unchanged.

Use `lf config get|set|unset --global repositories` for repository selection.
If both keys appear in `~/.lf/config.yaml`, `repositories` wins. Editing the
selection saves it under `repositories:` and removes `portfolio:`. Unsetting
it removes both keys.

This release still accepts the old config key and RPC names. A follow-up
release will remove them.
