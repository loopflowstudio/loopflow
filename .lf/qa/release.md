Read when the change touches `.github/workflows/release.yml`, `scripts/ci_release.py`, `release/install.sh` or how a release is stamped.

# Releases from GitHub Actions

`release.yml`, `package-build.yml` and `website-deploy.yml` run only from
`main` with the `signing`, `release` and `website` environments; nothing here
reaches them before merge. Exercise the pieces instead.

## Never install on the live Machine

Don't run `release/install.sh`, `lf install` or `lf install promote` here, even
with `HOME`, `LF_HOME`, `LF_INSTALL_DIR` and `--cli-only` isolated. On
2026-12-03 a preview run swapped `/Applications/Loopflow.app` for v0.16.0 and
broke every live Session for minutes (LOO-1237). Installers run on a rented
Machine ([rented-machines](rented-machines.md)) or in a Linux container
(`ci_release.py`'s `_verify_public_installer` shows the `docker run`). Docker
Desktop is not running on this Machine by default. To check only which tag the
preview stream picks, cut the awk program out of `install.sh` and pipe it
`curl -fsSL https://api.github.com/repos/loopflowstudio/loopflow/releases?per_page=20 | tr ',' '\n'`.

## Planner, live and read-only

```bash
git fetch -q origin main --tags
CANDIDATE=0.17.0 uv run --locked python scripts/ci_release.py plan
CANDIDATE=0.17.0 RELEASE_REF=origin/main^ uv run --locked python scripts/ci_release.py plan
PROMOTE=v0.17.0-rc.1 uv run --locked python scripts/ci_release.py plan
FINAL=0.17.1 uv run --locked python scripts/ci_release.py plan
FINAL=0.17.1 RELEASE_REF=origin/main^ uv run --locked python scripts/ci_release.py plan
```

In zsh, `env $args …` passes `"A=1 B=2"` as one variable; use `env ${=args}`.

## Staging and the flip on GitHub

`stage` and the draft→public PATCH run against the private probe repository
(see [github-settings](github-settings.md)). `ci_release.py` runs `gh` and `git`
in its own repository root, so copy it beside the probe:

```bash
git clone -q https://github.com/loopflowstudio/actions-settings-probe /tmp/probe
mkdir -p /tmp/probe/scripts /tmp/art
cp scripts/{ci_release,bundle_version}.py /tmp/probe/scripts/
for f in lf-{aarch64,x86_64}-apple-darwin.tar.gz lf-{x86_64,aarch64}-unknown-linux-gnu.tar.gz Loopflow.dmg install.sh; do head -c 2048 /dev/urandom > /tmp/art/$f; done
uv run --locked python /tmp/probe/scripts/ci_release.py stage --tag v0.0.1-rc.1 --commit "$(git -C /tmp/probe rev-parse HEAD)" --artifacts /tmp/art
gh api -X PATCH repos/loopflowstudio/actions-settings-probe/releases/<id> -F draft=false -f make_latest=false
```

`publish` itself needs R2 and the Sparkle key; leave it to the first hosted
run. Delete the probe's releases and both refs (`gh api -X DELETE
…/git/refs/tags/<tag>`) afterwards.

## A stamped build

`LOOPFLOW_BUILD_PROVENANCE=release LOOPFLOW_RELEASE_TAG=v0.17.0-rc.1 cargo build -p loopflow --bin lf`
needs a clean tree. In a shallow checkout also deepen and pass
`LOOPFLOW_MIGRATION_ORDER` ([server](server.md)). Use a separate
`CARGO_TARGET_DIR`; `--version` is all it is for.
