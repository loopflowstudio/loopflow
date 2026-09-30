# Open questions and assumptions (LOO-330)

2026-09-28. Design:
[Subwaves: naming, finding, and reading them](design-subwaves-and-expressive-memory.md).
Review notes: [subwave-product-review.md](subwave-product-review.md).

## For Jack Heart

1. **Is a Wave the right cost for a place to put findings?** Release memory
   reaches a prompt only when release is a full Wave.
2. **Keep leaf shorthand (`release`)?** Or require full names always.
3. **Two labels, `own` and `inherited`, on every included file?**
4. **No new command.** Tree in `lf wave list`, Reads in `lf wave status`.
5. **Agents propose subwaves; people create them?**
6. **Sidebar row: last segment or full name?**
7. **Does `update-wave` at a parent read child memory?** Shared with LOO-331.

## Assumptions made to keep moving

- Jack's direction in the LOO-329 session applies to this design unchanged.
  It was read from that worktree's review notes, not heard here.
- "No children" was read as ruling out the child index, not only child bodies.
- `#entry` is a Markdown link form and needs no tooling.
- No message was sent to the LOO-329 or LOO-331 workers.

## Unresolved evidence

- Whether `lf wave list` and `lf wave status` can compute `parent` and Reads
  from files alone was not read from source.
- Token figures come from the LOO-329 draft (tiktoken `o200k_base`), an
  approximation.
