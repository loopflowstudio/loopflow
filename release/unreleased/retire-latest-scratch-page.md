# Protocol revision 49 retires `latest_scratch_page` and `scratch` from `TaskFileInventory`

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together to protocol revision 49 (`x-revision: 49`,
`x-min-revision: 49`). Older clients receive `incompatible` at handshake.
Rebuild existing interactive review pages with `lf page build` so browser
actions connect at revision 49. No SQLite migration or manual cleanup is
required.

`workspace.files.find` now returns only matched paths and truncation state
(ignored `.lf/scratch/` files remain in `paths`):

```json
{
  "paths": [".lf/scratch/notes.md", "src/nested/Reader.swift"],
  "truncated": false
}
```

Custom clients that read the removed `TaskFileInventory.latest_scratch_page`
or `TaskFileInventory.scratch` fields should migrate to:

- `work.review` (`pages[]` and `landed[].pages[]`) for compiled Review pages
- `workspace.files.watch` (`scratch_files`) for live scratch-file change stamps
