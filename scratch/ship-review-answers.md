# Ship-review answers (2026-12-03)

Jack Heart answered the ship-review page with "a" (questions 1–3 as built, 4a: take every finding's recommendation), and asked "should there be a release skill?"

- Q1a: every final is a promoted candidate; no `final=` input.
- Q2a: DMGs stay on R2.
- Q3a: stable stays `v0.15.1` until `v0.17.0` is promoted.
- f1 fix here: `.lf/skills/release-run.md` repo override (two dispatches, watch each run by id); says `lf repo release run` does not release this repository.
- f4 fix here: `release.yml` run-name carries the version.
- f5 done outside the code: LOO-1224 brief updated (deploy called from the release run; items left by LOO-1223).
- f7 done: mini-heart crontab line for `studio/hosts/release-weekly.sh` removed.
- f2 filed: "Release publishing uses short-lived R2 credentials and runs no repository code" (06a739).
- f3, f6 dropped.
