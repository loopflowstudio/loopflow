---
requires: a plan, design or branch diff to review for security
produces: concrete security findings, recommended safeguards and vulnerability tests, or a clean report
action_style: procedural
---
Review a plan, design, or branch diff for security mistakes before building or shipping.

- **On a plan/design** (`.lf/scratch/plan.md`): trace proposed flows, callers, inputs, secrets, and outbound data against the existing codebase to flag concrete risks before building.
- **On a diff:** read the diff against its base, then follow every touched path through callers, auth checks, outbound calls, logs, and error paths — most security bugs live in what a caller or neighbor assumes.

Check only what applies here:
- **Auth & access control:** can an unauthenticated or wrong caller reach the endpoint, command, socket, file, or action? Is it enforced on the real owner, not just the client/UI?
- **Credentials & secrets:** where do tokens, keys, cookies, or env vars enter, travel, or land? Can raw secrets reach logs, errors, argv, crash reports, git history, or less-trusted hosts?
- **Untrusted input:** trace untrusted bytes to every sink (shell, SQL, paths, URLs, templates, serialization, IPC) and reject or escape at real use.
- **Outbound data & telemetry:** what leaves the Machine or service, to whom, and could prompts, files, paths, or secrets leak?
- **Install & permissions:** file modes, symlinks, temp files, downloaded binaries, signing/verification, privilege changes, default exposure.

Write `.lf/scratch/security-review.md` (worst first; skip theoretical hardening with no real path): exact `file:line` or design risk, attack/leak path, smallest fix or safeguard pattern (least-privilege defaults, token scoping, atomic writes, strict parsers, server-side checks), and concrete abuse/leak tests. If clean, say what you traced and why it holds. Don't edit code unless asked.
