# Plan: Build release packages with `--locked` (LOO-1122)

## Outcome & demo

Every Cargo invocation in the release/dev package builder refuses to resolve or update dependencies silently when `Cargo.lock` disagrees with `Cargo.toml`:

- `.github/workflows/package-build.yml` passes `--locked` to `cargo build --release` in `native-packages` ("Build package binaries") and to `cargo test` in `acceptance` ("Exercise revoked-token recovery").
- `scripts/release-loopflow.py` passes `--locked` in `_copy_bundled_tools` when building `lf` locally without `LF_RELEASE_BINARY`.
- `python/tests/test_release_automation.py` and `python/tests/test_release_loopflow.py` pin `--locked` so removing it fails CI.

**Headless acceptance check (demo):**

```bash
uv run pytest python/tests/test_release_automation.py python/tests/test_release_loopflow.py python/tests/test_workflow_secrets.py python/tests/test_repo_rules.py
uv run python scripts/check_repo_rules.py
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') cargo metadata --locked --format-version 1 > /dev/null < /dev/null
```

Expected: all workflow/packaging/repo-rule tests pass, `check_repo_rules.py` exits 0, and `cargo metadata --locked` exits 0 against the tracked `Cargo.lock`.

## Noun inventory

No new types, flags, config keys, tables, or workflow inputs are introduced.

| Noun | Disposition | Reason |
| --- | --- | --- |
| `Cargo.lock` | survives | Canonical Cargo dependency lockfile; already validated in `ci.yml` (`cargo fetch --locked`), `macos.yml`, `scripts/loopflow-dev.py`, and `scripts/third_party.py`. |
| `package-build.yml` (`native-packages`, `acceptance`, `desktop-app`) | survives | Shared reusable workflow called by both `main-packages.yml` (dev builds) and `release.yml` (candidates and finals). |
| `scripts/release-loopflow.py` (`_copy_bundled_tools`) | survives | Builds and signs `Loopflow.app` / `Loopflow.dmg`; uses `LF_RELEASE_BINARY` in CI and falls back to `cargo build --release --locked --bin lf` locally. |

## Source of truth & affected surfaces

- **Canonical source of truth:** `Cargo.lock` at the repository root.
- **Affected surfaces & callers:**
  - `.github/workflows/package-build.yml`
    - `native-packages` → "Build package binaries": `cargo build --release --locked --target ${{ matrix.target }} -p loopflow --bin lf` across all four release targets (`aarch64-apple-darwin`, `x86_64-apple-darwin`, `x86_64-unknown-linux-gnu`, `aarch64-unknown-linux-gnu`). Invoked by `.github/workflows/main-packages.yml` (every green `main` push) and `.github/workflows/release.yml` (candidates, promotions, finals).
    - `acceptance` → "Exercise revoked-token recovery": `cargo test --locked -p loopflow-execution --lib agent::tests::a_revoked_login_skips_its_providers_models_and_says_to_sign_in -- --exact`. Invoked by `main-packages.yml` (`release_tag == ''`).
    - `desktop-app` already invokes `uv run --locked python scripts/release-loopflow.py` with `LF_RELEASE_BINARY="$PWD/package/lf"` from `native-packages`.
  - `scripts/release-loopflow.py`
    - `_copy_bundled_tools`: local fallback (`LF_RELEASE_BINARY` unset) changes from `["cargo", "build", "--release", "--bin", "lf"]` to `["cargo", "build", "--release", "--locked", "--bin", "lf"]`. Invoked by `scripts/loopflow-dev.py release` or direct `python3 scripts/release-loopflow.py`.
  - `python/tests/test_release_automation.py`: enforce the invariant across every `cargo` step in `package-build.yml` (every job step running `cargo ` passes `--locked`), in addition to pinning `"cargo build --release --locked"` in `native-packages` and `"cargo test --locked"` in `acceptance`.
  - `python/tests/test_release_loopflow.py`: add unit test covering `_copy_bundled_tools` when `LF_RELEASE_BINARY` is unset, asserting `--locked` is passed to `cargo build`.
