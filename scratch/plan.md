# Plan: Support patch releases from maintenance branches (`LOO-1220`)

## User-visible outcome

Teams maintaining an older minor release line (for example `release/v0.5` branched from `v0.5.2` after `main` moved to `v0.6.0`) can check, generate notes for, inspect, and cut patch releases directly with `lf repo release`:

- `lf repo release check --branch release/v0.5` lists only commits and merged PRs targeting `release/v0.5` since the latest reachable tag (`v0.5.2`), ignoring `v0.6.0` on `main`.
- `lf repo release run patch --branch release/v0.5` (or configured `branch: release/v0.5` on a release target in `.lf/config.yaml`) bumps `0.5.2` → `0.5.3`, runs `verify` and `prepare` hooks on the branch's checkout, generates release notes scoped to `v0.5.2..origin/release/v0.5`, opens and lands the release PR against `--base release/v0.5`, builds and verifies the merged commit under a provisional candidate ref, pushes `v0.5.3` only after verification succeeds, and publishes without demoting GitHub's `Latest` / `stable` marker behind `v0.6.x`.
- `lf repo release run minor --branch release/v0.5` and `major` are refused before touching Git or GitHub; passing an explicit `X.Y.Z` remains available when a non-patch version on a non-default branch is genuinely intended.
- Re-running `lf repo release run patch --branch release/v0.5` after an interruption resumes that branch's PR, candidate build, or incomplete tag under the same observe → classify → converge-or-refuse contract without disturbing `main`.

## Demo

In a repository with `v0.5.2` on `main`, a newer `v0.6.0` on `main` marked GitHub `Latest`, and a bugfix merged into `release/v0.5`:

```bash
lf repo release check --branch release/v0.5
# shows only the fix commit(s) and PR(s) merged into release/v0.5 since v0.5.2

lf repo release run minor --branch release/v0.5
# exits non-zero: refusing minor bump on maintenance branch release/v0.5 (latest v0.5.2)

lf repo release run patch --branch release/v0.5 --json
# opens & lands PR targeting release/v0.5, verifies candidate, tags v0.5.3 on release/v0.5,
# publishes v0.5.3 without moving Latest away from v0.6.0, and prints:
# {"state":"released","target":"default","branch":"release/v0.5","version":"0.5.3","tag":"v0.5.3",...}
```

## Acceptance check

Headless integration test in `rust/loopflow/tests/release_tests.rs` plus CLI/protocol checks:

```bash
cargo test -p loopflow --test release_tests maintenance_branch
cargo test -p loopflow --test documented_commands
cargo test -p loopflow-definitions
cargo test -p loopflow-execution --lib engine::repo::
```

The end-to-end maintenance-branch test sets up a `TestRepo` with `v0.5.2`, advances `main` to `v0.6.0` (published and `isLatest: true`), branches `release/v0.5` from `v0.5.2`, merges a fix PR into `release/v0.5`, and asserts through `lf repo release check --branch release/v0.5`, `lf repo release run minor --branch release/v0.5`, and `lf repo release run patch --branch release/v0.5 --json`:
1. `check` reports `previous_tag: "v0.5.2"`, `branch: "release/v0.5"`, and only the fix commit/PR (excluding `v0.6.0` commits).
2. `run minor` and `run major` fail closed before creating a worktree, PR, or tag.
3. `run patch` opens the release PR with `--base release/v0.5`, runs `prepare` hooks with `LF_RELEASE_BRANCH=release/v0.5`, generates notes for `v0.5.2..origin/release/v0.5`, dispatches the candidate workflow against the merged `release/v0.5` commit, tags `v0.5.3` on that commit after verification succeeds, finalizes with `--latest=false`, skips `advance_stable`, and leaves `v0.6.0` as `Latest`.
4. A follow-up `run patch --branch release/v0.5` returns `NoChanges` with `latest_tag: "v0.5.3"`, and `check` on `main` still sees `v0.6.0` as its baseline.

## Source of truth

