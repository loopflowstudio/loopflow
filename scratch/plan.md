# LOO-1237: A sandboxed install stays in its sandbox; no build goes behind the store

Shell and Rust isolation and the store rule are built (passes 1-2). The
concept review at `417f6c4fb0` (`scratch/concept-review.html`) found both
passes match their concepts and shrank pass 3 to a deletion, doc corrections,
one printed line and a renamed word. It drops the extra store checks the
security review proposed: no build running this code can be handed a pre-fix
candidate. The open half of the incident is outside the diff: the public
installer and the preview release are both pre-fix (see Steps left outside).

**Brief collision, surfaced for ship-review (Q3).** Task item 1 reads
"`--cli-only` … must keep install.sh and `lf install promote` away from
/Applications/Loopflow.app". Pass 3 keeps LOO-723's pairing on the main
Machine instead (concept review question 1, option a) and only corrects the
docs to what the code does. Strict `--cli-only` is not built and not ruled
out; a person decides at ship-review.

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
- **`--cli-only` / `LF_INSTALL_CLI_ONLY=1`** skips first-time Desktop setup;
  an installed app updates with the CLI and the installer says so (Q3 taken:
  a, for ship-review).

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
  Dispatch reaches `published.rs:schedule()` only for the main Machine.
  `published::install` reads and writes the stream under `lf_home_dir()`.
- Private dispatch places the CLI at `--cli-target` atomically and honors
  `--preview`. It skips the app and its installation lifecycle. Private
  `published::install` verifies the release CLI tarball and copies it into
  `directory/lf`. A dev install copies the CLI artifact from the green
  main run. `preflight` still observes the main store. Explicit
  `install server` still supports private server bootstrap.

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
  **not newer** than it, before any artifact download. The main Machine uses
  its installed CLI, falling back to the target entry. Private installs use
  their target entry, so an empty Home can install its first build.
  `build.rs` stamps the tagged release with the bare version and development
  builds with `<version>+<rev>`:
  - tag version below this build's: keep;
  - same version and this build carries `+rev`: keep;
  - same version, this build is the release: today's `is_current` repair path;
  - tag version above: select the release for installation. A previously
    published candidate can still be behind the store (see pass 3).
  Prints `<stream> <tag> is not newer than the installed <version>; keeping it`.
  The version rule selects the release before any download. The candidate's
  `classify_compatibility` checks the store, and the current `install.sh`
  compares the frontier when it downloads an older candidate. Pass 3 needs
  to carry that check through main-Machine activation paths that run legacy
  code.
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
  Passed over (b) strict: see pass 3.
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

### Pass 3 — shrink to what the code can be asked (next)

From the concept review at `417f6c4fb0`:

- **Delete `lf install rollback`.** Hidden, no caller (scripts, tests, Swift,
  shell), refuses every receipt-managed install. Removes
  `InstallCommand::Rollback` (`rust/loopflow/src/lf/mod.rs:2725`, `:1506`),
  `rollback`, `rollback_from_store` and `activate_rollback`
  (`install.rs:1640`, `:3113`, `:3141`) and the sentence at
  `docs/dev/machines.md:720`. `validate_rollback_verdict` stays for the
  published fallback (`install.rs:2204`). Answers security finding 3.
- **`--cli-only` docs match the code (Q3 taken: a, pending ship-review).**
  `docs/getting-started.md:175`, `release/README.md:69`,
  `docs/dev/environment.md:135` say: skips first-time Desktop setup; an
  installed app updates with the CLI. `install.sh` prints
  `Loopflow.app is part of this install; updating it too` when the flag is
  passed and an app is present. Passed over (b) strict: lasts only until the
  next scheduled `lf install` re-pairs it (`published.rs:236-246`, `:695-699`)
  unless the Machine records a CLI-only setting, still can't reach shipped
  releases (v0.16.0 script line 263 and promote both select an existing app),
  and splits terminal/server from Desktop's bundled `lf` on one store.