- **Absent / error states:** If `Cargo.lock` is missing or out of sync with any workspace `Cargo.toml`, Cargo exits non-zero immediately before compiling or updating the lockfile, failing the package build instead of shipping silently resolved crate versions.
- **Probed facts:**
  - `cargo metadata --locked --format-version 1` exits 0 on current `HEAD`, confirming `Cargo.lock` is already in sync.
  - `scripts/check_repo_rules.py` `_check_workflows` checks `fetch-depth: 0` for jobs running `cargo `; both `acceptance` and `native-packages` already set `fetch-depth: 0`.
  - `scripts/macos_inputs.py` routes any `.github/workflows/` edit to all macOS CI jobs automatically.

## Boundaries, security & privacy

- **Security and privacy (install and release publishing):**
  - Tightens release supply-chain integrity: the workflow that produces published `lf` tarballs (and the ARM64 `lf` binary bundled inside the signed, notarized `Loopflow.dmg`) can no longer resolve unreviewed crate versions from crates.io if `Cargo.lock` ever drifts.
  - No changes to signing secrets, protected environments (`signing`, `release`, `website`), artifact upload/download boundaries, or `release/install.sh` verification.
  - `lf security-review` is not required: this strictly narrows Cargo's build behavior and introduces no auth, secret, telemetry, or untrusted-input paths.
- **Latency / recovery:** `--locked` adds zero network or compile overhead. Recovery from a legitimate lockfile mismatch is updating `Cargo.lock` in a commit and re-running CI/release.

## What goes

- **Deleted:** nothing (in-place flag addition and test updates).
- **Exclusions (passed over for this Task):**
  - `scripts/release-loopflow.py` `swift build -c release` and `.github/workflows/macos.yml` SwiftPM builds: `Package.resolved` pinning (`--only-use-versions-from-resolved-file`) is a separate SwiftPM surface not exercised in the same way and outside LOO-1122's Cargo scope; handle in a separate Task if wanted.
  - `.github/workflows/ci.yml` (`cargo clippy`, `cargo nextest archive`) and `macos.yml` (`cargo test --no-run`): `ci.yml` already runs `cargo fetch --locked` in `python-test`, and `macos.yml` already builds `lf` with `cargo build --locked`. Not widening PR CI scope here.
  - Global `check_repo_rules.py` rule requiring `--locked` on every `cargo` call across workflows: unnecessary abstraction when `test_release_automation.py` already owns `package-build.yml` assertions.

## Passes

Single pass — cohesive, small change across workflow, local release script, and their existing tests:

1. **Lock release Cargo builds and pin with tests**
   - Edit `.github/workflows/package-build.yml`: add `--locked` to `cargo build --release` in `native-packages` and `cargo test` in `acceptance`.
   - Edit `scripts/release-loopflow.py`: add `"--locked"` to `cargo_cmd` in `_copy_bundled_tools`.
   - Edit `python/tests/test_release_automation.py`: assert that every `cargo` step across `package-build.yml` includes `--locked`, and pin `"cargo build --release --locked"` in `native-packages` and `"cargo test --locked"` in `acceptance`.
   - Edit `python/tests/test_release_loopflow.py`: test that `_copy_bundled_tools` passes `"--locked"` when `LF_RELEASE_BINARY` is unset.
   - Verify with the demo commands above (plus `uv run ruff check` on touched Python files).

## Deferred findings

- **SwiftPM release build remains unlocked (`scripts/release-loopflow.py:331`, `.github/workflows/macos.yml:72,77`) — separate outcome (small):** `release-loopflow.py` runs `swift build -c release` without `--only-use-versions-from-resolved-file`, even though `scripts/third_party.py` already hashes `swift/Package.resolved` alongside `Cargo.lock` into `inventory.json` and `scripts/build_xcode_ci.py` passes `-disableAutomaticPackageResolution`. A stale `Package.resolved` would resolve fresh Sparkle versions and fail late in `third_party.py` after compiling. Kept out of LOO-1122's Cargo scope; worth a small follow-up Task under LOO-1172 once verified on macOS CI with the `swift/.build` cache and `GhosttyKit` binary target.
- **Local worktree builder and PR CI Cargo commands — note:** `scripts/install.py:135` (`install.py local`) runs `cargo build -p loopflow --release` without `--locked` (unlike `scripts/loopflow-dev.py:571`), and `ci.yml` (`cargo clippy`, `cargo nextest archive`) / `macos.yml` (`cargo test --no-run`) rely on `ci.yml:364` (`cargo fetch --locked`). Leaving these untouched is intentional: `install.py local` is a developer worktree build and PR CI already fails on lockfile drift in `python-test`.
