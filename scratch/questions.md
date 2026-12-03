# Open review items for LOO-1223

Choices taken headless from the concept review's recommendations; each is in `scratch/plan.md` under Decisions A–D.

1. **Host publisher and schedule removed in this change** (A). `lf release run` stops publishing at merge either way. Alternative: leave them broken until the follow-up deletes `lf release`. Needs the host crontab line removed *before* merge.
2. **No direct final** (B): every stable version is a promoted candidate (`candidate=` / `promote=` inputs). Alternative: a direct path for urgent fixes. Hard to change once scripted against — the one irreversible-ish choice here.
3. **Generated notes, edited on GitHub** (C). Alternative: a real version takes a notes file.
4. **No daily candidate timer** (D). Alternative: keep `schedule:` cutting `-rc.N`.
