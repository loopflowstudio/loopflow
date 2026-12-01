# LOO-1136 open questions

Both from `scratch/concept-review.html`; taken as recommended in a headless realign, reversible, listed under "Choices made for review" in the plan.

1. When a Task opens or closes on a Mac, FSEvents briefly stops reporting for every other open checkout. Taken: (a) re-read each watched checkout once, immediately. Alternatives: (b) leave them stale until their next write; (c) (a) now plus a Task to resume streams from the last event ID.
2. If macOS refuses a watch, `watch_checkout_paths` now reports it on the next `reading()` instead of failing at once. Taken: (a) later error, page still opens. Alternative: (b) that caller waits for install.

Implementation choices:

3. Reuse `notify::Watcher` and `PathsMut` for the native backend and the test double. Each worker serves one cache, so it carries one weak cache reference for every route.
4. Construct the native watcher on `observe-fs` too. A backend startup error follows the asynchronous install error path. Failure to spawn the worker still returns immediately.
