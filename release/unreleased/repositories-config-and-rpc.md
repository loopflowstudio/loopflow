### Rename `portfolio` config key and RPCs to `repositories`

Update Loopflow Desktop, Loopflow Mobile, the CLI, and connected Machine
servers together to protocol revision 42 (`x-revision: 42`,
`x-min-revision: 42`). Older clients receive `incompatible`. Rebuild existing
review pages with `lf page build` to update their embedded revision.

- **Server clients and scripts:** update your handshake to protocol revision 42
  and rename `portfolio.get` / `portfolio.set` to `repositories.get` /
  `repositories.set` in the same edit. A revision-42 server still decodes
  `portfolio.get` and `portfolio.set` across this release, but older clients
  are refused at handshake before method names are read. Request and response
  payload shapes are unchanged.
- **Machine configuration (`~/.lf/config.yaml`):** the repository selection key
  is now `repositories` (`lf config get|set|unset --global repositories`).
  Existing `portfolio:` entries continue to work across this release; if both
  keys are present, `repositories` wins. The next edit to repository selection
  saves it under `repositories:` and removes `portfolio:`. Unsetting it removes
  both keys.

A follow-up release will remove the legacy `portfolio` config key and
`portfolio.{get,set}` method aliases.
