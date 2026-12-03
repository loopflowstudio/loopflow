# Plan: Support patch releases from maintenance branches (`LOO-1220`)

## Outcome

A repository whose `main` has moved to `v0.6.0` can ship `v0.5.3` from `release/v0.5` with `lf repo release`:

- `lf repo release check|notes|status --branch release/v0.5` read the last tag reachable from `origin/release/v0.5` (`v0.5.2`) and only that line's commits and PRs.
- `lf repo release run patch --branch release/v0.5` bumps `0.5.2 → 0.5.3`, runs `verify`/`prepare` in the line's checkout with `LF_RELEASE_BRANCH=release/v0.5`, lands the release PR against `release/v0.5`, builds the merged commit as a candidate, pushes `v0.5.3` only after it verifies, and publishes with `--latest=false` like every release. `Latest` stays on `v0.6.0`.
- `run minor|major --branch release/v0.5` is refused before touching Git or GitHub; an explicit `X.Y.Z` goes through.
- Re-running after an interruption resumes that line's PR, candidate or tag under the existing observe → classify → converge-or-refuse contract.

The release line is named only by `--branch` (long-only; `-b` is `--batch`). Omitted means the default branch.

## Implementation finding

Pass 1 stopped at PR re-entry. The planned ancestry check protects the tag
and candidate build, but cannot protect an open PR's base. Release PR heads
are named by author, target and version. `find_release_pr` searches by that
head alone, and `release_version` calls `arm_resumed_release` on an open match
before it has a merge commit to check. Exact-head auto-merge checks the PR
head, so it can merge the correct head into the wrong branch.

A local bare-origin probe used the demo's divergent branches.
`origin/release/v0.5` selected `v0.5.2` and `origin/main` selected `v0.6.0`.
An interrupted exact `0.5.3` release against `main` and the maintenance
`patch` both selected `jack/release-default-v0-5-3`. Simulating GitHub's
merge of the open PR advanced `origin/main`. Only then did
`git merge-base --is-ancestor <merged-commit> origin/release/v0.5` refuse.

Revisit the single ancestry invariant before building the run path. Use the
observed PR base to decide whether an open release PR belongs to the line
before arming or rebuilding it. Keep commit ancestry for merged PRs,
candidates and tags. Also account for interruption after pushing the PR
head but before creating the PR. `create_named_worktree` prefers an existing
remote head over the supplied start commit, so a base-filtered PR query
alone would leave that head eligible for reuse.

Keep the original demo. Add a re-entry case with an open PR for the same
target and version against another branch. The run must refuse before
arming, retargeting or pushing the PR, and both branch tips must stay put.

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
4. A second `run patch --branch release/v0.5` returns `NoChanges` with `latest_tag: "v0.5.3"`; `check` on `main` still reports `v0.6.0`.

```bash
cargo test -p loopflow --test release_tests maintenance_branch
cargo test -p loopflow --test integration documented_commands
cargo test -p loopflow-definitions
```

## Model

- **`ReleaseLine { branch, is_default }`** in `ops/release.rs`, built once per command from `--branch` (strip `origin/` / `refs/heads/`, validate with `git check-ref-format --branch`, fetch `+refs/heads/<b>:refs/remotes/origin/<b>`). Not `ReleaseBranch`: that word already means the release PR's head branch (`release_branch_name`, `fetch_release_branch`).
- **Last tag on a line**: the newest `<tag_prefix>v*` reachable from `origin/<branch>` (`git tag -l … --merged origin/<branch> --sort=-version:refname`) after the existing forced tag fetch. One definition, used by `check`, `run`, `notes` and `status` — bare `status` included. `latest_tag_optional` (`ops/release.rs:3315`) takes the line.
- **`!is_default`** changes exactly one thing: `minor`/`major` keywords are refused. Nothing else branches on it.
- **One invariant** replaces three guards: the commit about to be tagged or resumed is an ancestor of `origin/<branch>`. Checked where the commit is chosen — end of `release_version` (`:876`) and in `resume_existing_release` (`:1110`). Covers a PR merged into another base, a tag from another line, and a candidate built off the line. No `baseRefName` on `GhReleasePr`.
- **Hooks**: `LF_RELEASE_BRANCH` env var on `verify`, `prepare` and publisher commands. No `{branch}` placeholder (Git allows `;` and `$(` in branch names), no `LF_RELEASE_DEFAULT_BRANCH`.
- **`stable` unchanged.** `stable_advance` already orders by version (`candidate.version > current`), so `v0.5.3` cannot pull `Latest` back from `v0.6.0`; `advance_stable` runs after a line release as after any run, and `check`'s regression-readability requirement (`:459`) applies on every line.
- **Lock**: `ReleaseLock` stays per target (publisher fd inheritance verifies `release-<sha256(target)>.lock`).
- **Land**: `LandOptions.base_branch: Option<String>` (`ops/land.rs:187-217` use it over `get_default_branch`); release sets it from the line, every other caller passes `None`.
- **Manifests**: auto-detection moves from `build_release_target` into `bump_manifest_versions`, so it reads the tree being released.
- **Commands from main's config** (review Q3, option 3a): `verify`/`prepare`/publisher come from the checkout `lf` runs in, executed in the line's files. A script renamed on `main` after the line was cut fails with "not found"; the fix is a backport or a conditional in the hook.

