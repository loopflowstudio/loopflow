# CI & Release Operations

Workflow definitions live in `.github/workflows/*.yml`.
`scripts/check_repo_rules.py` requires external actions pinned to full commit SHAs
and full history for Rust, migration, and repository checks. It compares
[protocol revisions](../tests/fixtures/dto/README.md#server-protocol) against
the merge group's `base_sha` in the queue and `origin/main` elsewhere.

`scripts/check_actions_secrets.py` and `python/tests/test_workflow_secrets.py` enforce main-only secret environments.
`scripts/check_dependency_age.py` enforces a 14-day minimum release age on dependency bumps and verifies the resolver cooldown configs.

## Operational notes

- `macos-main.yml` maintains the `last-green` tag on `main`; use `gh run rerun <id>` if artifacts expire.
- Manual `release.yml` runs cut candidates, promote published candidates, or cut finals directly (deploying the website via `website-deploy.yml`); see [release/README.md](../release/README.md).
- GitHub Dependabot does not alert on SHA-pinned Actions; bump pins deliberately when upgrading actions.

## Dependencies

Every dependency bump across Python (`uv`), Rust (`Cargo`), SwiftPM, and GitHub Actions requires a **14-day minimum release age**. `uv` (`pyproject.toml`, `website/pyproject.toml`, and `website/Dockerfile`) and Cargo 1.100+ (`.cargo/config.toml`) enforce the floor at resolution time; `scripts/check_dependency_age.py` runs in CI's `architecture-check` job to verify those configs offline and reject any added or bumped dependency younger than 14 days in the branch diff.

The checker compares committed pins at `HEAD` with the merge base. Commit the bump before checking it locally.

```bash
uv lock --upgrade-package ruff
git commit -m "Update ruff" -- uv.lock
uv run python scripts/check_dependency_age.py --base origin/main
```

`uv` stops at the newest release published at least 14 days ago, and the checker exits `0` (with zero network calls for `uv`-only or non-dependency diffs). If a bump pulls a release younger than 14 days — for example from Cargo `< 1.100`, SwiftPM, or a workflow pin — the check exits `1` and prints the waiver needed if the bump is urgent:

```text
cargo:openssl-src@300.5.0 published 2026-12-28T14:00:00Z (2.3 days old, minimum 14 days)
  waive in scripts/check_dependency_age.py WAIVED: "cargo:openssl-src@300.5.0": "<reason>"
```

A PR rejected only for release age passes on rerun once the release reaches 14 days.

### Routine bumps

| Ecosystem | Lock / pin file | Bump command | Notes |
| --- | --- | --- | --- |
| Python (root) | `uv.lock` | `uv lock --upgrade-package <pkg>` | Enforced by `[tool.uv] exclude-newer = "14 days"` in `pyproject.toml`. |
| Python (website) | `website/uv.lock` | `uv lock --directory website --upgrade-package <pkg>` | Enforced by `website/pyproject.toml` (also honored by `website/Dockerfile`). |
| Rust | `Cargo.lock` | `cargo update -p <crate>` | Enforced by `.cargo/config.toml` on Cargo 1.100+; older local Cargo ignores it, so run `check_dependency_age.py`. |
| SwiftPM | `swift/Package.resolved` | `swift package --package-path swift update <pkg>` | No native cooldown; pick a version at least 14 days old. |
| GitHub Actions | `.github/workflows/*.yml` | Edit full 40-hex SHA + `# vX.Y.Z` comment | No native cooldown; pick a commit at least 14 days old. |

### Waiving the floor for urgent security fixes

Waivers live in the reviewed diff rather than commit messages or PR descriptions.

- **Python (`uv`):** add a fixed RFC 3339 timestamp just after the release under `[tool.uv]` in `pyproject.toml` or `website/pyproject.toml`, then relock (`uv lock --upgrade-package <pkg>` or `uv lock --directory website --upgrade-package <pkg>`):

  ```toml
  [tool.uv]
  exclude-newer = "14 days"
  exclude-newer-package = { cryptography = "2026-12-31T00:00:00Z" }
  ```

  Never set `exclude-newer-package = { pkg = false }` or pass `--exclude-newer-package pkg=false` (the checker rejects `false`, and CLI-only overrides break `uv lock --check`). Because the timestamp pins that package's ceiling, remove the entry once the release is 14 days old or on its next upgrade.

- **Rust (`Cargo`):** override resolution for that one command without editing `.cargo/config.toml`, then record the waiver in `WAIVED` at the top of `scripts/check_dependency_age.py`:

  ```bash
  CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow cargo update -p openssl-src --precise 300.5.0
  ```

  ```python
  WAIVED: dict[str, str] = {
      "cargo:openssl-src@300.5.0": "CVE-2026-XXXX",
  }
  ```

- **SwiftPM & GitHub Actions:** update the pin and add `"swift:<identity>@<revision>": "<reason>"` or `"action:<owner>/<repo>@<sha>": "<reason>"` to `WAIVED` in `scripts/check_dependency_age.py`.

`scripts/check_dependency_age.py` fails offline (`stale waiver <id>: delete it`) as soon as a `WAIVED` version or SHA is no longer pinned at `HEAD`, so each waiver is removed on the next bump of that dependency.

### Trust boundaries

- PyPI `upload-time` (read from `uv.lock`) and crates.io `pubtime` (from the crates.io sparse index) are recorded by the registry.
- GitHub Actions and SwiftPM read `commit.committer.date` from the GitHub API (set `GH_TOKEN` locally if rate-limited). Commit dates are author-asserted, so for Actions and SwiftPM this check stops premature upgrades rather than a backdated malicious commit.
- `GhosttyKit` (`bin.loopflow.studio`) is a Loopflow build artifact verified by `scripts/third_party.py` and is not gated here.

## Protected environments & secrets

Only `main` may use the three protected environments (`signing`, `release`, `website`). Never set repository-level secrets (`gh secret set` always needs `--env`). Create an environment before a workflow references it — GitHub auto-creates missing environments with no branch policy.

Rotate from Doppler/Fly without echoing values:

```bash
for environment in signing release website; do
  gh api -X PUT "repos/{owner}/{repo}/environments/$environment" \
    -F 'deployment_branch_policy[protected_branches]=false' \
    -F 'deployment_branch_policy[custom_branch_policies]=true'
  gh api -X POST "repos/{owner}/{repo}/environments/$environment/deployment-branch-policies" \
    -f name=main -f type=branch
done

for name in APPLE_CERTIFICATE_BASE64 APPLE_CERTIFICATE_PASSWORD \
    NOTARY_KEY NOTARY_KEY_ID NOTARY_ISSUER; do
  doppler secrets get "$name" --plain -p loopflow -c prd |
    gh secret set "$name" --env signing
done

for name in R2_ACCOUNT_ID R2_ACCESS_KEY_ID R2_SECRET_ACCESS_KEY SPARKLE_ED_PRIVATE_KEY; do
  doppler secrets get "$name" --plain -p loopflow -c prd |
    gh secret set "$name" --env release
done

fly tokens create deploy -a loopflow-website |
  gh secret set FLY_API_TOKEN --env website

uv run python scripts/check_actions_secrets.py
```

## Notarization

Inspect `xcrun notarytool history` before retrying a failed upload (it may have landed). `.github/workflows/notarization-check.yml` checks daily at 13:17 UTC and opens/closes the "Notarization is failing" issue.

| Apple error | Fix |
| --- | --- |
| `403. A required agreement is missing or has expired` | Account Holder accepts the agreement at developer.apple.com; retrying fails until then. |
| `401. Unauthenticated` | Fix `NOTARY_KEY_ID`, `NOTARY_ISSUER`, or `NOTARY_KEY` in Doppler `loopflow`/`prd` and sync to `signing`. |
