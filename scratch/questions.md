# Open review items for LOO-1223

Choices taken headless from the concept review's recommendations; each is in `scratch/plan.md` under Decisions A–D.

1. **Host publisher and schedule removed in this change** (A). `lf release run` stops publishing at merge either way. Alternative: leave them broken until the follow-up deletes `lf release`. Needs the host crontab line removed *before* merge.
2. **No direct final** (B): every stable version is a promoted candidate (`candidate=` / `promote=` inputs). Alternative: a direct path for urgent fixes. Hard to change once scripted against — the one irreversible-ish choice here.
3. **Generated notes, edited on GitHub** (C). Alternative: a real version takes a notes file.
4. **No daily candidate timer** (D). Alternative: keep `schedule:` cutting `-rc.N`.
5. **R2 DMG copies kept** (concept review Q1, recommended dropping them). Downloads stay on `downloads.loopflow.studio` because the brief lists "R2 uploads". Alternative: appcast and website download from the GitHub Release, one upload and one moment; needs a Cloudflare redirect for `Loopflow-latest.dmg`. Decide at ship-review; dropping later is a small deletion.
6. **Failed run: `lf install` first, app catches up on rerun** (review Q2, recommended). Alternative: feeds first, which offers the app a version whose Release doesn't exist yet.
7. **Release keeps "candidate"/"promote"; install docs say "downloaded build"/"switch"** (review Q3, recommended). Code rename deferred to its own Task.

8. **Website deploy is gated on a successful promotion.** On 2026-12-03 production reported `v0.16.0` and GitHub Latest reported `v0.15.1`. Triggering the deploy job after a candidate would have sent production backward at the first cut. Manual deploy still selects GitHub Latest.
9. **One publishing job.** Staging, exposing the GitHub Release, updating R2 pointers, and post-publication verification run in order on one Ubuntu runner. R2 and Sparkle credentials go only to the steps that use them. Failed-job reruns reuse the completed build and sign artifacts.
10. **Signing stays independent of dev packages.** The release workflow uses the existing Developer ID and notarization steps with release-tag inputs. The dev workflow remains as-is.

11. **Migration checks use the release commit’s main frontier.** The pre-merge checker requires every migration at `origin/main` to appear in the checkout. A promotion can follow another migration landing on main. The planner checks ancestry, then the test job points its private `origin/main` at the selected commit for the check. The native builds still read current main for merge order.

12. **A failed pre-public attempt keeps its number** (plan decision E, 2026-12-03 review Q3). A new dispatch after a failure publishes as the same `-rc.N`; a stale draft is replaced and the versioned DMG is written only after the flip. Alternative: count drafts and R2 objects so every attempt takes the next number.
13. **Stable stays at `v0.15.1` until `v0.17.0` is promoted** (plan decision F, review Q2). Alternative: mark `v0.16.0` Latest and hand-write `appcast-stable.xml` before merge. Either way, no hand-started website deploy before the first promotion.

14. **Which commit does `candidate=X.Y.Z` cut?** (third concept review Q1, blocks the loop.) (a) The newest dev build: the newest `main` commit with a successful `Packages (main)` run, what `lf install --dev` installs now; the `test` job and `run_acceptance` input go, so the workflow becomes plan → build → sign → publish, unlike the brief's "test → build → sign → publish". A merge from the last half hour waits for its dev build. (b) `main`'s head at dispatch, as built; the person cutting checks CI first. Review recommends (a).
15. **R2 DMG copies** (third review Q2, same as 5): still open for ship-review.