## Changes

- `ops/release.rs`: `ReleaseLine`; `branch: Option<&str>` on `release_run`, `release_check`, `release_notes`, `preview_release_notes`, `release_status`; `branch: String` on `ReleaseChangeSet`, `ReleaseReceipt`, `ReleaseRunOutcome::NoChanges`, `ReleaseStatusResult`, `ReleaseNotesContext`; every `get_default_branch` / `origin/{default}` site (`:495`, `:883`, `:1829`, `:3348`, `:3474`) reads the line; keyword refusal; ancestry invariant; `LF_RELEASE_BRANCH`.
- `ops/land.rs`: `LandOptions.base_branch`.
- `engine/repo.rs` callers pass `None` for the branch (server write unchanged).
- CLI (`lf/mod.rs`, `lf/commands/ops/mod.rs`): `--branch` on `ReleaseCommand::{Run, Check, Notes, Status}`; `Branch:` line in status and receipts; fix the `Publish::finalize` doc comment ("and mark it latest" — it passes `--latest=false`).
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

1. **Line-scoped release end to end** — `ReleaseLine`, `LandOptions.base_branch`, manifest move, keyword refusal, ancestry invariant, `LF_RELEASE_BRANCH`, `--branch` on the four commands, fixture moves, the `maintenance_branch` test. Delivers the demo; teaches whether line-scoped tag discovery breaks any other release fixture.
2. **Docs, skill, security review** — `release-run` skill, `docs/ops.md`, `docs/dev/environment.md`; `lf security-review` over branch input reaching Git, `gh` and hook env.

## Review targets

The next concept review passes when:

- `--branch` is the only way to name a line; no config key, no `explicit` field, no wire field exists.
- Every release command, including bare `status`, reads the last tag as "newest reachable from `origin/<branch>`".
- `!is_default` gates only the `minor`/`major` refusal; `advance_stable` and `check`'s regression read run unchanged.
- One ancestry check (in `release_version` and `resume_existing_release`) stands for the cross-line refusals; `GhReleasePr` has no `baseRefName`.
- Hooks get `LF_RELEASE_BRANCH` and nothing else new.
- The type is not named `ReleaseBranch`.
- `cargo test -p loopflow --test release_tests maintenance_branch` exercises the four acceptance points through the CLI.

## Review decisions (headless; recommended options taken, reversible)

From `scratch/concept-review.html` (pre-implementation, reviewed the plan):

- F1/Q1: config `branch:` key dropped — `branch: develop` would read as a permanent home yet be treated as maintenance. Alternative 1b (keep the key) passed over; the Task's "or configured release line" is met by the flag.
- F2/Q2: no `advance_stable` skip — it is redundant with version ordering, and its `check` exemption goes with it. Alternative 2b (stable only from the default line) needs stable to learn about lines.
- F3: one tag-discovery definition; status fixtures move instead of keeping "newest anywhere".
- F4: env var only; `{branch}` placeholder and its allowlist gone.
- F5/F6: three guards → one ancestry invariant.
- F7/Q4: wire and Swift work cut.
- F8: Clap flags fold into Pass 1 so it carries the demo.
- Q3: commands from the running checkout (3a); 3b (line's own `.lf/config.yaml`) waits for a repository that needs it.

## Deferred findings

- **N1 — regressions cover by version, not ancestry.** A regression on `v0.5.3` covers `v0.6.0`, which never contained the backport, and would hold stable. Fix: coverage by ancestry (one Git read per release in the stable stream). Matters only once lines see real use.
- **Q5 — first adopter unknown.** Loopflow has no `release/*` branch; whichever repository cuts the first line settles whether Q3's drift and N1 bite.
