# Plan: Treat non-checkout folders at saved paths as `checkout_missing` in machine state and Remove

## Outcome & demo

When a registered checkout is moved or deleted and an empty or non-checkout directory (or file, incomplete `.git`, enclosing-repo subdirectory, linked worktree, or bare repository) occupies its saved path:
- `machine.state` reports `standing: "checkout_missing"` (matching `location::require_checkout`), scans `repo_root` to populate `found_at` and `" Found at …."` in `sentence`, and stays reactive under `observe::Cache` without spawning `git`.
- `portfolio.set` with `action: "remove"` treats the saved path as missing — forgetting the registration in SQLite (in folder or manual mode, without creating `portfolio:` if absent) and dropping any explicit `portfolio.paths` entry — rather than rejecting it as a live checkout or redirecting a linked worktree at that path onto another repository.
- Unreadable existing paths (e.g., symlink loops or unreadable directory / `.git` metadata) remain conservative: `machine.state` keeps `standing: "current"` (`"Checkout unreadable at <path>."`) and `Remove` propagates the I/O error.

**Headless acceptance check:**
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib \
  'ops::machine_state::tests::|portfolio::tests::|repository::location::tests::|git::worktrees::tests::' < /dev/null
```
Specifically, an end-to-end test in `portfolio::tests` and `ops::machine_state::tests` moves a registered checkout from `~/src/payments` to `~/src/payments-api`, recreates an empty directory (and separately a linked worktree of another repo) at `~/src/payments`, asserts `repository_registrations` reports `CheckoutMissing` with `found_at = ["…/payments-api"]` and zero `git` spawns, and asserts both `Relocate` (Reconnect) and `Remove` (in folder and manual modes) succeed cleanly.

## Noun inventory

| Noun | Disposition | Distinct behavior / notes |
| --- | --- | --- |
| `location::live_checkout` | **reshaped** into `location::observed_checkout` / `observed_checkout_at` | Single canonical check for whether a saved path is the root of a live main Git checkout, returning `io::Result<Option<CanonicalRepo>>` through `observe::*` so reads, `require_checkout`, and `Remove` agree. |
| `git::has_git_env` | **extracted** from `git::locate` | Shared check for `GIT_DIR` / `GIT_COMMON_DIR` / `GIT_CEILING_DIRECTORIES` / `GIT_WORK_TREE` overrides so `observed_checkout_at` short-circuits missing `.git` without ancestor walks when no env override is active. |
| `ops/machine_state.rs::checkout_standing` | **survives** (reshaped) | Evaluates registration standing precedence (`NotSelected` > `Temporary` > `Current`/`CheckoutMissing`), delegating live-checkout verification to `location::observed_checkout_at`. |
| `portfolio::membership_path` on `Remove` | **deleted** from `Remove` (remains in `Selection::remove`) | `Remove` must resolve the target path directly rather than folding a linked worktree at a saved path onto another repo's main checkout. |
| `RegistrationStanding`, `RepositoryRegistration`, `PortfolioCommand`, `error_checkout_missing` | **survives** (unchanged) | Wire contract, protocol revision, SQLite schema, and Desktop/Mobile UI already handle `checkout_missing`, `found_at`, and `remove` with no changes. |

No schema migrations or migration-only pieces.

## Source of truth & affected surfaces

**Canonical check:** `rust/loopflow-execution/src/repository/location.rs::observed_checkout` (and `observed_checkout_at(&canonical)` when the caller already ran `observe::try_canonicalize`).

1. **Git layout inspection (`rust/loopflow-execution/src/git/mod.rs`):**
   - `locate` and `locate_on_disk` switch from bare `Path::canonicalize()` to `observe::try_canonicalize(...)` so every stat/symlink lookup registers dependencies in `observe::Cache`.
   - `locate` falls back to `Located::AskGit` only on `io::ErrorKind::InvalidData` (e.g., non-UTF-8 gitfile/commondir), propagating real I/O errors (`PermissionDenied`, `ELOOP`) as `Err` so callers distinguish unreadable paths from non-checkouts.
2. **`location::observed_checkout_at(canonical)` (`rust/loopflow-execution/src/repository/location.rs`):**
   - `!observe::try_is_dir(canonical)?` -> `Ok(None)`.
   - `!git::has_git_env() && observe::try_file_type(&canonical.join(".git"))?.is_none()` -> `Ok(None)` (fast path: 0 ancestor walks, 0 `git` spawns, observes `canonical/.git` for cache invalidation, and immediately surfaces `PermissionDenied`/`ELOOP` on `canonical` or `canonical/.git`).
   - Otherwise calls `git::worktrees::main_repo_root(canonical)`:
     - `Ok(root) if root == canonical` -> `Ok(Some(CanonicalRepo::from_canonical_path(root)))`
     - `Ok(_)` (enclosing repo, linked worktree of a main checkout, bare repo's worktree) -> `Ok(None)`
     - `Err(GitError::Io(err))` with `err.kind()` not in `{NotFound, NotADirectory}` -> `Err(err)`
     - `Err(_)` (`CommandFailed`, `NotFound`, `NotADirectory`) -> `Ok(None)`
   - `location::live_checkout(path)` collapses to `observed_checkout(Path::new(path)).ok().flatten()`.
   - **Symlinks (settled choice):** Comparing `root == canonical` (rather than `root == Path::new(path)`) aligns `require_checkout`, `checkout_standing`, `find_moved_checkouts`, and `Remove`. A symlink to a live main checkout is `Current` and launchable; a dangling symlink or symlink to a non-checkout/subdir/linked worktree is `CheckoutMissing` and removable. Passed over: rejecting symlinks in `checkout_standing` (would break existing symlink standing tests and hide a moved checkout behind a symlink since `registered` includes `canonical`).
3. **`ops/machine_state.rs::checkout_standing`:**
   - Keeps existing precedence: `EarlierId` > `removed_at` (`NotSelected`) > `manual` exclusion (`NotSelected`) > missing `temp_roots` (`Temporary`) > missing (`CheckoutMissing`) > unreadable canonicalize (`Current`, `"Checkout unreadable at {path}."`) > existing `temp_roots` (`Temporary`) > `location::observed_checkout_at(&canonical)`:
     - `Ok(Some(_))` -> `(Current, "Checkout at {path}.")`
     - `Ok(None)` -> `(CheckoutMissing, location::missing_sentence(path))`
     - `Err(_)` -> `(Current, "Checkout unreadable at {path}.")`
   - When `CheckoutMissing` is reported for an occupied non-checkout path, `repository_registrations` runs `find_moved_checkouts` as usual, surfacing `found_at` and `" Found at …."`.
4. **`portfolio.rs::change_at(..., Remove { path })`:**
   - Resolves `raw = directory.join(expand_home(path)?)`, runs `live = location::observed_checkout(&raw)?` (propagating unreadable I/O errors), and computes `target` (`canonical` if `raw` exists, else `raw`).
   - Drops explicit membership matching `raw` or `target`.
   - When `live.is_none()`: calls `store.remove_registration(target)` (falling back to `raw` if `target != raw` for a historical symlink registration). Bails `"No checkout registered at … on this Machine."` only if neither `remove_registration` nor `explicit` matched. Never creates `portfolio:` in `config.yaml` when absent.
   - When `live.is_some()`: keeps existing guard (drops explicit membership; bails `"Cannot remove … while it is shown through folder mode; switch to a manual list first."` if `!explicit`).
5. **Other consumers verified unchanged:**
   - `location::registered_checkout`, `require_checkout`, `task_checkout`, `checkout_of`, `prepare_arrival`, `ops/session/primary.rs::replacement_directory` all flow through `location::live_checkout`.
   - `work_route.rs::registered_directory` intentionally allows addressed reads inside existing directories; left unchanged.
   - `swift/LoopflowMac/Repositories/{RepositoriesStore,RepositoryCheckout}.swift` already consume `standing == .checkoutMissing`, suppress duplicate `checkoutErrors` for `missingPaths`, exclude `foundAt` from `untracked`, and invoke `portfolio.set` `relocate` / `remove`. No Swift changes needed.

## Boundaries & security

- **Latency & subprocess budget:** For healthy main checkouts, missing paths, empty/non-checkout directories, regular files, incomplete `.git/` dirs, bare repos, submodules, separate-git-dir checkouts, and normal linked worktrees, `observed_checkout_at` runs 0 `git` subprocesses (bounded to O(1) `observe` stat/read calls per registration). Only `reftable`, bare-repo primary worktrees, non-UTF-8 gitfiles, or `GIT_*` env overrides invoke `observe::git`.
- **Cache invalidation:** Replacing a live checkout with an empty dir, deleting `.git`, or restoring `.git` / running `git init` in an empty dir invalidates `Fact::CanonicalPath` / `Fact::Metadata(path/.git)` / `Fact::Metadata(path/.git/HEAD)` in `observe::Cache`.
- **Recovery & conservative failure:** Unreadable directories or `.git` metadata stay `Current` (`"Checkout unreadable at …"`) in `machine.state` and return an error in `Remove`, never hiding real Work or silently forgetting an unreadable checkout.
- **Security:** No auth, secrets, outbound data, or untrusted wire surface changes; `lf security-review` is not needed.

## What goes

- Removed from `portfolio.rs::Remove`: `membership_path` resolution on the incoming `Remove` target (replaced by direct `raw`/`observed_checkout` resolution).
- Updated test fixtures in `rust/loopflow-execution/src/ops/machine_state.rs`: existing unit tests that used bare `fs::create_dir` to stand in for a live checkout (`forgotten_locator_takes_precedence_over_manual_membership_until_restored`, `missing_registrations_observe_only_unregistered_main_checkouts_without_git`, `registration_observes_manual_membership_and_symlink_changes`, `checkout_standing_needs_positive_evidence_to_hide_an_existing_path`) switch to a minimal main Git checkout helper (`.git/{HEAD,objects,refs}`) for live-checkout assertions, and explicitly assert non-checkout folders stay `CheckoutMissing`.
- Exclusions: no wire/DTO changes, no protocol version bump, no Swift edits, no doc rewrites (existing docs already frame `remove` and `checkout_missing` around live vs missing checkouts).

## Passes

**Pass 1 (single end-to-end pass):**
1. Update `rust/loopflow-execution/src/git/mod.rs` (`has_git_env`, observed canonicalization in `locate`/`locate_on_disk`, propagate non-`InvalidData` I/O errors in `locate`).
2. Add `observed_checkout` / `observed_checkout_at` in `rust/loopflow-execution/src/repository/location.rs` and collapse `live_checkout` onto it.
3. Wire `ops/machine_state.rs::checkout_standing` and `portfolio.rs::change_at(Remove)` to `location::observed_checkout*`.
4. Update the four bare-directory unit tests in `ops/machine_state.rs` and add coverage across `ops/machine_state.rs`, `portfolio.rs`, `repository/location.rs`, and `rust/loopflow/tests/machine_commands.rs` (empty dir, regular file, incomplete `.git`, subdir of enclosing repo, linked worktree at saved path, symlink to live vs non-checkout, unreadable `.git`, `observe::Cache` refresh, `found_at` + Reconnect + Remove in folder and manual modes).
5. Run the focused Rust suites (`ops::machine_state`, `portfolio`, `repository::location`, `git::worktrees`, and `machine_commands::checkout_missing_refuses_before_launch_and_recovers_after_relocation`) plus `cargo fmt` and `scripts/check_architecture.py`.
