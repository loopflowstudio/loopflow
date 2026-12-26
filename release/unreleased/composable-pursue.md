# `build` and `pursue` stay on the branch; non-delivering Flows leave Work open

`build` and `pursue` no longer include `review-and-publish`, so custom Flows
can compose them without publishing intermediate PRs. Built-in Task Flows
(`code`, `feature`, `redesign`) now declare `review-and-publish` directly. If a
repository Flow in `.lf/flows/` includes `- flow: build` or `- flow: pursue`
and expects a PR to be opened, add `- review-and-publish` (or `- flow: deliver`
/ `- cmd: publish`) after it.

A named primary Flow now requests Work completion at `end` only when it includes
`land` or ends at a checkpoint (`research`). Subroutine Flows (`pursue`,
`build`, `plan`, `optimize`, `refresh`), publish-only Flows (`redesign`,
`deep-clean`), and named report Flows without `land` or a final checkpoint now
end their Run cleanly and leave the Work open. If a custom report or
non-delivering Flow should complete its Task at `end`, add a trailing
`- checkpoint`.

`lf flow ls` shows each Flow's highest reachable delivery step (`publishes` or
`lands`), and `WorkflowOutline` adds a required-nullable `delivery` field
(`"publish" | "land" | null`) in `lf flow ls --json`, `lf flow show --json`,
and served `flow.ls` / `flow.show` reads. Update the CLI, Desktop, Mobile, and
Machine servers together.
