# Plan: Treat non-checkout folders at saved paths as `checkout_missing` in machine state and Remove

## Outcome & demo

One question — *is there a live main checkout at this saved path?* — gets one answer everywhere: launch (`location::require_checkout`), `machine.state` standing, and `portfolio.set` `remove`.

When a registered checkout is moved or deleted and something else occupies its saved path (empty or ordinary directory, regular file, incomplete `.git`, subdirectory of an enclosing repository, linked worktree, bare repository):
- `machine.state` reports `standing: "checkout_missing"`, scans `repo_root` to fill `found_at` and `" Found at …."`, stays reactive under `observe::Cache`, and spawns no `git`.
- `portfolio.set` `remove` forgets the registration (folder or manual mode, never creating `portfolio:`) and drops any explicit `portfolio.paths` entry, instead of refusing it as a live checkout or folding a linked worktree at that path onto another repository.
- Not evidence of absence: a saved path that cannot be resolved (symlink loop) or whose `.git` marker cannot be stat'ed keeps `standing: "current"` with `"Checkout unreadable at <path>."`, and `remove` returns the I/O error.
- Unreadable contents *inside* an existing `.git` follow launch: Git cannot read it, `require_checkout` already refuses it as `checkout_missing`, so standing and `remove` say missing too (see `## Deferred findings` d1).

**Headless acceptance check** (cargo filters are substrings; pass several after `--`):
```bash
env $(env | grep '^LF_' | cut -d= -f1 | sed 's/^/-u /') \
  cargo test -p loopflow-execution --lib -- \
  ops::machine_state::tests:: portfolio::tests:: repository::location::tests:: < /dev/null
```
The end-to-end test extends `portfolio::tests::reconnect_uses_the_reported_path_and_preserves_the_selected_identity` (already loops folder/manual): after moving `~/src/payments` to `~/src/payments-api`, recreate an empty directory at `~/src/payments` (and, in a second case, a linked worktree of another repository); assert `repository_registrations` reports `CheckoutMissing` with `found_at = ["…/payments-api"]` and no `git` spawn, then that `Relocate` succeeds; a sibling case asserts `Remove` succeeds in both modes.

## Noun inventory

| Noun | Disposition | Distinct behavior / notes |
| --- | --- | --- |
| `location::live_checkout` | **survives, widened** to `pub(crate) fn live_checkout(path: &Path) -> io::Result<Option<CanonicalRepo>>` | The only owner of "live main checkout at a saved path". Launch, standing and `remove` all call it. No `observed_checkout` / `observed_checkout_at` pair: canonicalization is an `observe` fact, so asking twice in one read costs nothing. |
| `git::has_git_env` | **not added** | Was only needed for a fast path. `live_checkout` passes Git's own layout reader a canonical path; with a `GIT_DIR` override every path answers alike, which no registration check can repair. |
| `git::locate` / `locate_on_disk` | **unchanged** | Its "unreadable metadata is Git's to interpret" contract has ~50 callers through `main_repo_root` / `git_common_dir` / `is_path_tracked`. `live_checkout` hands it an already-observed canonical path; `locate_on_disk` reads through `observe` already. |
| `ops/machine_state.rs::checkout_standing` | **survives** | Owns precedence only (`NotSelected` > `Temporary` > unreadable > live/missing); delegates the live test. |
| `portfolio::membership_path` | **survives in `Selection::remove`; leaves the `Remove` target** | Folding a path onto its repository's main checkout is right for live things being added, wrong for a saved path being forgotten. Every caller of `Remove` (Desktop row, server tests) sends the saved path itself. |
| `PortfolioCommand::Remove` | **survives** | One command, two effects chosen by `live_checkout`: live → drop explicit membership; missing → also forget the registration. Desktop already offers it by standing. |
| `RegistrationStanding`, `RepositoryRegistration`, `error_checkout_missing`, `missing_sentence` | **unchanged** | No wire, protocol, schema or Swift change. "Checkout missing at <path>." stays true for an occupied path: the folder is there, the checkout is not. |

No schema migrations or migration-only pieces.

## Source of truth & affected surfaces

1. **`rust/loopflow-execution/src/repository/location.rs::live_checkout`** (the whole predicate):
   ```rust
   pub(crate) fn live_checkout(path: &Path) -> io::Result<Option<CanonicalRepo>> {
       let Some(canonical) = observe::try_canonicalize(path)? else { return Ok(None) };
       // Every main checkout has a `.git` entry at its root. Failing to stat it proves nothing.
       if observe::try_file_type(&canonical.join(".git"))?.is_none() { return Ok(None) }
       // Git also discovers enclosing repositories and linked worktrees.
       Ok(crate::git::worktrees::main_repo_root(&canonical).ok()
           .filter(|root| *root == canonical)
           .map(CanonicalRepo::from_canonical_path))
   }
   ```
   - Launch callers (`registered_checkout`, `checkout_of`, `prepare_arrival`) keep today's "anything unproven is not launchable" with `.ok().flatten()` at the call site.
   - **Symlinks (settled, see `questions.md`):** comparing against the canonical path makes a symlink to a live main checkout `Current` and launchable; a dangling symlink or one to a non-checkout is missing.
   - Spawn budget: missing path, no `.git`, healthy main checkout, incomplete `.git`, submodule, separate-git-dir and linked worktree are all answered from disk by `locate_on_disk`. Only reftable, bare-repo worktrees, non-UTF-8 gitfiles, unreadable `.git` contents, or `GIT_*` overrides ask `git`.
