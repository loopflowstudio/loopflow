# LOO-1237: A sandboxed install stays in its sandbox; no build goes behind the store

Passes 1-3 are built. The concept review at `37ce6bee2e`
(`scratch/concept-review.html`, reviewing `f9f5bed481`) found every review
target met and the concepts aligned inside the repository. Three decisions
remain for ship-review (Q3, Q8 and runtime `HOME` in `scratch/questions.md`),
along with steps outside the repository. The biggest remaining gap is outside this diff:
`curl loopflow.studio/install.sh` serves stable's script, so the title's
promise holds for the public command only after the follow-up Task and a
release (see Steps left outside).

The release-stream walkthrough uses `lf install --stable` on a Machine whose
installed build is newer than stable. It prints both versions, keeps the
installed build and records `stream: stable`. A subsequent `lf install`
follows that stream without writing the setting again. Both commands ran in
the Ubuntu QA container. Stable and preview use the invoking CLI's bundled
installer and the selected release's verified assets. The bundled and checkout
scripts run the downloaded candidate's read-only preflight before requesting
the DMG or invoking recovery or promotion. The hosted URL still serves the
stable release's script and needs a separate rollout.

**Brief collision, surfaced for ship-review (Q3).** Task item 1 reads
"`--cli-only` … must keep install.sh and `lf install promote` away from
/Applications/Loopflow.app". Pass 3 keeps LOO-723's pairing on the main
Machine (concept review question 1, option a), explains it in the docs and
prints it before the bundle download. Strict `--cli-only` remains a
ship-review decision.

## Root cause (confirmed 2026-12-03)

1. **Five locators, no install target.** `release/install.sh` takes its target
   from `$HOME` (`STREAM_CONFIG="$HOME/.lf/config.yaml"`, line 68, ignores
   `LF_HOME`) and from a literal `/Applications` (lines 267-272); the binary
   takes its own from the passwd entry (`installation::account_home()`,
   `getpwuid_r`), used by `installation::root()`, `install.rs:lf_bin_dir()`, the
   store path, the promotion lock and `refresh_after_promotion()` (which strips
   `LF_*` and restarts the real server). `LF_INSTALL_DIR` and
   `LF_APPLICATIONS_DIR` are two more. The 14:39 run: the script believed
   `$HOME`, `v0.16.0` believed the passwd entry, the app path believed neither.
