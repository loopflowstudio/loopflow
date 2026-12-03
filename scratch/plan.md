# Plan: Support patch releases from maintenance branches (`LOO-1220`)

## Outcome

A repository whose `main` has moved to `v0.6.0` can ship `v0.5.3` from `release/v0.5` with `lf repo release`:

- `lf repo release check|notes|status --branch release/v0.5` read the last tag reachable from `origin/release/v0.5` (`v0.5.2`) and only that line's commits and PRs.
- `lf repo release run patch --branch release/v0.5` bumps `0.5.2 → 0.5.3`, runs `verify`/`prepare` in the line's checkout with `LF_RELEASE_BRANCH=release/v0.5`, lands the release PR against `release/v0.5`, builds the merged commit as a candidate, pushes `v0.5.3` only after it verifies, and publishes with `--latest=false` like every release. `Latest` stays on `v0.6.0`.
- `run minor|major --branch release/v0.5` is refused before hooks, worktree creation, GitHub calls, or pushes. An explicit `X.Y.Z` is accepted subject to the last tag.
- An exact `X.Y.Z` older than the branch's last tag is refused at the same point. For `run 0.5.3` on `main` at `v0.6.0`, the error is "0.5.3 is older than v0.6.0, the last release on main; to patch an older branch pass --branch". An exact version whose tag already exists can resume on a branch that contains its commit.
- `status` prints `Last release: v0.5.3 on release/v0.5` on every branch, `main` included; no `Preview:` label, no separate `Branch:` line.
- Re-running after an interruption resumes that line's PR, candidate or tag under the existing observe → classify → converge-or-refuse contract.

The release line is named only by `--branch` (long-only; `-b` is `--batch`). Omitted means the default branch.

## Release PR identity includes the branch (F1)

Pass 1 stopped before code: a release PR head is `<author>/release-<target>-v<version>`, and `find_release_pr` finds it by that head alone. `release_version` arms an open match (`arm_resumed_release`, `rust/loopflow-execution/src/ops/release.rs:1734`) before any merge commit exists, so `run patch --branch release/v0.5` would arm an interrupted `0.5.3` PR against `main` and GitHub would merge it there. A local bare-origin probe showed it: both runs picked `jack/release-default-v0-5-3`, and ancestry refused only after `origin/main` advanced. A pushed head with no PR is reused the same way by `create_named_worktree`.

Fix (review Q1 → 1a): `release_worktree_name` (`release.rs:1343`) takes the line and appends the sanitized branch off the default branch only, plus eight hex characters of the branch's SHA-256 (third review Q2 → 2a; pass 3) — `jack/release-default-v0-5-3-on-release-v0-5-<8 hex>`. The digest settles punctuation twins (`release/v0.5` vs `release-v0.5` both flatten to `release-v0-5`; security review) before the format ships; changing it once a maintenance release is in flight would give that release a second PR. `main`'s heads stay as today, so an in-flight release survives the `lf` upgrade and no fixture literal moves. Everything downstream (`release_branch_name`, `find_release_pr`, worktree, cleanup) keys on that name. No `baseRefName`, no second guard; the one ancestry check covers merged PR, candidate and tag again. Passed over: 1b (uniform naming; an in-flight release on `main` would get a second PR) and 1c (observed-base refusal; needs a second guard and makes the person clean up a stray PR first).

## Demo

Repository with `v0.5.2`, then `v0.6.0` on `main` (GitHub `Latest`), and a fix merged into `release/v0.5`:

```bash
lf repo release check --branch release/v0.5        # only the fix, since v0.5.2
lf repo release run minor --branch release/v0.5    # refused: names branch, v0.5.2, and the X.Y.Z way through
lf repo release run patch --branch release/v0.5 --json
# {"state":"released","branch":"release/v0.5","version":"0.5.3","tag":"v0.5.3",...}; Latest still v0.6.0
```

## Acceptance check

`rust/loopflow/tests/release_tests.rs` gains a `maintenance_branch` test driving the CLI over a `TestRepo` + fake `gh`:

1. `check --branch release/v0.5` reports `previous_tag: "v0.5.2"`, `branch: "release/v0.5"`, and only the fix commit/PR.
2. `run minor` / `run major --branch release/v0.5` fail before any worktree, PR or tag.
3. `run patch --branch release/v0.5` opens the PR with `--base release/v0.5`, the `prepare` hook sees `LF_RELEASE_BRANCH=release/v0.5`, notes cover `v0.5.2..origin/release/v0.5`, the candidate builds the merged `release/v0.5` commit, `v0.5.3` is tagged on it after verification, finalize passes `--latest=false`, and `v0.6.0` stays `Latest`.
4. Re-entry: with an open `0.5.3` release PR against `main` (head `…-v0-5-3`), `run patch --branch release/v0.5` leaves it alone, opens `…-v0-5-3-on-release-v0-5`, and `origin/main` does not move.
5. `run 0.5.3` without `--branch` (main at `v0.6.0`) is refused before any worktree, PR or tag.
6. A second `run patch --branch release/v0.5` returns `NoChanges` with `latest_tag: "v0.5.3"`; `check` on `main` still reports `v0.6.0`.

```bash
cargo test -p loopflow --test release_tests maintenance_branch
cargo test -p loopflow --test integration documented_commands
cargo test -p loopflow-definitions release_run_names_its_durable_restart_contract
```

## Model

- **`ReleaseLine { branch, is_default }`** in `ops/release.rs`, built once per command from `--branch` (strip `origin/` / `refs/heads/`, validate with `git check-ref-format --branch`, fetch `+refs/heads/<b>:refs/remotes/origin/<b>`). Not `ReleaseBranch`: that word already means the release PR's head branch (`release_branch_name`, `fetch_release_branch`).
- **Last tag on a line**: the newest `<tag_prefix>v*` reachable from `origin/<branch>` (`git tag -l … --merged origin/<branch> --sort=-version:refname`) after the existing forced tag fetch. One definition, used by `check`, `run`, `notes` and `status` — bare `status` included. `latest_tag_optional` (`rust/loopflow-execution/src/ops/release.rs:3315`) takes the line.
- **`!is_default`** changes two things: `minor`/`major` keywords are refused, and the release PR head carries the branch (F1). Nothing else branches on it.
- **Exact versions** (F2, review Q2 → 2a): `resolve_version` (`:3250`) refuses an exact `X.Y.Z` lower than the line's last tag unless that tag already exists (resume). Same rule as the keyword refusal, seen from the other side. Passed over: leaving it to ancestry, which fires only after the PR merged into the wrong branch.
- **Status wording** (F4, review Q3 → 3a): `ReleaseStatusResult.preview_tag` (`:212`) becomes `last_tag`; CLI prints `Last release: <tag> on <branch>` for every branch. Passed over: 3b (keep `Preview:` on main only; two wordings for one idea).
- **One invariant** replaces three guards: the commit about to be tagged or resumed is an ancestor of `origin/<branch>`. Checked where the commit is chosen — end of `release_version` (`:876`) and in `resume_existing_release` (`:1110`). Covers a merged PR, a tag from another line, and a candidate built off the line; F1 keeps open PRs apart. No `baseRefName` on `GhReleasePr`.
- **Hooks**: `LF_RELEASE_BRANCH` env var on `verify`, `prepare` and publisher commands. No `{branch}` placeholder (Git allows `;` and `$(` in branch names), no `LF_RELEASE_DEFAULT_BRANCH`.
- **`stable` unchanged.** `stable_advance` already orders by version (`candidate.version > current`), so `v0.5.3` cannot pull `Latest` back from `v0.6.0`; `advance_stable` runs after a line release as after any run, and `check`'s regression-readability requirement (`:459`) applies on every line.
- **Lock**: `ReleaseLock` stays per target (publisher fd inheritance verifies `release-<sha256(target)>.lock`).
- **Land**: `LandOptions.base_branch: Option<String>` (`ops/land.rs:187-217` use it over `get_default_branch`); release sets it from the line, every other caller passes `None`.
- **Manifests**: auto-detection moves from `build_release_target` into `bump_manifest_versions`, so it reads the tree being released.
- **Commands from the main checkout's config** (review Q3 → 3a; third review Q1 → 1a, pass 3): `verify`/`prepare`/publisher come from the main checkout's `.lf/config.yaml`, as before this branch and as `publish`/`tag`/`bump`/`stable`/`promote` already read it, executed in the line's files. One resolver: `resolve_release_line` = `resolve_repo_and_target` + `ReleaseLine::resolve`. Passed over (1b): every release command reads the invoking checkout, which would let a `release/v0.5` checkout carry its own hooks but lets an unmerged Task-worktree edit drive a real release. Pass 1 built the invoking-checkout reading for `run`/`check`/`notes`/`status` only, splitting one run across two sources. A script renamed on `main` after the line was cut fails with "not found"; the fix is a backport or a conditional in the hook.