- **Hold the curl sandbox examples.** Remove the `curl … | LF_HOME=… sh`
  example from `docs/getting-started.md:184-191`; `release/README.md` shows
  `sh release/install.sh` from a checkout instead. Today `loopflow.studio/
  install.sh` redirects to stable's v0.15.1 script (`website/main.py:896`),
  which has no private branch, so the documented command is the 14:47 rerun.
- **Rename** "disposable home" to "private Home" (`install.rs:87`).
- **No new store checks** in release handoff, receipt recovery or the
  published fallback (security findings 1-2, see Deferred).

## Steps left outside the repository (PR body, post-merge)

- Cut a release from main once this lands, so preview serves a candidate that
  checks itself and stays private whichever script calls it.
- Keep v0.16.0 from becoming stable: a `regressed-in:v0.16.0` issue holds
  stable below it (`release/README.md`).
- Restore a curl sandbox example once the release carrying this script is stable.

## Review targets

The next concept-review passes when:

1. (Met, keep green) `uv run pytest python/tests/test_shell_installer.py`
   shows the sandboxed commands place only `$d/bin/lf` and
   `$d/home/.lf/config.yaml`, never request `Loopflow.dmg`, never execute the
   candidate; plus a row where `--cli-only` with an existing app prints the
   pairing line.
2. (Met) Private decided once in `install::run`; no `installation::root()` on
   the private path; the private `schedule` message says "private Home".
3. (Met) Unknown applied tail → `Incompatible`; the shell fence refuses a
   `current` candidate whose `frontier != latest_known_migration`.
4. `lf install rollback` is gone: `lf install rollback` is an unknown
   subcommand, no `rollback`/`rollback_from_store`/`activate_rollback` in the
   tree, `machines.md` no longer names it; `cargo build -p loopflow` and the
   focused install tests pass.
5. No doc under `docs/` or `release/` says `--cli-only` never touches
   `Loopflow.app`, and none pipes `loopflow.studio/install.sh` with a private
   `LF_HOME`/`HOME`.
6. Every security-review finding has a recorded answer in this plan (fixed,
   deleted or deferred with its reachability argument).
7. Docker smoke (`HOME=/root`) takes the main path (CI).

## Deferred findings

- **Store checks for legacy activation paths** (security findings 1, 2 and the
  published fallback half of 3). Concept review: drop. `lf install` on this
  code runs a pre-fix tagged script only if the tag orders at or above
  `0.16.0+rev`, which no pre-fix tag does; recovery reactivates a pre-fix
  candidate only after such a switch started; the main store only holds
  merged migrations (`decide` rejects unmerged ones), so later builds know
  them. Counterexamples kept: (a) the installed entry is missing or can't
  answer `--version` beside a store ahead of the stream, so
  `kept_release_version` returns nothing and the release installs — fix by
  falling back to the running build's version, not a new checker; (b) a
  v0.16.0 switch killed after `check_candidate` and before settling.
- **Serve `/install.sh` from the newest release, not stable** (concept review
  question 2, recommended b as its own Task). Shortens how long an installer
  fix waits behind a soak; saved commands keep hitting whatever the URL
  serves. Separate outcome: `website/main.py` route plus a check that the
  newest script installs the stable candidate.
- **Strict `--cli-only` with a recorded Machine setting** (Q3 option b), if
  ship-review chooses it over the pairing.

- **`Behind` variant instead of reusing `Incompatible`** (concept review: drop).
  Truer name, but a new variant breaks older readers of the preview JSON and
  nothing a person sees differs beyond the reason text.
- **Runtime `lf` honoring `HOME`** so a sandboxed binary run with only `HOME`
  set doesn't forward to the installed CLI. Reverses the stated `LF_HOME`-only
  principle; the private branch prints the `LF_HOME` to use instead.
- **`LF_INSTALL_DIR=/tmp/x` alone in the real home** is the main Machine with a
  moved entry; the store rule bounds the damage. No heuristic.
- **Dev stream fetching a pre-fix main artifact** after a branch build
  advanced the store. Closes when this fix's main build goes green.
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
