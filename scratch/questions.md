# LOO-1136 open questions

From the concept review of the built watcher (`scratch/concept-review.html`, `2206fd8f00`). Taken as recommended in a headless realign; reversible; listed in the plan.

1. Opening or closing any Task on a Mac runs `git status` once in every other open checkout and rescans each open Task files page (8 open: 8 runs on open, 8 on close). Taken: (a) file a separate Task for one FSEvents stream per root. Alternatives: (b) leave it; (c) do it here before landing.
2. The idle benchmark's `quiet` phase measures 20 threads against `< 20`. Taken: (a) raise `quiet` and `file_edits` `max_threads` to 21. Alternative: (b) run watcher work on `observe-refresh` and accept slower Task files and turn updates.
3. If macOS refuses a watch, `watch_checkout_paths` reports it on the next `reading()` instead of failing at once. Revised after the `ef72251844` review (f2): a root that cannot be canonicalised or is non-UTF-8 on macOS is refused at open; only an OS-side failure after preparation arrives late. Alternatives passed over: fix Desktop's retry reset; caller waits for install.

Implementation choices:

4. Reuse `notify::Watcher` and `PathsMut` for the native backend and the test double; each worker serves one cache and carries one weak cache reference.
5. Construct the native watcher on `observe-fs` too; a backend startup error follows the asynchronous install error path. Failure to spawn the worker still returns immediately.
