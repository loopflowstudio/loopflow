# 8511c3 open questions (headless assumptions)

1. Membership rule: replaced the brief's "persist or cache via observe::derived" with a pure
   SQL prefix join on stored `agent_sessions.cwd` × live `workspaces.path`, used by both
   MachineState and the Session reading. Assumption: stored `cwd` and `workspaces.path` use the
   same (canonical) spelling. If they can differ (`/var` vs `/private/var`), canonicalize at
   write time in `admit_session_workspace` rather than reintroducing a read-time filesystem probe.
2. Moved `workspace_id` from `Session` onto `SessionStatus` (one place) instead of duplicating.
   This is a wire break for `lf session --json` consumers outside the repo, if any exist.
3. Accepted divergence: a cwd inside an unregistered nested git repo under a Workspace now maps
   to the outer Workspace (the git rule gave null).