- **Branch and commit history**: `origin/<branch>` (fetched via `+refs/heads/<branch>:refs/remotes/origin/<branch>`).
- **Preceding tag for a branch**: the highest-version tag matching `<tag_prefix>v*` reachable from `origin/<branch>` (`git tag -l <pattern> --merged origin/<branch> --sort=-version:refname`), after force-reconciling matching tags from `origin`.
- **Maintenance classification**: `branch != default_branch` (`ReleaseBranch::is_maintenance()`).
- **PR and release state**: GitHub PRs targeting `<branch>` (`--base <branch>`, `baseRefName`), GitHub Actions runs for `release-candidate/<target>/<tag>/<commit>`, GitHub Releases, and `stable` (`isLatest`) ordered strictly by semver (`candidate.version > current`).
- **Concurrency authority**: per-target advisory OS lock `ReleaseLock` (`.lf/locks/release-<sha256(target)>.lock`), inherited via `LF_RELEASE_LOCK_FD` by `lf release publish` and publisher subprocesses.

## Design choices made for review

1. **Explicit `X.Y.Z` as the override for non-patch releases on maintenance branches** (instead of adding a `--allow-minor` / `--force` flag).
   - `patch` (and omitted version) works on any branch.
   - `minor` and `major` keywords are refused on maintenance branches (`branch != default_branch`) with an error naming the branch, latest reachable tag, and explicit `X.Y.Z` escape hatch.
   - An explicit `X.Y.Z` is allowed when no conflicting tag exists on another branch, keeping the CLI, server wire protocol, and Swift mirror free of single-use override flags.
2. **Skip `advance_stable` on maintenance branches** (instead of running global `stable` promotion at the end of a maintenance-branch release).
   - Cutting a backport `v0.5.3` on `release/v0.5` never mutates GitHub's `Latest` / `stable` marker or triggers `publisher promote` for an unrelated `main` release that happened to finish soaking.
   - `lf release publish --finalize` already passes `--latest=false`, and `stable_advance` (run on `main` or via `lf repo release promote`) already enforces strict semver monotonicity (`candidate.version > current`), so `v0.5.3` can never demote `Latest` behind `v0.6.x`.
3. **Keep `ReleaseLock` scoped per `target`** (instead of per `(target, branch)`).
   - `release_publish` (`ops/release.rs:652`) only receives `tag` (not `branch`) and verifies the inherited `LF_RELEASE_LOCK_FD` inode against `release-<sha256(target)>.lock` (`ops/release_lock.rs:53-55`). Per-target locking keeps publisher fd inheritance intact and serializes concurrent runs for the same target so they cannot race on GitHub Releases or publisher host state.
4. **Long-only `--branch` CLI flag (no `-b` short flag)**.
   - `-b` is already global `--batch` on `Cli` (`rust/loopflow/src/lf/mod.rs:105`).
5. **Uniform `--merged origin/<branch>` tag discovery for `release_check`, `release_run`, and `release_notes`**.
   - Without scoping `main`'s tag discovery to `origin/main`, a backport `v0.5.3` cut before `v0.6.0` is tagged would become `main`'s `latest_tag` — truncating `merged_prs_between` by `v0.5.3`'s date and causing an incomplete `v0.5.3` on `release/v0.5` to hijack `main`'s `release_run` (`ops/release.rs:906-936`).
   - `release_status` without `--branch` (and no target `branch:`) keeps reading the newest overall tag for the target (preserving existing local-tag status fixtures in `release_tests.rs:3799-3888`); with `--branch` or configured `target.branch`, `release_status` fetches `origin/<branch>` and scopes to `--merged origin/<branch>`.
   - `release_check_reconciles_version_tags_to_origin` (`release_tests.rs:871-892`) pushed its repaired commit to `refs/heads/tag-repair` instead of `main` only to get the object into the bare remote; updating it to push `HEAD` to `origin/main` preserves the exact stale-local-tag reconciliation test while matching real repository topology.

## Affected surfaces and consumers

