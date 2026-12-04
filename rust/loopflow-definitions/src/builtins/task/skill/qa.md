---
requires: a change or behavior to assess
produces: a change that works for the people who will use it, with what you saw and what is still wrong
action_style: procedural
---
Use the change the way the people it is for will use it, and fix what breaks.

Nobody should open a demo or merge a PR and hit a failure on the first click. Drive the real thing — built app, CLI, live browser page, live API, simulator — never mocks, test-only endpoints, or internal setters.

## Run the real thing

1. Check `.lf/qa/*.md` (`head -n 1 .lf/qa/*.md`) and read any guide matching the areas touched.
2. Set up realistic state (build a debug binary — skip `--release`/packaging unless under test — start services, sign in, create real data). Hand back only what genuinely requires a person (credentials, physical device, payment, production approval) and say what that left unchecked. Stop every process you started by PID when finished.
3. Walk through both first-time arrival and returning-user data: the main path, bad/empty/large inputs, back/interrupt/resume, slow/failed networks, concurrency, and what gets left behind (files, rows, processes, other views). Notice what feels slow, confusing, or rough, not just crashes.
4. Fix bugs within scope and re-walk from the start until it holds (don't silently change intended product behavior; report instead if asked for read-only QA). Run tests only where the real path can't reach.

## Record & show

- Put reusable launch/environment recipes in `.lf/qa/<surface>.md` (first line: `Read when the change touches …`; prefer a runnable script; replace stale steps in place; never commit per-Task diaries, click coordinates, or test-level assertions).
- Write `.lf/scratch/qa.page.html` (`lf help page`) showing each scenario, screenshots or transcripts, fixes made, what works, what you couldn't reach and why, and what's still broken (worst first). Build with `lf page build ".lf/scratch/qa.page.html"` and open with `lf page open ".lf/scratch/qa.html"`.
