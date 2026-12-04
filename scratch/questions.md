# Open review items for LOO-1223

Choices taken headless from the concept review's recommendations; each is in `scratch/plan.md` under Decisions A–D.

1. **Host publisher and schedule removed in this change** (A). `lf release run` stops publishing at merge either way. Alternative: leave them broken until the follow-up deletes `lf release`. Needs the host crontab line removed *before* merge.
2. **Settled at ship-review (Q1b):** a direct `final=` input for urgent fixes. Still open, see 25.
3. **Generated notes, edited on GitHub** (C). Alternative: a real version takes a notes file.
4. **No daily candidate timer** (D). Alternative: keep `schedule:` cutting `-rc.N`.
5. **Settled at ship-review (Q2b):** see 15.
6. **Failed run: `lf install` first, app catches up on rerun** (review Q2, recommended). Alternative: feeds first, which offers the app a version whose Release doesn't exist yet.
7. **Release keeps "candidate"/"promote"; install docs say "downloaded build"/"switch"** (review Q3, recommended). Code rename deferred to its own Task.

8. **Website deploy is gated on a successful promotion** (pass 6: the promotion run calls it with the tag). On 2026-12-03 production reported `v0.16.0` and GitHub Latest reported `v0.15.1`. Triggering the deploy job after a candidate would have sent production backward at the first cut. Superseded by 20: a manual deploy names its tag too.
9. **One publishing job.** Staging, exposing the GitHub Release, updating R2 pointers, and post-publication verification run in order on one Ubuntu runner. R2 and Sparkle credentials go only to the steps that use them. Failed-job reruns reuse the completed build and sign artifacts.
10. **Superseded in pass 6:** the Mac app build moves into `package-build.yml`, used by dev and release (fourth review Q2a, headless). Alternative: two copies, dev workflow untouched.

12. **A failed pre-public attempt keeps its number** (plan decision E, 2026-12-03 review Q3). A new dispatch after a failure publishes as the same `-rc.N`; a stale draft is replaced and the versioned DMG is written only after the flip. Alternative: count drafts and R2 objects so every attempt takes the next number.
13. **Stable stays at `v0.15.1` until `v0.17.0` is promoted** (plan decision F, review Q2). Alternative: mark `v0.16.0` Latest and hand-write `appcast-stable.xml` before merge. Either way, no hand-started website deploy before the first promotion.

14. **`candidate=X.Y.Z` cuts the newest dev build.** Jack Heart chose "newest dev build" on 2026-12-03. The release uses the commit from the newest successful `Packages (main)` run. The release `test` job and `run_acceptance` input go; the workflow is plan → build → sign → publish. A recent merge becomes eligible when its dev build succeeds.
15. **Settled at ship-review (Q2b):** DMGs come from the GitHub Release; Cloudflare redirects `Loopflow-latest.dmg` (plan decision G).
16. **`ref=` cuts a named commit even without a successful dev build** (fourth review Q4a, headless). Alternative: refuse until its dev build succeeds.
17. **A promotion run ends by deploying the site; a failed deploy turns it red** (fourth review Q1a, headless). Alternative: a separate run triggered by title, as built in pass 5.
18. **Reusable callers forward named secrets.** GitHub requires each name to be passed. The called jobs supply the values through their environments. The settings check follows same-name arguments to local workflows and checks the jobs that read them. [GitHub reusable workflow secrets](https://docs.github.com/en/actions/how-tos/reuse-automations/reuse-workflows#using-inputs-and-secrets-in-a-reusable-workflow)
19. **Late promotion retries.** A failed website job can be retried after a newer promotion deploys. It still uses its original tag, so it could redeploy the older version. Ship-review can consider this alongside the older-candidate case. After 20, the tag a deploy shows is always one a promotion or a person named.
20. **A hand-started website deploy takes a required `tag`** (fifth review Q1a, headless; pass 7). Alternative: deploy whatever GitHub marks Latest, which until `v0.17.0` is `v0.15.1`, older than the live `v0.16.0`, and needs a PR-body warning. "Redeploy what is live" now means typing the tag `curl loopflow.studio/healthz` prints.
21. **Signing isolation and short-lived R2 credentials** (ship-review). OpenCode keeps release secrets out of build jobs. Its signing and publishing jobs check out only `.github/release/` and operate on verified artifacts. The publishers assume an AWS role through GitHub OIDC and use a token issuer to mint 30-minute R2 credentials in place of stored R2 keys. Adopt this design in LOO-1223 or file a follow-up Task? [OpenCode release workflow](https://github.com/anomalyco/opencode/blob/dev/.github/workflows/release.yml)
22. **`lf release promote` refuses in this repository** (sixth review Q1a, headless; pass 8): `completion: workflow` so only a `promote=` run moves stable. Alternatives: leave it able to mark Latest without app files, or land LOO-1224 here.
23. **Repo `release-run` skill override** (seventh review Q1). Ship-review chose the override with two dispatches and a wait by run ID. The skill prefers the URL from the dispatch response so simultaneous runs for the same version have distinct IDs. [GitHub CLI dispatch support](https://blog.github.com/changelog/2026-02-19-workflow-dispatch-api-now-returns-run-ids/)
24. **Deploy receipts stay in Actions logs.** The previous and deployed Fly image names are useful when investigating a promotion. The deploy reads the new image only after the promoted tag is healthy, so that lookup cannot interrupt rollback.

25. **Direct input name: `final=`** (irreversible once scripted against). Built as answered; the re-review now recommends keeping it (candidate/final name kinds, preview/stable name streams). Rename to `stable=` before merge if ship-review prefers.
26. **Direct path default commit** (concept-review Q2a, headless): no `ref` means the newest dev build, as for `candidate=`; the run page names the commit. Alternative: `final=` refuses without `ref`.
27. **`final=X.Y.Z` with candidates of X.Y.Z out is allowed** (re-review Q2a, headless). The skill and README say a bare version is a candidate and candidates ship by promotion. Alternative: the planner refuses and names the candidate to promote (Q2b), or refuses unless `ref=` is given (Q2c).
28. The installer smoke runs last in the public-download directory's lifetime, so it can move the verified Linux package and installer into its read-only mount. The other release downloads stay outside the container.

29. **A final below Latest** (QA, 2026-12-03). `FINAL=0.15.9` plans today, from main with notes since `v0.15.3`; publishing sets `make_latest=true` and deploys the site, so after `v0.17.0` a typo such as `final=0.16.9` moves stable, the latest-download DMG and loopflow.studio backwards while Sparkle ignores it. Options: the planner refuses a final not above GitHub Latest (a maintenance line then needs another path), or keep it as-is like `ref=`.
