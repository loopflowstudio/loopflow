# Open assumptions (LOO-1026)

- **Ordinary PR CI checks prefix integrity, release planning checks exact completeness.**
  - *Choice taken:* `scripts/check_migrations.py` enforces on every PR/push that `rust/loopflow-storage/migration-order.txt` is a valid, duplicate-free exact prefix of `origin/main`'s first-parent slug order (and cannot be deleted). Exact completeness (`zero missing slugs`) is enforced by `scripts/check_migrations.py --check-package-order` and automatically on every `candidate`, `promote`, and `final` cut in `scripts/ci_release.py::plan_release`.
  - *Passed over:* Failing ordinary `migration-check` in CI whenever `migration-order.txt` trails `origin/main` by 1+ slug. That would break `main` CI (and block `Packages (main)`) immediately after every migration PR merges, or force every migration PR to edit `migration-order.txt` and collide in the merge queue.
  - *Reversible:* Tightening to a staleness threshold or adding a scheduled check is a single-function change in `scripts/check_migrations.py`.
