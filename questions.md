# Assumptions & reversible choices (LOO-1124)

Headless kickoff — took the simpler/safer option on each open choice below; all are reversible.

1. **14-day floor across all four ecosystems.**
   - Chose `"14 days"` to match LOO-1120's two-week floor for GitHub Actions pins and Cargo RFC 3923's default example.
   - Passed over: 7 days or ecosystem-specific durations. Reversible by updating the constant in `pyproject.toml`, `website/pyproject.toml`, `.cargo/config.toml`, `scripts/check_repo_rules.py`, and `scripts/check_dependency_age.py`.

2. **Add a diff-scoped CI verifier (`scripts/check_dependency_age.py`) in addition to native `uv` and `Cargo` configs.**
   - Chose both resolver-time configs and a pre-merge diff check because: (a) local Cargo `< 1.100` (including `1.96.1` on this Machine) silently ignores `global-min-publish-age`, (b) Cargo `>= 1.100` does not yet verify `Cargo.lock` ages during `cargo build --locked`, (c) SwiftPM and GitHub Actions have no native cooldown, and (d) parent Task `LOO-1182` asks to catch too-new bumps before accepting them.
   - Passed over: native `uv` + `Cargo` configs only (would leave Cargo `< 1.100`, SwiftPM, and Actions unguarded in CI).

3. **Urgent CVE waiver is checked in, not a commit trailer** (changed in concept review, 2026-12-30).
   - Chose: `uv`'s own `exclude-newer-package` timestamp for Python packages; a `WAIVED` table in `scripts/check_dependency_age.py` for Cargo, SwiftPM, and Actions. A waiver naming a version no longer pinned fails offline, so it is deleted at the next bump.
   - Why the trailer went: the repository squash-merges with the PR description as the commit message (`squash_merge_commit_message: PR_BODY`, merge commits disabled). Branch commit trailers never reach `merge_group` or `main`, and editing a PR description does not rerun CI.
   - Passed over: reading the PR description on both events (needs an `edited` trigger and event-payload parsing); a separate waiver file (one more file and parser for a table that is usually empty).

4. **One script owns the rule** (concept review, 2026-12-30).
   - Chose: config equality (`"14 days"` exactly) and the diff check both live in `scripts/check_dependency_age.py`; `check_repo_rules.py` is untouched; no duration parser, no `--min-age-days`, no `--json`, no implicit skip when the base is missing.
   - Passed over: a config guard in `check_repo_rules.py` that parses several duration formats and enforces `>= 14 days`. Reversible: loosen equality to a parser if a longer floor per ecosystem is ever wanted.

5. Check direct URL and Git uv pins for upload times too, failing closed when absent. Local editable and virtual projects stay outside the release check.