- **Config (`rust/loopflow-execution/src/config.rs`)**:
  - `ReleaseTargetConfig`: add `#[serde(default)] pub branch: Option<String>` so repos can declare a configured release line per target (CLI `--branch` overrides it; default remains the repo's default branch).
- **Release engine (`rust/loopflow-execution/src/ops/release.rs`)**:
  - Add `ReleaseBranch` (`name`, `default_branch`, `explicit`) and `resolve_release_branch` with `origin/` / `refs/heads/` stripping and `git check-ref-format --branch` validation.
  - Add `branch: Option<&str>` parameter to `release_run`, `release_check`, `release_notes`, `preview_release_notes`, and `release_status`.
  - Add `branch: String` field to `ReleaseChangeSet`, `ReleaseReceipt`, `ReleaseRunOutcome::NoChanges`, `ReleaseStatusResult`, and `ReleaseNotesContext`.
  - Move auto-manifest detection (`detect_manifests`) from `build_release_target` into `bump_manifest_versions` so a maintenance branch detects manifests from its own checkout rather than `main`'s worktree.
  - Replace all hardcoded `get_default_branch` / `origin/{default_branch}` calls in `release_check`, `release_run`, `release_notes`, `preview_release_notes`, `collect_release_changes`, `collect_version_changes`, `merged_prs_between`, `finish_release_pr` (`NeedsIntegration` and `NeedsRepair`), and candidate retry checks with `ReleaseBranch`.
  - Pass `LF_RELEASE_BRANCH` (and `LF_RELEASE_DEFAULT_BRANCH`) env vars to `verify`, `prepare`, and `publisher` commands, and support `{branch}` in `run_release_hooks` (validated safe characters only).
  - Add `baseRefName` (`#[serde(default)]`) to `GhReleasePr` and fail closed if an existing open or merged release PR targets a different base branch.
  - Verify tag branch ancestry (`is_ancestor(repo, tag_sha, source_commit)`) before resuming an existing remote tag so cross-branch version collisions fail closed instead of resuming another branch's release.
- **PR landing (`rust/loopflow-execution/src/ops/land.rs`)**:
  - Add `pub base_branch: Option<String>` to `LandOptions` (all existing callers pass `None`; `release_land_options` sets `Some(branch.name.clone())`).
  - Use `base_branch.unwrap_or(default_branch)` for `retarget_open_pr` and `create_pr_from_pushed_branch` in `prepare_pr`.
- **CLI (`rust/loopflow/src/lf/mod.rs`, `rust/loopflow/src/lf/commands/ops/mod.rs`)**:
  - Add `--branch <BRANCH>` to `ReleaseCommand::{Run, Check, Notes, Status}`.
  - Fix stale `ReleaseCommand::Publish::finalize` doc comment (it publishes without marking `Latest`).
  - Print `Branch:` in `release_status_cmd` and release receipts when non-default (or always in `status`).
- **Engine, server protocol, DTO fixtures, and Swift (`rust/loopflow-execution/src/engine/repo.rs`, `rust/loopflow/src/lf/commands/write.rs`, `rust/loopflow-execution/tests/fixtures/dto/server/repo_release.json`, `swift/Loopflow/Services/RegistryQuery.swift`, `swift/LoopflowTests/ServerProtocolTests.swift`, `rust/loopflow/src/server/README.md`)**:
  - Thread `branch: Option<&str>` through `engine::repo::{release, spell_release, carry_release}`.
  - Add required nullable `branch: Option<String>` to `Write::RepoRelease` (`repo.release`), its DTO fixture, Swift `ServedWrite.repoRelease`, and `ServerProtocolTests`.
- **Builtin skill & docs**:
  - `rust/loopflow-definitions/src/builtins/ops/skill/release-run.md` (preserving every durable-restart contract phrase asserted by `builtins.rs:322-338`).
  - `docs/ops.md`, `docs/config.md`, `docs/dev/environment.md`.

## Absent and error states

| State | Behavior |
|---|---|
| `--branch` empty or fails `git check-ref-format --branch` | Fail fast with invalid release branch error before network or Git mutation. |
| Target branch missing on `origin` | `git fetch origin +refs/heads/<branch>:refs/remotes/origin/<branch>` fails with a clear message naming `<branch>`. |
| `minor` or `major` requested on a maintenance branch | Refused before verification, worktree, or PR creation; error names the branch, latest reachable tag, and explicit `X.Y.Z` option. |
| No reachable tag on the maintenance branch + `patch` | Refused with existing `"no previous tag; pass an explicit X.Y.Z version for the first release"`. |
| No commits since latest reachable tag on `<branch>` | `release_check` exits 1 with empty-range message; `release_run` returns `ReleaseRunOutcome::NoChanges` naming `branch` and `latest_tag`. |
| Computed or explicit tag already exists on another branch (not an ancestor of `origin/<branch>`) | Refused with the conflicting tag, commit SHA, and target branch instead of silently resuming another branch's tag. |
| Existing open or merged release PR for the same version targets a different base branch (`baseRefName != branch`) | Refused fail-closed without mutating the PR or building its commit. |
| Existing candidate workflow built a commit not on `origin/<branch>` | Refused fail-closed instead of tagging or publishing across branches. |
| Maintenance branch has an active release lock for the same target | Returns `OpsError::ReleaseDeferred` (same as concurrent runs on `main`). |
| Maintenance branch `release_check` on `github-release` target when regressions cannot be read | Succeeds (maintenance branch runs do not advance `stable`; `main` still fails fast on unreadable regressions). |

## Operational boundary

- Tag discovery (`git tag -l <pattern> --merged origin/<branch>`) runs locally in milliseconds after the existing targeted `git fetch origin +refs/tags/<pattern>:refs/tags/<pattern>` and single-branch fetch `+refs/heads/<branch>:refs/remotes/origin/<branch>`.
- `gh pr list --state merged --base <branch>` keeps the existing `RELEASE_QUERY_PR_LIMIT = 1000` and commit-SHA membership filter, scoped to `<branch>` so maintenance branches with few backport PRs query even less data than `main`.
- All existing timeouts (60 min PR merge poll, 60 min workflow poll, 15 min artifact download) and worktree-lease / `ReleaseLock` semantics hold unchanged per target branch.

## Security and privacy

- **Scope**: Touches release publishing (`ops/release.rs`), Git ref/branch handling, GitHub PR/release mutations, and shell hook execution (`verify` / `prepare`).
- **Protections**:
  - Branch names from `--branch` or `.lf/config.yaml` are validated via `git check-ref-format --branch` before any Git or `gh` call and passed as discrete argv elements (never shell-interpolated into `git`/`gh`).
  - `LF_RELEASE_BRANCH` and `LF_RELEASE_DEFAULT_BRANCH` are passed via process environment variables; `{branch}` placeholder substitution in `sh -c` hooks rejects branch names containing characters outside `[A-Za-z0-9._/@+-]` so crafted branch names cannot inject shell commands.
  - Exact-commit verification (`verify_source`, candidate ref, publisher `prepare` before tagging), `ReleaseLock` fd inheritance, and `--latest=false` remain enforced; skipping `advance_stable` on maintenance branches prevents backport releases from altering the `Latest` / `stable` channel or invoking `publisher promote`.
- **Review call**: Run `lf security-review` before delivery because this change touches release publishing and untrusted branch-name inputs into hooks and Git/GitHub commands.

## Exclusions

- **Loopflow's own repo-specific scripts** (`scripts/publish_release.py` and `scripts/check_migrations.py`): those implement Loopflow's website deployment, Sparkle preview appcast, and SQLite migration-history policy for `main`. Exposing `LF_RELEASE_BRANCH` gives those scripts (and any repository's publisher/hooks) the signal they need if/when Loopflow cuts its own maintenance branch, without modifying Loopflow's production publisher policy in this Task.
- **Per-branch `stable` channels**: GitHub Releases have one `Latest` pointer per repository; maintenance branches publish versioned releases without managing separate `stable` pointers.
- **Creating maintenance branches**: operators create and push `release/v0.5` with Git; `lf repo release` targets existing remote branches.

## What goes

- Hardcoded `get_default_branch` assumptions in `ops/release.rs` (`release_check`, `release_run`, `release_notes`, `collect_release_changes`, `merged_prs_between`, `finish_release_pr`) and hardcoded `main_branch` in `ops/land.rs:prepare_pr` (replaced by `LandOptions.base_branch`).
- Eager manifest auto-detection against `main_repo` inside `build_release_target` (replaced by checkout-local detection in `bump_manifest_versions`).
- Stale doc comment on `ReleaseCommand::Publish::finalize` ("and mark it latest").
- `release_check_reconciles_version_tags_to_origin`'s side-branch push (`HEAD:refs/heads/tag-repair`) replaced with pushing to `main` so the reconciled tag sits on the branch's history.

## Passes

### Pass 1: Branch-scoped release core, guardrails, and PR/candidate targeting
- **Files**: `rust/loopflow-execution/src/config.rs`, `rust/loopflow-execution/src/ops/land.rs`, `rust/loopflow-execution/src/ops/release.rs`, `rust/loopflow/tests/release_tests.rs`.
- **Proves first**: The entire maintenance-branch release mechanism end-to-end in Rust tests:
  - `release_check` and `release_notes` scope tags (`--merged origin/<branch>`), commits, and merged PRs (`--base <branch>`) to `release/v0.5` after `v0.6.0` ships on `main`, and `main` stays unaffected after `v0.5.3` ships on `release/v0.5`.
  - `minor` / `major` keywords fail closed on a maintenance branch; `patch` and explicit `X.Y.Z` work.
  - `release_run` opens, retargets, and reintegrates (`NeedsIntegration`) the release PR against `release/v0.5`, detects manifests from the maintenance worktree, runs `verify`/`prepare` hooks with `LF_RELEASE_BRANCH`, dispatches the candidate workflow on the merged `release/v0.5` commit, tags `v0.5.3` only after verification succeeds, skips `advance_stable`, and keeps `Latest` at `v0.6.0`.
  - Re-entry resumes an incomplete tag, open/dirty PR, or failed candidate per branch, and fails closed on mismatched PR `baseRefName` or cross-branch tag collision.

### Pass 2: CLI `--branch`, server `repo.release` wire type, and Swift mirror
- **Files**: `rust/loopflow/src/lf/mod.rs`, `rust/loopflow/src/lf/commands/ops/mod.rs`, `rust/loopflow-execution/src/engine/repo.rs`, `rust/loopflow/src/lf/commands/write.rs`, `rust/loopflow-execution/tests/fixtures/dto/server/repo_release.json`, `rust/loopflow/src/server/README.md`, `swift/Loopflow/Services/RegistryQuery.swift`, `swift/LoopflowTests/ServerProtocolTests.swift`.
- **Proves**: `lf repo release check|run|notes|status --branch <branch>` parses and executes end-to-end; `repo.release` server DTO round-trips in Rust and Swift (`ServerProtocolTests/everyEncodedOperationIsTheDescribedOperation`).

### Pass 3: Docs, builtin skill, and security review
- **Files**: `rust/loopflow-definitions/src/builtins/ops/skill/release-run.md`, `docs/ops.md`, `docs/config.md`, `docs/dev/environment.md`.
- **Proves**: `documented_commands` and `builtins` tests pass with updated maintenance-branch examples and preserved restart-contract text; `lf security-review` clears branch-input handling and release publication safety.

## Done when

- `lf repo release check --branch <branch>`, `notes --branch <branch>`, `status --branch <branch>`, and `run [patch|X.Y.Z] --branch <branch>` (plus configured `release.targets.<name>.branch`) cut and resume patch releases on maintenance branches independently of `main`.
- `minor` and `major` keyword bumps are rejected on maintenance branches; explicit `X.Y.Z` works unless the tag belongs to another branch.
- Release PRs open, reintegrate, and land against the maintenance branch, with `prepare` hooks, release notes, candidate builds, and tag creation all scoped to that branch's commits.
- Re-entry preserves observe → classify → converge-or-refuse per target branch, and cutting a backport patch never demotes GitHub's `Latest` / `stable` marker behind a newer release line.
- `repo.release` server protocol and Swift mirror carry `branch`, and `release-run` skill plus release docs document maintenance-branch patch releases.
