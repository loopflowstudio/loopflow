# Composing `build` and `pursue`

`build` and `pursue` leave commits on the branch. If a custom Flow relied on
either to open a PR, add `- review-and-publish` after it, as `code`, `feature`,
and `redesign` do. A later `- flow: deliver` already publishes before landing.

A named primary Flow now requests Work completion at `end` only when it includes
`land` or ends at a checkpoint. Add a trailing `- checkpoint` to a report Flow
that should complete its Task after review.

`lf flow ls` shows each Flow's highest reachable delivery step (`publishes` or
`lands`), and `WorkflowOutline` adds a required-nullable `delivery` field
(`"publish" | "land" | null`) in `lf flow ls --json`, `lf flow show --json`,
and served `flow.ls` / `flow.show` reads. Update the CLI, Desktop, Mobile, and
Machine servers together.
