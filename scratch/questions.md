# Questions (LOO-1134)

Assumptions made with nobody here; each is reversible.

- "Post merge checks" is read as the `macOS on main` workflow. It is the only
  red workflow on main at `8e7cc155c8`.
- The iOS two-Machine tests stay. Deleting them would also turn the check
  green; they are the only cover for the phone reaching a Task on another
  Machine.
- The per-command timing lines stay in the job log on passing runs too.
- The acceptance check reruns one macOS job five times on the PR. That is
  about 25 runner-minutes each.

Seen while reading, outside this Task:

- A debug `lf` takes 5–10 s to open a new store (`lf desktop portfolio --json`
  on an empty home), 1.8 s in release.
- The iOS fixture host does not hide harnesses installed in `/opt/homebrew/bin`,
  so on a developer Mac mini's checkout logs "No agent selected".
- `scripts/ios_fixture_host.py` is missing from `IOS_INPUTS`; folded into the
  plan.
