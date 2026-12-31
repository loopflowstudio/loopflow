# Questions

## Assumed (reversible)

- **FastHTML's four default CDN scripts go in this Task too** (`htmx=False, surreal=False`). The first plan excluded them as "separate from Pico". Taken because two of them track `@main` (the same defect as `pico@latest`, with script execution), no page uses them, and a single same-origin test cannot pass while they remain. Undo: delete the two kwargs and narrow the test back to a host denylist.

- Keep inline commands together when they fit and allow wrapping within the docs column. Removing Pico's inline-block styling increased clipping on seven mobile paragraphs in /docs/work. Replacing nowrap handles long commands while preformatted blocks still scroll.

- Keyboard focus should preserve an element's existing shadow. The docs code inset and homepage terminal shadow both survive focus. Compare the same element before and after Tab, stopping when the browser leaves the page.
