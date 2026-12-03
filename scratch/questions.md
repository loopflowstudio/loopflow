# Open review items for LOO-1223

Choices taken headless from the concept review's recommendations; each is in `scratch/plan.md` under Decisions A–D.

1. **Host publisher and schedule removed in this change** (A). `lf release run` stops publishing at merge either way. Alternative: leave them broken until the follow-up deletes `lf release`. Needs the host crontab line removed *before* merge.
2. **No direct final** (B): every stable version is a promoted candidate (`candidate=` / `promote=` inputs). Alternative: a direct path for urgent fixes. Hard to change once scripted against — the one irreversible-ish choice here.
3. **Generated notes, edited on GitHub** (C). Alternative: a real version takes a notes file.
4. **No daily candidate timer** (D). Alternative: keep `schedule:` cutting `-rc.N`.
5. **R2 DMG copies kept** (concept review Q1, recommended dropping them). Downloads stay on `downloads.loopflow.studio` because the brief lists "R2 uploads". Alternative: appcast and website download from the GitHub Release, one upload and one moment; needs a Cloudflare redirect for `Loopflow-latest.dmg`. Decide at ship-review; dropping later is a small deletion.
6. **Failed run: `lf install` first, app catches up on rerun** (review Q2, recommended). Alternative: feeds first, which offers the app a version whose Release doesn't exist yet.
7. **Release keeps "candidate"/"promote"; install docs say "downloaded build"/"switch"** (review Q3, recommended). Code rename deferred to its own Task.
