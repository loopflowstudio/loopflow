# CI & Release Operations

Workflow definitions live in `.github/workflows/*.yml`.
`scripts/check_repo_rules.py` requires external actions pinned to full commit SHAs
and full history for Rust, migration, and repository checks. It compares
[protocol revisions](../tests/fixtures/dto/README.md#server-protocol) against
the merge group's `base_sha` in the queue and `origin/main` elsewhere.

`scripts/check_actions_secrets.py` and `python/tests/test_workflow_secrets.py` enforce main-only secret environments.

## Operational notes

- `macos-main.yml` maintains the `last-green` tag on `main`; use `gh run rerun <id>` if artifacts expire.
- Manual `release.yml` runs cut candidates, promote published candidates, or cut finals directly (deploying the website via `website-deploy.yml`); see [release/README.md](../release/README.md).
- GitHub Dependabot does not alert on SHA-pinned Actions; bump pins deliberately when upgrading actions.

## Dependencies

New and updated pins must be **at least 14 days old**. The `architecture-check` job verifies the resolver settings and checks pins introduced since the merge base. Commit the bump before running `uv run python scripts/check_dependency_age.py --base origin/main` locally. If only the age check fails, rerun it when the release reaches 14 days.

| Pins | Bump command or edit | Age source |
| --- | --- | --- |
| `uv.lock` | `uv lock --upgrade-package <pkg>` | Latest artifact upload in the lockfile |
| `website/uv.lock` | `uv lock --directory website --upgrade-package <pkg>` | Same as root |
| `Cargo.lock` | `cargo update -p <crate>` | crates.io sparse index |
| `swift/Package.resolved` | `swift package --package-path swift update <pkg>` | GitHub commit date |
| `.github/workflows/*.yml` | Update the full SHA and `# vX.Y.Z` comment | GitHub commit date |

Both `pyproject.toml` files and Cargo 1.100+ (`.cargo/config.toml`) enforce the floor during resolution. The website image also honors its project's setting. Older Cargo, SwiftPM and Actions rely on the diff check.

Only changed crates and GitHub pins need network lookups. Set `GH_TOKEN` locally if rate-limited. Committers can backdate GitHub commits. Loopflow's own GhosttyKit build is verified separately by `scripts/third_party.py`.

### Urgent security fixes

Commit the waiver alongside the bump. The checker prints the entry to add.

**Python** — Set a fixed cutoff just after the upload in the affected project's `[tool.uv]` table and relock.

```toml
exclude-newer-package = { cryptography = "2026-12-31T00:00:00Z" }
```

CI rejects `false`, and CLI-only overrides break `uv lock --check`. Remove the cutoff once the release reaches 14 days so it won't block later upgrades.

**Cargo, SwiftPM and Actions** — Add the exact pin and reason to `WAIVED` in `scripts/check_dependency_age.py`. CI flags stale entries when the pin changes.

```python
WAIVED: dict[str, str] = {
    "cargo:openssl-src@300.5.0": "CVE-2026-XXXX",
}
```

For Cargo, allow the release for one command only.

```bash
CARGO_RESOLVER_INCOMPATIBLE_PUBLISH_AGE=allow cargo update -p openssl-src --precise 300.5.0
```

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
