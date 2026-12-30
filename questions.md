# Open choices & assumptions (headless kickoff)

1. **In-stream `unavailable` frames + server backoff for `Producer::files` (chosen) vs terminating direct subscriptions with `ServerMessage::Error`:**
   - Chosen: `Producer::files` keeps the subscription open on `Unavailable` watch errors, emitting `SubscriptionFrame { unavailable: Some(reason), body: None }` and retrying with `1s..60s` exponential backoff (matching `read_stream::Reader`).
   - Passed over: returning `Err(error)` from `Producer::files` so direct subscriptions terminate with `ServerMessage::Error` and relayed subscriptions reconnect over SSH every 5s.
   - Reversible: all existing consumers (`WorkFilesView`, `WorkFilesTree`, `PageReader`, `Producer::peer`) already handle `SubscriptionFrame.unavailable` in-stream; changing back is localized to `Producer::files`.

2. **Bounded wait timeout (`2s`) and stall outcome (`unavailable` while keeping watch registered):**
   - Chosen: `WATCH_INSTALL_WAIT = 2s` (well below Desktop's `15s` `baselineDeadline` so a stalled watcher never recycles `ServerLink`), emitting `unavailable("filesystem watch is still starting")` on expiry while keeping the `Pending` watch registered so unstalling promotes immediately to live.
   - Passed over: emitting an unverified good frame after the timeout (which would still flicker and trigger a tree walk if a slow Linux `inotify` walk refuses right after the timeout).

3. **Missing-checkout recovery polling (`1s` stat-only) vs ancestor directory watch:**
   - Chosen: `CHECKOUT_POLL_INTERVAL = 1s` running only `recorded_path.join(".git").exists()` when a live Workspace's checkout is absent on disk (zero SQLite reads, zero subprocesses, zero polling while watched or after the Workspace ends).
   - Passed over: watching a parent directory through `observe-fs` (recursive `inotify` on a parent directory would watch sibling checkouts and exhaust watch limits).

4. **Linux `inotify` verification in this environment:**
   - Local Docker daemon is stopped on this Mac; Linux `inotify` refusal (`chmod 000` unreadable subdirectory inside a prepared checkout) is covered by an automated `#[cfg(target_os = "linux")]` test for Linux CI, alongside cross-platform controllable-backend tests covering the exact refusal/stall/retry mechanics on both macOS and Linux.

5. **Concept review (plan pass), reversible choices taken:**
   - One `Checkout` enum and a non-blocking `reading()` returning `TaskFilesReading`; the blocking `reading()` + `Condvar`, `missing_checkout()`, `record_changed()` and `InstallState` are not built.
   - During backoff a join and a `Mark` are treated alike (held frame re-sent); passed over: a `Mark` probing the watcher, which a relayed join would trigger too.
   - Server tests fault one root on the real watcher; passed over: swapping the `Cache::shared()` watcher for a fake.
   - No question here is irreversible: no schema, wire, or Swift change.

Implementation choices
- Keep the installation phase implicit in a registered watch with no current checkout. Only the install rescan can supply that checkout. Borrow revisions and own the missing path across the async wait.
- Invalidate the native root when a checkout identity changes. A second listener can keep the same path registered even across a replacement.
- Run the refusal and restoration demo in tests/served_reads.rs with two isolated servers. Non-root Linux uses unreadable-directory inotify refusal. macOS and root exercise failed Git path preparation there, with the per-root backend hook covering refusal and stalls independently.

Compression keeps a single wait per Files producer. A timed-out installation still waits for its original callback, and only a retry timer releases a held refusal at the same path.
