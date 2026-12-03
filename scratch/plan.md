# LOO-1237: A sandboxed install stays in its sandbox; no build goes behind the store

The shell pass is built (`afd75b201`). Pass 2 builds the Rust side: one
private/main decision for the whole `lf install` group, a store check owned by
the candidate, and a stream that never moves a Machine backward by version.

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
  archive, puts `lf` at `$install_dir/lf`, writes `stream:` into that home's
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
- **`--cli-only` / `LF_INSTALL_CLI_ONLY=1`** never downloads or replaces
  `Loopflow.app` (Q3, pending ruling).

## Design

### One install target per front door

- `install.sh`: early in `main()`, after argument parsing and before any
  download, decide `private` once. `account_home` via `id -un` and a validated
  `eval "acct=~$user"` (username allowlist `[A-Za-z0-9._-]`); empty when `id`
  or the passwd entry is missing, so Docker's `HOME=/root` stays main. `private`
  when `LF_HOME` is non-empty and differs from `$acct/.lf`, or `$HOME` differs
  from `$acct`. Compare after `cd -P` normalization (no `readlink -f`). Handle
  `env -i` with `${HOME:-}`. No `LF_INSTALL_DIR` heuristic: it says where the
  entry goes, not which Machine.
- Rust: the `lf install` command group decides once, where its subcommand is
  dispatched: "`$HOME` is not the account's home" becomes `LF_HOME=$HOME/.lf`
  for this process, then `store::custom_home_selected()`. In a private Home the
  whole group means "the CLI as a file": `install` fetches it, `promote` places
  it, `recover-switch`, `schedule`, `adopt` and `rollback` do nothing, and
  nothing in the group resolves `installation::root()`. A subcommand added
  later is private by default. (Concept review, mismatch 2: every old script
  calls `recover-switch` first, and today it reads the account's root.)
  `published.rs:schedule()` drops its inline "disposable home" copy and asks
  `custom_home_selected()`. `published::install` reads and writes the stream
  under `lf_home_dir()`, not `account_home()/.lf`.
- `install::promote` gets one early return for a private Home: place the CLI at
  `--cli-target` atomically, ignore app arguments, touch no lock, receipt, bin
  store, server, link receiver or skill sync. It refuses nothing.
  `published::install` in a private Home downloads and verifies the CLI tarball
  straight into `directory/lf` and never runs a release's `install.sh`.
  `preflight` is unchanged.

### One store rule

- `loopflow_storage::migration_runner::unknown_applied_tail(conn)` lists
  applied migrations outside `MIGRATIONS`. `install.rs:classify_compatibility`
  returns `Incompatible { reason }` when it is non-empty, so `Current` means
  "at the frontier" again. Ordinary `open_sqlite` stays tolerant so live
  holders and Graphs survive additive upgrades.
- For candidates already shipped, `install.sh` (main path, before
  `recover-switch` and the DMG) runs `"$src" install preflight --json` and
  refuses when it fails, or when `compatibility.kind` is `current` and
  `frontier` differs from `candidate.latest_known_migration`. Two field reads
  in POSIX `awk`; no semver, no JSON parser. An absent store reports
  `ahead_pending` and passes.
- `lf install` on a release stream keeps the installed build when the tag is
  **not newer** than it, before any download (`build.rs:129-134` stamps release
  builds with the bare version and everything else `<version>+<rev>`, and the
  commit that sets a version is the tagged one, so a `+rev` build at the same
  version is past the release):
  - tag version below this build's: keep;
  - same version and this build carries `+rev`: keep;
  - same version, this build is the release: today's `is_current` repair path;
  - tag version above: install; that release postdates this fix and checks
    itself inside the promotion lock, which also covers recovery moving the
    store between inspection and switch.
  Prints `<stream> <tag> is not newer than the installed <version>; keeping it`.
  No candidate inspection in `published.rs`. Each rule has one owner: "never
  behind the store" is the candidate's `classify_compatibility`; "a stream
  never moves a Machine backward" is `lf install`, by version; the awk in
  `install.sh` is a fence for people running v0.16.0's script by hand.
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
- **Q3 — `--cli-only` on the main Machine with Loopflow.app installed (kept:
  the Task's text, strict).** Task item 1: "`--cli-only`, LF_INSTALL_DIR and
  an isolated HOME/LF_HOME must keep install.sh and `lf install promote` away
  from /Applications/Loopflow.app". This reverses LOO-723 (an installed app
  stays part of the install). **The concept review recommends keeping LOO-723**:
  the private-Home branch already protects sandboxes, and strict `--cli-only`
  on the main Machine moves CLI + server to a build while Desktop and its
  bundled `lf` stay on the old one — a small version of this incident,
  reachable with a documented flag. Two stated directions collide; it is built
  last and alone (pass 3) so a ruling flips one pass.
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

### Pass 2 — Rust front door, store rule, shell follow-ups

Delivers the Rust half of review targets 2-4; teaches whether the group-level
private decision fits `install.rs`'s dispatch without a second predicate.

- `unknown_applied_tail` (storage) + re-export in
  `loopflow-execution/src/store/migrations.rs`; `classify_compatibility`
  refuses a non-empty tail. Replace #1830's
  `an_older_candidate_selects_a_store_a_newer_build_migrated` with a test that
  promotion refuses a store ahead of the candidate;
  `opening_frontier_tests.rs` and doctor tests keep passing.
- Group-level private decision at `lf install` dispatch (`HOME` → `LF_HOME`,
  then `custom_home_selected()`); `promote` places the CLI only;
  `recover-switch`/`schedule`/`adopt`/`rollback` no-op; `published::install`
  private path downloads and verifies the CLI tarball into `directory/lf`, no
  `install.sh`; `schedule()` loses its inline "disposable home" copy; stream
  config under `lf_home_dir()`.
- "Not newer than" stream keep before download; `record_stream` after success.
- Shell: `report_downgrade` prints `replacing A with B` when labels differ (no
  semver awk); add the inherited-`LF_HOME` row to
  `test_private_home_installs_without_running_the_candidate` (alternate `HOME`,
  `LF_HOME=<account>/.lf`; asserts the real `config.yaml` is untouched —
  agents in lf-launched shells hit exactly this, `install.sh:211-224`).
- Tests: `install.rs` unit tests for the keep rule (below / same+rev / same
  release / above); a real-binary test in
  `rust/loopflow/tests/one_machine_tests.rs` running `lf install promote
  --cli-target $tmp/bin/lf --app-target <fixture app>` and `lf install
  recover-switch` with `HOME`/`LF_HOME` under the temp dir, asserting only
  `$tmp/bin/lf` changed.

### Pass 3 — `--cli-only` (Q3) and security review

- Strict `--cli-only` per the Task text: `install.sh:416` becomes `Darwin &&
  cli_only != 1`; `published.rs:app_destination` returns `None` under
  `LF_INSTALL_CLI_ONLY=1`; delete `install.rs:include_installed_app` so
  `promote` changes the app only when a caller passes `--app-target`. Replace
  `test_cli_only_keeps_an_existing_app_in_the_update`,
  `cli_only_skips_setup_but_keeps_an_existing_app`,
  `explicit_destination_wins_without_splitting_an_existing_cli_only_install`.
  Custom app destinations (`linked_app`, `LF_APPLICATIONS_DIR`) on ordinary
  updates must survive. If Q3 is ruled (a), this pass shrinks to printing
  "Loopflow.app is part of this install; updating it too", those tests and
  `include_installed_app` stay, and the strict `--cli-only` passages in
  `docs/getting-started.md`, `release/README.md` and
  `docs/dev/environment.md` become one sentence about the pairing.
- The docs on the branch already state strict `--cli-only`; they match the
  Task text and pass 3, not today's script. Do not land before pass 3.
- Run `lf security-review` (install and release surfaces).

## Review targets

The next concept-review passes when:

1. (Met, keep green) `uv run pytest python/tests/test_shell_installer.py`
   shows the three sandboxed commands, plus alternate `HOME` with an inherited
   `LF_HOME=<account>/.lf`, place only `$d/bin/lf` and `$d/home/.lf/config.yaml`,
   never request `Loopflow.dmg` and never execute the candidate.
2. `lf install` decides private once at group dispatch; in a private Home
   `promote` touches only `--cli-target`, `recover-switch`/`schedule` do
   nothing, and no group code path calls `installation::root()`. `schedule()`
   has no inline "disposable home" copy; no `LF_INSTALL_DIR` heuristic.
3. A new build's `classify_compatibility` returns `Incompatible` on a store
   with an unknown applied tail; `install.sh` still refuses a `current`
   candidate whose `frontier != latest_known_migration`.
4. `lf install --preview` on a `0.16.0+rev` build against preview `v0.16.0`
   downloads nothing and prints `… is not newer than the installed …;
   keeping it`; `published.rs` contains no candidate inspection.
5. `install.sh` prints `replacing A with B` for any differing build, with no
   semver comparison; no `--allow-downgrade` or `source_committed_at`.
6. Docker smoke (`HOME=/root`) takes the main path (CI).

## Deferred findings

- **`Behind` variant instead of reusing `Incompatible`** (concept review: drop).
  Truer name, but a new variant breaks older readers of the preview JSON and
  nothing a person sees differs beyond the reason text.
- **Runtime `lf` honoring `HOME`** so a sandboxed binary run with only `HOME`
  set doesn't forward to the installed CLI. Reverses the stated `LF_HOME`-only
  principle; the private branch prints the `LF_HOME` to use instead.
- **`LF_INSTALL_DIR=/tmp/x` alone in the real home** is the main Machine with a
  moved entry; the store rule bounds the damage. No heuristic.
- **Unrebased branch build below the stream tag with its own migration**
  (concept review counterexample): a branch cut before v0.16.0, promoted to
  main, on a Machine whose stream is exactly v0.16.0 — the version rule lets
  v0.16.0 install behind the store. Narrow window until preview moves; would
  take a candidate check the review deliberately removed.
- **Dev stream fetching a pre-fix main artifact** after a branch build
  advanced the store. Closes when this fix's main build goes green.
- **v0.16.0's `recover-switch` finishing an interrupted switch after
  `check_candidate` passed.** Needs a switch interrupted at that moment.
- **Public installer lags by a soak.** loopflow.studio/install.sh serves
  stable's script, so the private branch reaches `curl … | sh` only when a
  release carrying it becomes stable. Step left outside the code: cut the
  release.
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
