# LOO-1187 ship review answers (2026-12-03, Jack Heart, from scratch/ship-review.html)

Verbatim:

(1) Same-field edits from you and Linear follow two rules: Fix here
(2) Bare `lf machine hub` says `Hub mini.` while mini is down: Fix here
(3) Clearing the hub leaves queued tracker edits on mini, and nothing says so: Fix here
(4) The tracker hub line always prints its age: Fix here
(5) Small output bugs QA hit around memory and config: Fix here
(6) Mini's server exited once during QA with no log line: Drop
(7) A new Task is invisible in tracker status for about 15 s: Fix here
(8) A page below the hub's saved sequence is answered "all taken": Drop

Still unanswered on the page: question 2 (where the rekey script lives), question 3 (cut over the live pair before or after land), question 5 (reverse any of Q40, Q41, Q43, Q46). Those stay as taken until answered.

Later answers, verbatim: "2 sure 3 yeah my mini should be the hub i think? but i want to make sure that by default for now all my sessions are on my lapto pstill"

- Q2: keep `scripts/rekey_linear_tasks.py` until both Machines are cut over, then delete it.
- Q3: mini becomes the hub, cut over with this branch's build before landing, so live Linear is checked.
- Naming mini as hub must not move where work runs: Sessions, Task runs and launches stay on the laptop by default. Placement (`machine.tasks`) and the hub stay separate settings.

Then, verbatim: "ok. lets land this, and then you handle the migration"

- Q3 reversed: land after Pass 11 without another stop; the laptop/mini cutover (rekey both stores, mini as hub) runs after merge, done by the Task conversation.
