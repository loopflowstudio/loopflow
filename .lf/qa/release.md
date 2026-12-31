Read when the change touches `.github/workflows/release.yml`, `scripts/ci_release.py`, `release/install.sh` or how a release is stamped.

# Releases from GitHub Actions

`release.yml`, `package-build.yml` and `website-deploy.yml` run only from
`main` with the `signing`, `release` and `website` environments; nothing here
reaches them before merge. Exercise the pieces instead.

## Never install on the live Machine

Use a [rented Machine](rented-machines.md) or the container below. On
2026-12-03 a preview run replaced the live app with v0.16.0 despite isolated
`HOME`, `LF_HOME`, `LF_INSTALL_DIR` and `--cli-only` (LOO-1237). To check only which tag the
preview stream picks, cut the awk program out of `install.sh` and pipe it
`curl -fsSL https://api.github.com/repos/loopflowstudio/loopflow/releases?per_page=20 | tr ',' '\n'`.

## The installer smoke in a container

Docker Desktop is not running on this Machine; colima is installed with
stopped profiles. `colima start loo983-ci` (2 CPUs) works, but it switches the
global Docker context: run `docker context use desktop-linux` after
`colima stop loo983-ci`. Colima shares only `$HOME`, so bind sources under
`/tmp` fail with "bind source path does not exist"; stage under
`~/.cache/<name>` and delete it afterwards.

The VM is arm64. `--platform linux/amd64` runs x86_64 `lf` under QEMU, which
segfaults in `lf install preflight` (exit 139, `qemu_lf_*.core`) and surfaces
as "did not return a promotion preview". Smoke the aarch64 tarball natively
instead: put the branch's `release/install.sh`, `scripts/release_install_smoke.py`
and `gh release download <tag> -p 'lf-aarch64-unknown-linux-gnu.tar.gz'` in
one directory and run `_verify_public_installer`'s command with
`--platform linux/arm64`. Passing prints `{"lf-linux": "lf X.Y.Z"}`; the cron
error before it is expected in a bare container.

## Planner, live and read-only

```bash
git fetch -q origin main --tags
CANDIDATE=0.17.0 uv run --locked python scripts/ci_release.py plan
CANDIDATE=0.17.0 RELEASE_REF=origin/main^ uv run --locked python scripts/ci_release.py plan
PROMOTE=v0.17.0-rc.1 uv run --locked python scripts/ci_release.py plan
FINAL=0.17.1 uv run --locked python scripts/ci_release.py plan
FINAL=0.17.1 RELEASE_REF=origin/main^ uv run --locked python scripts/ci_release.py plan
```

Set every unset input to empty (`env CANDIDATE= PROMOTE= FINAL= RELEASE_REF= …`),
as GitHub does. Promotion and direct final planning require non-empty
`release/vX.Y.Z/NOTES.md` in the dispatch commit. All three paths (`candidate`,
`promote`, `final`) also require `rust/loopflow-storage/migration-order.txt` at
the cut commit to list every slug in that commit's first-parent history; when it
trails, the planner exits 1 and prints
`uv run python scripts/check_migrations.py --write-package-order`. With valid
release inputs and no landed notes, the planner exits 1 and prints the notes
command before emitting build outputs. To see `-rc.2` numbering, create a local tag
(`git tag v0.17.0-rc.1 origin/main~3`) and delete it after; promote still
refuses, since only a published GitHub release counts. Zsh does not define a
shell function and call it in one `&&` chain; put a matrix in a bash script.

In zsh, `env $args …` passes `"A=1 B=2"` as one variable; use `env ${=args}`.

The local planner and publisher fixtures cover both final paths. They check
that notes must be committed, that promotion reads them from the dispatch
commit, and that a stale draft is replaced if its notes differ.

```bash
uv run pytest python/tests/test_ci_release.py
```

## Staging and the flip on GitHub

`stage` and the draft→public PATCH run against the private probe repository
(see [github-settings](github-settings.md)). `ci_release.py` runs `gh` and `git`
in its own repository root, so copy it beside the probe:

```bash
git clone -q https://github.com/loopflowstudio/actions-settings-probe /tmp/probe
mkdir -p /tmp/probe/scripts /tmp/art
cp scripts/{ci_release,bundle_version,check_migrations}.py /tmp/probe/scripts/
for f in lf-{aarch64,x86_64}-apple-darwin.tar.gz lf-{x86_64,aarch64}-unknown-linux-gnu.tar.gz Loopflow.dmg install.sh; do head -c 2048 /dev/urandom > /tmp/art/$f; done
uv run --locked python /tmp/probe/scripts/ci_release.py stage --tag v0.0.1-rc.1 --commit "$(git -C /tmp/probe rev-parse HEAD)" --artifacts /tmp/art
gh api -X PATCH repos/loopflowstudio/actions-settings-probe/releases/<id> -F draft=false -f make_latest=false
```

`publish` itself needs R2 and the Sparkle key; leave it to the first hosted
run. Delete the probe's releases and both refs (`gh api -X DELETE
…/git/refs/tags/<tag>`) afterwards.

## A stamped build

`LOOPFLOW_BUILD_PROVENANCE=release LOOPFLOW_RELEASE_TAG=v0.17.0-rc.1 cargo build -p loopflow --bin lf`
needs a clean tree and zero unmerged migrations. In a shallow checkout whose
`rust/loopflow-storage/migration-order.txt` trails `origin/main`, run
`git fetch --unshallow` or pass `LOOPFLOW_MIGRATION_ORDER`
([installer](installer.md)). Use a separate `CARGO_TARGET_DIR`; `--version`
is all it is for.

## The release-run notes checkout, without GitHub

The skill drafts and lands notes from an `lf wt create` checkout. Drive that
path in a disposable repository: a bare `origin`, a private `LF_HOME` with
`lf server run` started (commit and land need its registry), and
`.lf/qa/gh-standin.py` as `gh` on `PATH` with `GH_QA_STATE` set. Clear
inherited variables with `env ${=U}` in zsh; plain `env $U` clears nothing and
leaks this session's `LF_AS` into the run.

- `lf wt create NAME` fetches and branches from the remote tip, leaving the
  starting checkout's branch and edits alone.
- `lf land` without `--title`/`--body` generates copy with an agent; pass
  both to stay offline. Simulate the merge by pushing a squash to `origin`
  and marking the stand-in PR `MERGED` with `merge_commit` and `merged_head`.
- Launched from a Task, `LF_AS=task:…` is inherited. Under it `lf land` in
  the notes checkout refuses ("Task … expects branch …"), `LF_AS=` is
  rejected as a selector and `-w` does not help; `env -u LF_AS lf land` lands
  the notes as their own PR. Seed a Task with `lf task create '<words>'`.
- A bare `lf release-notes VERSION SHA` from a non-TTY shell launches
  headless in the current checkout; the stand-in `claude` does not answer that
  mode, so a real draft needs a real login.
