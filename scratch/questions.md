# Questions (LOO-1134)

Assumptions made with nobody here; each is reversible.

- "Post merge checks" is read as the `macOS on main` workflow, the only red
  workflow on main at `8e7cc155c8`.
- The phone's two-Machine tests move to macOS in a new `LoopflowMobile`
  target, and the phone's request deadline goes from 15 s to Desktop's 60 s
  with no deadline on writes (concept review 1a, 2a, 3a). Alternatives are in
  the plan's Design.

Seen while reading, outside this Task:

- On a developer Mac the iOS fixture's mini logs "No agent selected", because
  `lf` restores `/opt/homebrew/bin` and finds installed harnesses. Goes away
  with `ios_fixture_host.py`; whether the shared macOS `TwoMachines` fixture
  has the same leak is unchecked.
