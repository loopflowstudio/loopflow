# Assumptions & reversible choices (LOO-1124)

Headless kickoff — took the simpler/safer option on each open choice below; all are reversible.

1. **14-day floor across all four ecosystems.**
   - Chose `"14 days"` to match LOO-1120's two-week floor for GitHub Actions pins and Cargo RFC 3923's default example.
   - Passed over: 7 days or ecosystem-specific durations. Reversible by updating the constant in `pyproject.toml`, `website/pyproject.toml`, `.cargo/config.toml`, `scripts/check_repo_rules.py`, and `scripts/check_dependency_age.py`.

2. **Add a diff-scoped CI verifier (`scripts/check_dependency_age.py`) in addition to native `uv` and `Cargo` configs.**
   - Chose both resolver-time configs and a pre-merge diff check because: (a) local Cargo `< 1.100` (including `1.96.1` on this Machine) silently ignores `global-min-publish-age`, (b) Cargo `>= 1.100` does not yet verify `Cargo.lock` ages during `cargo build --locked`, (c) SwiftPM and GitHub Actions have no native cooldown, and (d) parent Task `LOO-1182` asks to catch too-new bumps before accepting them.
   - Passed over: native `uv` + `Cargo` configs only (would leave Cargo `< 1.100`, SwiftPM, and Actions unguarded in CI).

3. **Urgent CVE escape hatch via `Allow-Recent-Dependency:` commit trailer (plus fixed timestamp in `[tool.uv.exclude-newer-package]` for `uv`).**
   - Chose commit trailers so emergency waivers are per-package, preserved in git history, work across `pull_request` and `merge_group`, and never leave a checked-in allowlist file to rot.
   - Passed over: a checked-in exceptions TOML/YAML file or PR label (PR labels are unavailable on `merge_group` without extra API calls, and allowlist files accumulate stale entries).
