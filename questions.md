# Questions

## Assumed (reversible)

- **FastHTML's four default CDN scripts go in this Task too** (`htmx=False, surreal=False`). The first plan excluded them as "separate from Pico". Taken because two of them track `@main` (the same defect as `pico@latest`, with script execution), no page uses them, and a single same-origin test cannot pass while they remain. Undo: delete the two kwargs and narrow the test back to a host denylist.
