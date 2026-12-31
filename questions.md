# Open assumptions (LOO-1026)

- **Ordinary PR CI checks prefix integrity, release planning checks exact completeness.**
  - *Choice taken:* `scripts/check_migrations.py` enforces on every PR/push that `rust/loopflow-storage/migration-order.txt` is a valid, duplicate-free exact prefix of `origin/main`'s first-parent slug order (and cannot be deleted). Exact completeness (`zero missing slugs`) is enforced by `check_package_order_at` on every `candidate`, `promote`, and `final` cut in `scripts/ci_release.py::plan_release`.
  - *Passed over:* Failing ordinary `migration-check` in CI whenever `migration-order.txt` trails `origin/main` by 1+ slug. That would break `main` CI (and block `Packages (main)`) immediately after every migration PR merges, or force every migration PR to edit `migration-order.txt` and collide in the merge queue.
  - *Reversible:* Tightening to a staleness threshold or adding a scheduled check is a single-function change in `scripts/check_migrations.py`.

- **A shallow checkout reads only the packaged order.**
  - *Choice taken:* `build.rs` has two order sources: full `origin/main` history, or `migration-order.txt`. A shallow repository takes the file; slugs the file does not list are unmerged, by name. `merged_order_with_packaged` is deleted.
  - *Passed over:* Keeping the seed-then-append added in #2093. A depth-1 clone reports all 90 slugs as added by its boundary commit, alphabetically, so the appended tail is not merge order yet is marked merged and passes the release-stamp check.
  - *Reversible:* Restoring the function is one revert; nothing durable depends on it. A deepened-but-shallow clone loses real recent additions it could have read; `git fetch --unshallow` restores them.

- **No `--check-package-order` flag.**
  - *Choice taken:* `check_package_order_at` is called by `ci_release.py plan` only; previewing is `--write-package-order` plus `git diff --exit-code`.
  - *Reversible:* Adding the flag later is a few lines.

- If full Git history is unavailable (including a missing origin/main), use the packaged snapshot, as for a shallow clone. A successful empty history still leaves all slugs unmerged.

- Order generation with a shallow origin/main refuses the boundary history and requests git fetch --unshallow. Installer QA now generates its override from full history. A checkout without origin/main still orders branch files by name for the installation tarball.
