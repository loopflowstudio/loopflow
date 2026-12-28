# CI & Release Operations

Workflow definitions live in `.github/workflows/*.yml`.
`scripts/check_repo_rules.py` enforces 40-char SHA pins on all external actions, `fetch-depth: 0` on Rust, migration, and repo-rules jobs, and protocol `REVISION` bumps when `server_schema.json` changes wire shape (compared against `github.event.merge_group.base_sha` in the merge queue and `origin/main` elsewhere); `scripts/check_actions_secrets.py` and `python/tests/test_workflow_secrets.py` enforce main-only secret environments.

## Operational notes

- `macos-main.yml` maintains the `last-green` tag on `main`; use `gh run rerun <id>` if artifacts expire.
- Manual `release.yml` runs cut candidates, promote published candidates, or cut finals directly (deploying the website via `website-deploy.yml`); see [release/README.md](../release/README.md).
- GitHub Dependabot does not alert on SHA-pinned Actions; bump pins deliberately when upgrading actions.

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
