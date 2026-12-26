---
extends: builtin
---
## In this repository

For changes to `swift/` UI, write or carry forward the `## Visual Intent` block
in `.lf/scratch/plan.md` before implementation. Follow `DESIGN.md`'s Visual Intent section.

Check earlier Tasks and PRs. Plan a redesign for a superseded model or a third
patch. Start the redesign with workflows people use and what they leave to
other tools. Sketch the records, commands and busiest reads those workflows
would need from scratch. Judge each noun in `## Noun inventory` against that
sketch. Then plan the migration.

Trace the reported case across sibling providers, harnesses, trackers or hosts.
Explain differences, including chat versus work session launches.

Before lf claims or ignores a checkout path, verify `git add -A` stages both
a tracked edit and a new file in a repo already using that path.

When replacing an engine, keep its supported languages, formats and cases.

For sync, lose the reply to a saved edit. Edit the same field before retry.
Verify both Machines keep the newer value.

Cover Modal and Daytona credential forwarding, telemetry and outbound data,
mobile and Tailscale server auth, and install and release publishing in the
plan's **Security and privacy** note when they change.
