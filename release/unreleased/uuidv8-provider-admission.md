### Verify tracker identity before a mixed-Machine rollout

Hold the release until both sandbox checks pass. Linear and Asana admission
remain unverified because no disposable Teams were supplied. A local fixture
cannot establish which UUID versions the services accept.

Run each command from a clean shell on a Machine signed in to that provider
with `lf machine auth login`. Use empty sandbox Teams. The Linear Team must
already have `<!-- loopflow-repository: loopflowstudio/uuid-probe -->` in its
description. Replace the placeholders with the Team UUID and numeric gid.

```sh
LF_LIVE_LINEAR_TEAM="TEAM_UUID" cargo test -p loopflow-execution --lib live_linear_uuidv8_roundtrip -- --ignored --nocapture
LF_LIVE_ASANA_TEAM="TEAM_GID" cargo test -p loopflow-execution --lib live_asana_uuidv8_roundtrip -- --ignored --nocapture
```

Each check files one issue, reads it by UUIDv8, imports it into a second
store through the tracker alone, checks for a duplicate `task_` ID, and
links a Project with a derived UUID. Asana also creates a repository Project.
The checks remove their objects on exit. If interrupted, use the printed
identifiers to find any remaining objects. Record both results here before
lifting the hold.
