# Protocol revision 49 retires `latest_scratch_page` and `scratch` from `TaskFileInventory`

Update Loopflow Desktop, Loopflow Mobile, the CLI, and all connected Machine
servers together. Revision 49 requires an exact match. Older clients receive
`incompatible` at handshake. Rebuild interactive Review pages with
`lf page build` so browser actions can reconnect.

`workspace.files.find` now returns only `{ paths, truncated }`. Search still
includes ignored files under `.lf/scratch/`.

For custom clients, use `work.review` (`pages[]` and `landed[].pages[]`) for
compiled Review pages and `workspace.files.watch` (`scratch_files`) for change
stamps on Markdown notes, compiled pages, and `tour.yaml`.
