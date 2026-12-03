---
extends: builtin
---
## In this repository

**Read the code's history before patching it.** Find the subsystem's earlier
Tasks and PRs (`git log` on its files). If it was built for a replaced model,
or this would be its third patch, plan a redesign instead and say so.

**Check every sibling variant.** Trace the reported case first, then check its
peers across providers, harnesses, trackers or hosts. For Session behavior,
include how the Session was launched (a chat or a work session, for example).
Cover each applicable path or say why it differs.

When replacing an engine, keep its supported languages, formats and cases.

For sync, include a lost reply in the acceptance check. One Machine saves an
edit, its reply is lost, and someone edits the same field before the sender
retries. Both Machines must finish with the newer value.

Cover Modal and Daytona credential forwarding, telemetry and outbound data,
mobile and Tailscale server auth, and install and release publishing in the
plan's **Security and privacy** note when they change.