## Changes

- `rust/loopflow-execution/src/ops/release.rs`: `ReleaseLine`; line-aware `release_worktree_name`; exact-version floor in `resolve_version`; `preview_tag` → `last_tag`; `branch: Option<&str>` on `release_run`, `release_check`, `release_notes`, `preview_release_notes`, `release_status`; `branch: String` on `ReleaseChangeSet`, `ReleaseReceipt`, `ReleaseRunOutcome::NoChanges`, `ReleaseStatusResult`, `ReleaseNotesContext`; every `get_default_branch` / `origin/{default}` site (`:495`, `:883`, `:1829`, `:3348`, `:3474`) reads the line; keyword refusal; ancestry invariant; `LF_RELEASE_BRANCH`.
- `ops/land.rs`: `LandOptions.base_branch`.
- `engine/repo.rs` callers pass `None` for the branch (server write unchanged).
- CLI (`lf/mod.rs`, `lf/commands/ops/mod.rs`): `--branch` on `ReleaseCommand::{Run, Check, Notes, Status}`; `Last release: <tag> on <branch>` in status, branch in receipts; fix the `Publish::finalize` doc comment ("and mark it latest" — it passes `--latest=false`).
- Tests: existing status fixtures that tag locally (`release_tests.rs` ~3799-3888) and `release_check_reconciles_version_tags_to_origin` (~871-892, pushes to `refs/heads/tag-repair`) move their tags onto `main`'s history so line-scoped discovery sees them.
- Docs (drafted in place):
  - `docs/ops.md` (`## Releases` → `### Maintenance branches`)
  - `docs/config.md` (`## Releases`: `LF_RELEASE_BRANCH`, hook checkout vs. release checkout, maintenance-branch bump rules)
  - `rust/loopflow-definitions/src/builtins/ops/skill/release-run.md` (`--branch`, line-scoped range/PR/re-entry, `LF_RELEASE_BRANCH`)
  - `docs/dev/environment.md` (`LF_RELEASE_BRANCH`)

## Absent and error states

| State | Behavior |
|---|---|
| `--branch` empty or invalid ref name | Refused before any fetch or mutation. |
| Branch missing on `origin` | Fetch fails, message names the branch. |
| `minor`/`major` on a non-default line | Refused; names branch, last tag, and explicit `X.Y.Z`. |
| Exact `X.Y.Z` below the branch's last tag, tag absent | Refused after the fetch, before release work begins. Names the last tag, the branch, and `--branch`. |
| Open release PR for the same version on another branch | Untouched; this branch opens its own head. |
| No reachable tag + `patch` | Existing "no previous tag; pass an explicit X.Y.Z" error. |
| Nothing since the last tag | `check` exits 1; `run` returns `NoChanges` with `branch` and `latest_tag`. |
| Tag, merged PR or candidate commit not an ancestor of `origin/<branch>` | Refused, naming the tag/commit and the line. Only arises when one version is released from two lines. |
| Same target already releasing | `ReleaseDeferred`, as today. |

## Exclusions

- Config key for a target's branch (review Q1 → flag only). A target that permanently lives on another branch is a different feature with different rules.
- `branch` on the `repo.release` server write and its Swift mirror (review Q4 → add it with the Desktop control that sets it; nothing in the app starts a release).
- Per-line `stable` (review Q2 → stable is the newest good version whichever line it came from).
- Creating maintenance branches; Loopflow's own `scripts/publish_release.py` (it would need to read `LF_RELEASE_BRANCH` before Loopflow cuts a line of its own).

## Passes

