# LOO-1136 open questions

From the concept review of the built watcher (`scratch/concept-review.html`, `2206fd8f00`). Taken as recommended in a headless realign; reversible; listed in the plan.

1. Opening or closing any Task on a Mac runs `git status` once in every other open checkout and rescans each open Task files page (8 open: 8 runs on open, 8 on close). Taken: (a) file a separate Task for one FSEvents stream per root. Alternatives: (b) leave it; (c) do it here before landing.
2. Earlier idle runs reached 20 threads in `quiet`. The chosen limit is `< 21` for `quiet` and `file_edits`. The Pass 4 rerun measured 19 and 18 respectively. Running watcher work on `observe-refresh` would delay Task files and turn updates behind slow refreshes.
3. After review at `ef72251844` (f2), `watch_checkout_paths` refuses roots that fail canonicalization or macOS UTF-8 validation before registration. A new Task files subscription returns the error before its first reading. Backend startup and install errors still arrive through the callback. Alternatives considered were changing Desktop's retry reset or waiting for the backend at open. Review at `d1575157bf`: on Linux an `inotify` refusal still comes after the first update and the page flickers every 5s (relay) or 1s (direct). Taken: (a) land as is, file a small Task holding the first update until the watch leaves `Pending`. Alternatives: (b) fix here; (c) leave it.

Implementation choices:

4. Reuse `notify::Watcher` and `PathsMut` for the native backend and the test double; each worker serves one cache and carries one weak cache reference.
5. Construct the native watcher on `observe-fs` too; a backend startup error follows the asynchronous install error path. Failure to spawn the worker still returns immediately.
6. The worker lives in `observe/fs.rs`. Guards refer directly to their watcher, and transcript events share one set of hints per batch. The existing transcript guard name remains public.

From QA at `f5a60a33a9` (`scratch/qa.html`):

7. A `task.files.watch` whose checkout is moved aside, or missing at open, never comes back when the directory returns: `follow_record` drops the watch when `.git` is missing, and only a planning write wakes the subscription again. Released 0.16.0 does the same. Not this Task's change; left for a separate Task (not filed).

## Headless ship review

- Filed LOO-1139 for item 1, including the duplicate checkout holder count and unchecked FSEvents stream starts. Native stream limits and alternate backend ownership need their own measurement.
- Filed LOO-1140 for items 3 and 7 together. The Linux refusal still needs a live reproduction, and both cases belong to the same Task Files subscription lifecycle. macOS QA reproduced the missing-checkout case on both builds.
- Kept the current idle behavior if the native watcher itself hangs. QA reproduced the old lock cycle, and the branch completed the churn runs with no timeouts. Desktop window behavior, Linux refusal, and a live hang inside the branch's native backend were outside that run.