2. **`ops/machine_state.rs::checkout_standing`:** the final `Ok(Some(_)) => Current` arm becomes `match location::live_checkout(raw)`: `Ok(Some(_))` → `(Current, "Checkout at {path}.")`, `Ok(None)` → `(CheckoutMissing, missing_sentence(path))`, `Err(_)` → `(Current, "Checkout unreadable at {path}.")`. Earlier arms (manual exclusion, temporary roots, unresolvable path) are untouched, so `repository_registrations` runs `find_moved_checkouts` for the newly missing rows with no other change.
3. **`portfolio.rs::change_at(Remove { path })`:**
   - `sent = directory.join(expand_home(path)?)`; `live = location::live_checkout(&sent)?`; `canonical = absolute(path, directory)?` (canonical when it resolves, else `sent`).
   - `explicit = list.remove(directory, |saved| saved == sent || saved == canonical)`.
   - `live.is_none()`: `store.remove_registration(sent)`, then `canonical` if different (a registration saved under a symlink spelling). Bail `"No checkout registered at … on this Machine."` only when neither that nor `explicit` matched.
   - `live.is_some()`: today's guard — bail `"Cannot remove … while it is shown through folder mode; switch to a manual list first."` when `!explicit`.
4. **Docs (edited):**
   - `docs/server.md` (`### Missing or removed checkout` and `### Repository usage and portfolio` — `remove` row, `checkout_missing` definition, symlink/unreadable boundary, and non-destructive `remove`).
   - `docs/troubleshooting.md` (`## Checkout missing or removed` — what makes a checkout missing when something else occupies the saved path, and that **Remove** never deletes files or folders there).
5. **Verified unchanged:** `work_route.rs::registered_directory` (addressed reads inside existing directories); `swift/LoopflowMac/Repositories/{RepositoriesStore,RepositoryCheckout}.swift` (already key Reconnect / Locate / Remove off `standing == .checkoutMissing` and send `report.value.path`).

## Boundaries & security

- **Cache invalidation:** the read depends on `Fact::CanonicalPath(path)` and `Fact::Metadata` of `path/.git`, `.git/HEAD`, `objects`, `refs`; swapping a checkout for an empty directory, deleting `.git`, or `git init` in place each change one of them.
- **Recovery:** `remove` on a missing registration only sets `removed_at`; ID and Work history stay, and Locate / `relocate` restores it. The occupying folder is never touched.
- **Security:** no auth, secrets, outbound data or wire surface changes; `lf security-review` is not needed.

## What goes

- `membership_path` on the incoming `Remove` target, and the path-exists test in `Remove` and `checkout_standing`.
- Bare-`fs::create_dir` stand-ins for a live checkout in `ops/machine_state.rs` tests (`forgotten_locator_takes_precedence_over_manual_membership_until_restored`, `missing_registrations_observe_only_unregistered_main_checkouts_without_git`, `registration_observes_manual_membership_and_symlink_changes`, `checkout_standing_needs_positive_evidence_to_hide_an_existing_path`): they get a minimal main checkout (`.git/{HEAD,objects,refs}`), and one asserts a bare directory stays `CheckoutMissing`.
- Not in this work: any edit under `rust/loopflow-execution/src/git/`, wire/DTO changes, protocol bump, Swift.

## Passes

**Pass 1 (single end-to-end pass):**
1. Widen `location::live_checkout` as above; adapt its three launch call sites.
2. Point `checkout_standing` and `change_at(Remove)` at it.
3. Tests — each breaks if the predicate splits again:
   - `repository::location`: table over empty dir, regular file, incomplete `.git`, subdir of an enclosing repo, linked worktree, symlink to live checkout (Some), symlink to non-checkout, missing path, symlink loop (`Err`).
   - `ops::machine_state`: the four fixture updates; `observe::Cache` refresh flips `Current` ↔ `CheckoutMissing` when `.git` is removed and restored; no `git` spawn for an empty directory.
   - `portfolio`: the extended reconnect test and the `Remove` case from the acceptance check (empty directory and another repository's linked worktree at the saved path; folder and manual; `portfolio:` not created).
   - `rust/loopflow/tests/machine_commands.rs::checkout_missing_refuses_before_launch_and_recovers_after_relocation`: recreate an empty directory at the moved path before `Remove`.
4. The two doc sentences.
5. Run the acceptance check, that one `machine_commands` test, `cargo fmt`, and `uv run python scripts/check_architecture.py`.

## Deferred findings

For `ship-review`; none blocks this outcome.

- **d1 — unreadable `.git` contents read as missing (challenged constraint).** The earlier draft made `git::locate` propagate non-`InvalidData` I/O errors so such a checkout reads `"Checkout unreadable"`. Passed over: it changes the error every `main_repo_root` / `git_common_dir` / `is_path_tracked` caller sees to serve a case with no observed instance, and launch already calls it `checkout_missing`. A real instance would be a Machine whose checkouts sit in a macOS privacy-protected folder (Documents, Desktop) the daemon may stat but not read — unverified. If one appears, fix launch and standing together. *Separate outcome, small.*
- **d2 — a live checkout is not checked for identity.** A different repository cloned at the saved path reads `Current`, and registration is path-keyed, so it inherits the old repository's ID. `found_at` already matches by Git locator; standing does not. *Separate outcome; touches registration, not just reads.*
- **d3 — `location::git_locator` keeps its own main-checkout test** (`canonicalize() == root`, `.git` dir or gitfile + `discover`). It could ask `live_checkout`. *Separate cleanup.*
- **d4 (note) — `main_repo_root`'s ask-Git branch calls `git_stdout` outside `observe`.** Reachable from `machine.state` only for the rare layouts listed in the spawn budget. Pre-existing for launch.