2. **`--cli-only` was overridden** by line 272: an existing
   `/Applications/Loopflow.app` keeps the app in the update (LOO-723's rule), so
   the DMG downloaded and `--app-target /Applications/Loopflow.app` reached the
   candidate. `~/.local/bin/lf` symlinks into the bundle, so the CLI switched too.
3. **Why preview passed and stable refused.** stable = `v0.15.1` (2026-10-30),
   preview = `v0.16.0` (2026-11-15). `v0.15.1` predates #1830 and still read
   `reader_floor`, so it refused (`needs an lf that knows task_session_promotion`).
   #1830 deleted the reader floor and folded "behind" into
   `Compatibility::Current`, so `v0.16.0` called itself `Current { frontier:
   "work_memories" }` while printing `latest_known_migration:
   "account_capacity_revision"` in the same `preflight --json`. The candidate
   judges itself, and an old build can't know what newer builds learned.
4. **No downgrade check anywhere.** Nothing compares candidate to installed build.
5. **Shipped binaries can't be patched.** Any path that executes an old
   release's `install promote`/`recover-switch` in a sandbox reaches the real
   account, so the protection has to sit in the front door, before the candidate runs.

## Outcome

- **Private Home** — `LF_HOME` names a directory other than the account's
  `~/.lf`, or `$HOME` is not the account's home: `install.sh` verifies the
  archive, puts `lf` at `$install_dir/lf`, records an explicitly chosen stream in that home's
  `config.yaml` (`${LF_HOME:-$HOME/.lf}`), prints `Run it with
  LF_HOME=<home>/.lf`, and stops. No DMG, no `recover-switch`, no `promote`, no
  `schedule`; the candidate is copied, never executed for promotion. Same for
  `lf install` and `lf install promote` in Rust. `/Applications/Loopflow.app`,
  `~/.local/bin/lf`, `~/.lf`, `~/.lf-machine/install`, launchd/cron and the
  running server are untouched.
- **Main Machine**: today's path, plus: a build behind the store is refused on
  every path; an older build at the same store frontier installs with a line
  naming both builds; a release stream behind the installed build keeps the
  installed build and says so.
- **`--cli-only` / `LF_INSTALL_CLI_ONLY=1`** skips first-time Desktop setup;
  an installed app updates with the CLI and the installer says so (Q3 taken:
  a, for ship-review).

## Design

### One install target per front door

- `install.sh`: before any download, resolve the private CLI directory once. `account_home` via `id -un` and a validated
  `eval "acct=~$user"` (username allowlist `[A-Za-z0-9._-]`); empty when `id`
  or the passwd entry is missing, so Docker's `HOME=/root` stays main. The install is private
  when `LF_HOME` is non-empty and differs from `$acct/.lf`, or `$HOME` differs
  from `$acct`. Compare after `cd -P` normalization (no `readlink -f`). Handle
  `env -i` with `${HOME:-}`. No `LF_INSTALL_DIR` heuristic: it says where the
  entry goes, not which Machine.
- Rust: the `lf install` command group decides once, where its subcommand is
  dispatched: "`$HOME` is not the account's home" becomes `LF_HOME=$HOME/.lf`
  for this process, then `store::custom_home_selected()`. In a private Home the
  whole group means "the CLI as a file": `install` fetches it, `promote` places
  it, `recover-switch`, `schedule` and `adopt` do nothing, and
  nothing in the group resolves `installation::root()`. A subcommand added
  later is private by default. (Concept review, mismatch 2: every old script
  calls `recover-switch` first, and today it reads the account's root.)
  Dispatch reaches `published.rs:schedule()` only for the main Machine.
  `published::install` reads and writes the stream under `lf_home_dir()`.
- Private dispatch places the CLI at `--cli-target` atomically and honors
  `--preview`. It skips the app and its installation lifecycle. Private
  `published::install` verifies the release CLI tarball and copies it into
  `directory/lf`. A dev install copies the CLI artifact from the green
  main run. `preflight` still observes the main store. Explicit
  `install server` still supports private server bootstrap.

### One store rule

- `pending_install_migrations` rejects a ledger extending beyond the build's
  catalogue and returns the pending slice for an exact or earlier store.
  Preflight checks schema and ledger in one read transaction. Ordinary store
  opens still tolerate additive upgrades for live holders and Graphs.
- For candidates already shipped, `install.sh` (main path, before
  `recover-switch` and the DMG) runs `"$src" install preflight --json` and
  refuses failed preflights, `behind`, or a `current` frontier different from
  `candidate.latest_known_migration`. v0.15.1's `exact` is an exact match, and
  its `behind` names the newer frontier as `applied_frontier`. An absent store
  reports `ahead_pending` and passes.
- `lf install` on a release stream keeps the installed build when the tag is
  **not newer** than it, before any artifact download. The main Machine uses
  its installed CLI, falling back to the target entry. Private installs use
  their target entry, so an empty Home can install its first build.
  `build.rs` stamps the tagged release with the bare version and development
  builds with `<version>+<rev>`:
  - tag version below this build's: keep;
  - same version and this build carries `+rev`: keep;
  - same version, this build is the release: today's `is_current` repair path;
  - tag version above: select the release for installation. The selected
    candidate still has to pass the store check.
  Prints `<stream> <tag> is not newer than the installed <version>; keeping it`.
  The version rule selects the release before any download. Stable and preview
  use the current CLI's bundled `install.sh`, which checks even older
  candidates against the store. The same comparison applies before a local
  release repair, promotion of a green main build, and recovery after a
  receipt starts advancing the store. Recovery can still clear an unstarted
  switch through its coordinator.
- A replaced build is named, not ordered: `install.sh` prints
  `replacing <installed> with <candidate>` whenever the two `--version` labels
  differ. `report_downgrade`'s semver awk goes. No `--allow-downgrade`, no
  `source_committed_at`.
- `lf install` records `stream:` only after the install or the keep succeeds.

## Choices made for review

- **Q1 — `HOME` alone makes an install private (taken: a).** Task item 1 asks
  for it. It bends `docs/dev/environment.md` ("`LF_HOME` … the only Machine
  selector") at the installer's front door only, by translating `HOME` into
  that selector rather than adding a second one. Passed over (b): only
  `LF_HOME` counts, leaving the 14:39 command protected by the store rule alone.
- **Q2 — older build at the same store frontier installs and says so (taken:
  a).** Task item 3 says a downgrade "should not happen silently"; printing
  both builds meets that. Passed over (b) `--allow-downgrade`: a flag on
  `install.sh` ships with every release and `lf install` runs the target
  release's copy, so it becomes a cross-version protocol (adding later is
  easy, removing is not); commit time can't order branch builds; a launchd job
  can't pass a flag.
- **Q3 — `--cli-only` on the main Machine with Loopflow.app installed (taken:
  a, keep LOO-723's pairing and print it; for ship-review).** Collides with
  Task item 1's wording (see the top). Sandboxes are private without the flag.
  Option (b), a persistent CLI-only install, remains a ship-review decision.
- **Q5 — a dev build running `lf install --preview` while preview is the
  release it was cut after (taken: a, keep the dev build).** Records the
  stream, prints one line, moves when preview passes it. Passed over (b):
  install the release and go back some commits; that is the path that needed a
  third candidate checker.
- **Q4 — `LF_HOME` set alone.** Default the CLI destination to `$LF_HOME/bin`
  with the account's usual `HOME`, and to `$HOME/.local/bin` with an alternate
  `HOME`. Print the selected Home verbatim in `Run it with LF_HOME=…`.

## Passes

Pass 1 — `afd75b201` isolated shell installs, gated legacy main promotions and
replayed the incident with a clean environment and real macOS account lookup.
`test_shell_installer.py`: 35 passed (concept review). Docker release smoke
goes to CI because the local daemon is unavailable.

Pass 2 — `ab0e642ed` isolated Rust installs, required the candidate to know the store frontier, kept newer installed builds, and finished the shell regressions.

The focused Rust run passed 13 checks with a migration order verified against
all 50 merged slugs in the shallow checkout's base. The shell installer suite
passed 37 rows, including the inherited main `LF_HOME` and replacement notices.

Pass 3 — `44285b9d55` removed legacy rollback (security finding 3), documented Desktop
pairing and added its installer notice (finding 4, Q3), moved the sandbox
example to the checkout script and used “private Home” in the schedule notice.

The CLI built, all 38 shell rows and 47 focused Rust checks passed, and the
built CLI rejected `install rollback` and skipped scheduling in a private
Home. The broader Rust run hit five macOS app-process and bundle-cleanup
failures. The process scan reported a stopped `lf` (PID 20480, started
December 1) without a resolvable executable path. Cleanup retains bundles
when process ownership is unknown. Verify those checks on a clean CI host.

Realign after pass 3 (docs only): `docs/getting-started.md` lost the
checkout-only "Try a release in isolation" bullet and the store-frontier half
of "No silent downgrades"; `release/README.md` links to the private-Home rule in
`docs/dev/machines.md` (One main Machine) instead of restating it, and the
default `bin` directories moved there. `environment.md` keeps one row per
variable.

Publish review closed the old release handoff and recovery paths. The running
CLI bundles the checkout installer for stable and preview, and verifies the
frontier before a local release repair or recovery delegation. The recovery
fixture covers an exact frontier, a false `Current` result and an unstarted
receipt returning control to its coordinator. All 39 shell tests, 22 published
install tests and the recovery fixture passed. The broader interrupted-switch
fixture still retains the old bundle on this Mac, where a stopped `lf` has
no resolvable executable path. Check bundle cleanup on CI.

## Steps left outside the repository (PR body, post-merge)

- Merge this before the next release is cut: a tag cut from main without the
  fix would sit above the installed dev build, so the stream keep would not
  hold it back.
- Cut a release from main once this lands, so preview serves a candidate with
  private install dispatch and the store compatibility check.
- Keep v0.16.0 from becoming stable: a `regressed-in:v0.16.0` issue holds
  stable below it (`release/README.md`).
- File a separate Task for `website/main.py` to serve `/install.sh` from the
  newest release, with a check that its script installs the stable candidate.
  Restore a curl sandbox example once the public URL serves the fixed script.

## Review targets

Checks for ship-review:

1. (Met, keep green) `uv run pytest python/tests/test_shell_installer.py`
   shows the sandboxed commands place only `$d/bin/lf` and
   `$d/home/.lf/config.yaml`, never request `Loopflow.dmg`, never execute the
   candidate; plus a row where `--cli-only` with an existing app prints the
   pairing line.
2. (Met) Private decided once in `install::run`; no `installation::root()` on
   the private path; the private `schedule` message says "private Home".
3. (Met) Unknown applied tail → `Incompatible`; the shell fence refuses a
   `current` candidate whose `frontier != latest_known_migration`.
4. (Met) `lf install rollback` is gone: `lf install rollback` is an unknown
   subcommand, no `rollback`/`rollback_from_store`/`activate_rollback` in the
   tree, `machines.md` no longer names it; `cargo build -p loopflow` and the
   focused install tests pass.
5. (Met) Current docs say `--cli-only` skips first-time Desktop setup and
   use the checkout script in the private-Home example.
6. (Met) Every security-review finding has a recorded answer in this plan (fixed,
   deleted or deferred with its reachability argument).
7. Docker smoke (`HOME=/root`) takes the main path (CI).

## Deferred findings

- **Retained published fallback.** The prior artifact set is retained as bytes.
  Removing legacy rollback removes its activation path. A stricter check at
  retention would block some repairs, including the incident's own state.
- **Strict `--cli-only` with a recorded Machine setting** (Q3 option b), if
  ship-review chooses it. Scheduled updates currently select the existing
  app, and already-shipped installers also select it.

- **`Behind` variant instead of reusing `Incompatible`** (concept review: drop).
  Truer name, but a new variant breaks older readers of the preview JSON and
  nothing a person sees differs beyond the reason text.
- **Runtime `lf` honoring `HOME`** (concept review Q3; taken: a, installer
  only) so a sandboxed binary run with only `HOME` set doesn't forward to the
  installed CLI and write the real plan. Reverses the stated `LF_HOME`-only
  principle; the private branch prints the `LF_HOME` to use instead.
- **`LF_INSTALL_DIR=/tmp/x` alone in the real home** is the main Machine with a
  moved entry; the store rule bounds the damage. No heuristic.
- **Two default private `bin` directories** (`$HOME/.local/bin` vs
  `$LF_HOME/bin`): review says leave; each is where that variable's user looks.
- **Store exists, no `lf` installed**: only the candidate's own check and the
  script's two-field check run. Acceptable.

## Done when

- The three replayed commands in review target 1 leave the real app, `~/.local/bin/lf`, `~/.lf`, `~/.lf-machine/install`, launchd/cron and the server untouched.
- `lf install promote` / `lf install` with an isolated `HOME` or `LF_HOME` place only the CLI in the given directory.
- A build behind the store is refused on every path, including a downloaded `v0.16.0`.
- A downgrade never happens silently: same-frontier older builds print both builds; behind-store builds are refused.
- Tests cover the isolated `install.sh` run with the real app target untouched, the real-binary private `promote`, and store-behind refusal; `lf security-review` passes.