1. **Branch-scoped release end to end** — built in `fcf8cb0565`. The maintenance CLI fixture and 14 focused release regressions passed.
2. **Docs, skill, security review** — `77a274745a`. Documented-command, prompt golden, release skill contract and CLI parser checks passed. Security review (`scratch/security-review.md`) found the head-name collision; concept review 3 (`scratch/concept-review.html`, against HEAD) met every earlier target and raised F1–F3.
3. **Settle the shipped shapes** (next) — three small changes, no new fixture:
   - F1: `resolve_release_line` calls `resolve_repo_and_target` and adds the line; its own `load_config_or_default(discover_repo_root(...))` goes. `docs/config.md:524` and `release-run.md:48` say "the main checkout's `.lf/config.yaml`".
   - F3: digest suffix in `release_worktree_name`; unit test beside `release_worktree_names_are_flat` (`release.rs:5299`) that `release/v0.5` and `release-v0.5` give different names; the fixture literal at `release_tests.rs:1204` moves. The security review's two-branch CLI fixture is passed over: the unit test fails if the digest goes, which is the feature.
   - F2: `docs/ops.md` `### Maintenance branches` opens with the two steps before release — `git push origin v0.5.2:refs/heads/release/v0.5` once, then the fix PR with `gh pr create --base release/v0.5`, merged on GitHub — and warns that `lf land` lands on the default branch and retargets an open PR to it. Mirror the warning in `release-run.md`.
   - Checks: `cargo test -p loopflow-execution --lib ops::release::`, `cargo test -p loopflow --test release_tests maintenance_branch`, `cargo test -p loopflow-definitions release_run_names_its_durable_restart_contract`, `documented_commands`.

This shallow checkout ran the focused Rust tests with `LOOPFLOW_MIGRATION_ORDER=$PWD/target/loo-1220-migration-order.txt`, generated from first-parent history and checked against the packaged order and all 49 slugs.

## Review targets

Every pass-1/2 target was met at `9d67556fce` (concept review 3). The next review passes when:

- One function loads release config for every `lf repo release` command, from the main checkout; no `discover_repo_root` config read remains in `ops/release.rs`. Docs and the skill say "main checkout".
- A release PR head off the default branch ends in eight hex characters of the branch's SHA-256; default-branch heads are unchanged; a unit test shows `release/v0.5` and `release-v0.5` give different heads.
- `docs/ops.md` `### Maintenance branches` shows creating the branch from the last tag and merging a fix into it before `check`, and says `lf land` cannot land a PR on a non-default branch.
- `maintenance_branch` and the focused release tests still pass.

## Review decisions (headless; recommended options taken, reversible)

- Review 1 (plan): flag only, no config `branch:` key; `stable` unchanged (version ordering already protects `Latest`); one tag-discovery definition; `LF_RELEASE_BRANCH` env var only; one ancestry invariant; no wire/Swift field.
- Review 2 (pre-implementation): branch in the release PR head off the default branch (1a), exact-version floor (2a), `Last release: <tag> on <branch>` everywhere (3a).
- Review 3 (built code): config from the main checkout (1a over 1b, invoking checkout); digest in the head (2a over 2b, readable-only). Both mark for `ship-review`.

## Deferred findings

- **N1 — regressions cover by version, not ancestry.** A regression on `v0.5.3` covers `v0.6.0`, which never contained the backport, and would hold stable. Fix: coverage by ancestry (one Git read per release in the stable stream). Matters only once lines see real use.
- **Q5 — first adopter unknown.** Loopflow has no `release/*` branch; whichever repository cuts the first line settles whether Q3's drift and N1 bite.
- **N2 — both branches at the same last tag.** Cutting `release/v0.5` before `main` releases again means `patch` on each names the same version; F1 keeps the PRs apart and the first tag wins, ancestry refuses the other. Nobody patches both at one version.
- **N3** — `tag` / `bump` / `publish` take no `--branch` and need none (they act on a checkout or an existing tag).
- **Tasks whose PR targets a non-default branch** (review 3, F2 separate outcome). `lf land` lands on and retargets to the default branch, so a fix for `release/v0.5` is merged on GitHub. Would take the Task recording its base and `git::integration_base` reading it so sync, restart and land follow; `LandOptions.base_branch` would then come from that base. Separate Task if a maintenance line sees use.
- **`restart_landed_branch` gated on mode, not base** (review 3, N1). `ops/land.rs:69-72` now skips it for every already-integrated land, `lf pr` recovery included, though the reason is the base. Harmless as read; goes away with the item above. Mention in the PR.
